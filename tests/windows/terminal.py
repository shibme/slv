#!/usr/bin/env python3
"""Uses SLV for Windows like a person does, in a terminal.

    python tests/windows/terminal.py path/to/slv.exe

Only run this on a machine that is thrown away afterwards, like those of GitHub, because SLV keeps a password in the
Credential Manager of whoever runs it. The tests in `tests/terminal` need functions that Windows doesn't have. They
try much more, so this is about what SLV does in another way there.
"""
from __future__ import annotations

import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import textwrap
import time

from console import Console, copied, copy, in_git_bash

SLV = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/slv.exe").resolve()
BROWSERS = [
    r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
    r"C:\Program Files\Google\Chrome\Application\chrome.exe",
]
PASSWORD = "Correct-Horse-1"
LETTERS = "gr\u00f6\u00dfer \u20ac 5 \u5bc6\u7801 \U0001f511"  # Every encoding but that of Unicode loses some of them.


class Home:
    """Folders for one test, and a vault with the value `hello` in WORD"""

    def __init__(self, base: pathlib.Path) -> None:
        self.work = base / "work"
        self.work.mkdir(parents=True)
        self.tools = base / "my tools"
        self.tools.mkdir()
        self.env = {name.upper(): value for name, value in os.environ.items() if not name.upper().startswith("SLV_")}
        self.env |= {"SLV_APP_DATA_DIR": str(base / "app"), "NO_COLOR": "1", "SLV_TUI_MOTION": "off"}
        self.env["PATH"] = f"{self.tools};{self.env['PATH']}"
        created = self.slv("env", "new", "service", "direct", "--name", "ci", "--ecc")
        fields = dict(line.split(":", 1) for line in created.splitlines() if ":" in line)
        self.key = fields["Public Key"].strip()
        self.env["SLV_ENV_SECRET_KEY"] = fields["Secret Key"].strip()
        self.new_vault("app.slv.yaml", "WORD", "hello")

    def slv(self, *args: str) -> str:
        done = subprocess.run(
            [str(SLV), *args], cwd=self.work, env=self.env, stdin=subprocess.DEVNULL, capture_output=True, timeout=60
        )
        assert done.returncode == 0, f"{args}: {done.returncode}: {done.stdout!r} {done.stderr!r}"
        return done.stdout.decode().replace("\r\n", "\n")

    def new_vault(self, file: str, name: str, value: str) -> None:
        self.slv("vault", "new", "-v", file, "--ecc", "-k", self.key)
        self.slv("vault", "put", "-v", file, "-n", name, "--value", value)

    def value(self, name: str = "WORD") -> str:
        return self.slv("vault", "get", "-v", "app.slv.yaml", "-n", name).removesuffix("\n")

    def open(self, *args: str) -> Console:
        return Console([str(SLV), *args], self.work, self.env)

    def talk(self, args: list[str], *steps: tuple[str, str]) -> tuple[int, str]:
        """Presses the keys of a step as soon as its text is there, once more than in the steps before."""
        with self.open(*args) as console:
            for number, (text, keys) in enumerate(steps):
                console.wait_for(text, 1 + sum(text == before for before, _ in steps[:number]))
                console.press(keys)
            return console.end()

    def tool(self, name: str, code: str) -> None:
        """A program that isn't an .exe file, like many of those that developers use"""
        (self.tools / f"{name}.cmd").write_text("@echo off\n" + textwrap.dedent(code).strip() + "\n")


PUT = ["vault", "put", "-v", "app.slv.yaml", "-n", "WORD"]
# Every Windows has the old version, and many people also have the new one.
POWERSHELLS = ("powershell", "pwsh")
REPLACE = "Replace WORD in app.slv.yaml? [y/N]"


def questions(home: Home) -> None:
    """One key is an answer. Everything but `y` means no."""
    for name, keys in (("n", "n"), ("Enter", "\r"), ("Esc", "\x1b"), ("Shift+X, then n", "Xn")):
        code, shown = home.talk([*PUT, "--value", "not wanted"], (REPLACE, keys))
        assert (code, home.value()) == (1, "hello") and "Nothing was changed." in shown, f"{name}: {code}\n{shown}"
    code, shown = home.talk([*PUT, "--value", "not wanted"], (REPLACE, "\x03"))
    assert (code, home.value()) == (130, "hello"), f"Ctrl+C: {code}\n{shown}"
    code, shown = home.talk([*PUT, "--value", "by one key"], (REPLACE, "y"))
    assert (code, home.value()) == (0, "by one key"), f"y: {code}\n{shown}"


def colors(home: Home) -> None:
    """A window shows colors only after a program has asked for that, and otherwise the codes for them."""
    del home.env["NO_COLOR"]
    code, shown = home.talk([*PUT, "--value", "in color", "--force"])
    assert code == 0 and shown.startswith("\u2713 Replaced WORD"), f"{code}\n{shown}"


def early_keys(home: Home) -> None:
    """What somebody types before the question is there is no answer. For Windows, Shift is a key of its own."""
    for keys in ("y", "Y", "Hello\r", "\x1b[Zy\r"):
        with home.open(*PUT, "--value", "not wanted") as console:
            console.press(keys)
            console.wait_for(REPLACE)
            code = console.exit_code(1)
            assert code is None, f"{keys!r} has answered the question, with {code}:\n{console.text()}"
            console.press("n")
            code, shown = console.end()
        assert (code, home.value()) == (1, "hello"), f"{keys!r}: {code}\n{shown}"


def git_bash(home: Home) -> None:
    """Git Bash can have a window that only passes on whole lines. SLV must not wait for a single key there."""
    code, shown = in_git_bash([str(SLV), *PUT, "--value", "by a line"], home.work, home.env, "y\n")
    assert (code, home.value()) == (0, "by a line") and REPLACE in shown, f"{code}\n{shown}"
    for args in ([*PUT, "--force"], ["env", "new", "self", "-n", "alice", "--ecc"], ["tui"], ["web"]):
        code, shown = in_git_bash([str(SLV), *args], home.work, home.env)
        assert code == 1 and "Put `winpty` in front of the command" in shown, f"{args}: {code}\n{shown}"


def hidden_text(home: Home) -> None:
    """Nobody can see a secret while somebody types it, and SLV gets it as it is."""
    prompt = "Value of WORD (stays hidden). Press Enter three times to finish, or Ctrl+D:"
    # Many write `yes` and Enter. The rest of that must not become a part of the secret.
    for habit in ("y", "y\r", "yes\r"):
        code, shown = home.talk(PUT, (REPLACE, habit), (prompt, "line 1\rline 2\r\r\r"))
        assert (code, home.value()) == (0, "line 1\nline 2"), f"{habit!r}: {code}: {home.value()!r}\n{shown}"
        assert "line" not in shown, shown
    for keys, value in (
        ("tab\tstop\x04", "tab\tstop"),
        (f"wrong\x15X\x7f{LETTERS}\r\r\r", LETTERS),
        ("a\x1b[Db\x1b[1;5Cc\x04", "abc"),
        ("k" * 3000 + "\r\r\r", "k" * 3000),
        # Only what somebody pastes can have more than one empty line.
        ("\x1b[200~first\r\n\r\n\r\n\r\nlast\x1b[201~\x04", "first\n\n\n\nlast"),
    ):
        code, shown = home.talk([*PUT, "--force"], (prompt, keys))
        assert (code, home.value()) == (0, value), f"{keys[:80]!r}: {code}: {home.value()[:80]!r}\n{shown}"
        assert not any(part in shown for part in ("tab", "\u00f6", "abc", "kkk", "last")), shown


def password(home: Home) -> None:
    """SLV can keep a password in the Credential Manager, and only asks again if somebody doesn't want that."""
    del home.env["SLV_ENV_SECRET_KEY"]
    first, second = "New password:", "The same again:"
    create = ["env", "new", "self", "-n", "alice", "--ecc"]
    typo, both = "Correct-Horse-2\r", f"{PASSWORD}\r{PASSWORD}\r"
    code, shown = home.talk(create, (first, typo), (second, f"{PASSWORD}\r"), (first, both))
    assert code == 0 and "Created your environment alice" in shown and "orse" not in shown, f"{code}\n{shown}"
    home.slv("vault", "new", "-v", "own.slv.yaml", "--env-self", "--ecc")
    home.slv("vault", "put", "-v", "own.slv.yaml", "-n", "WORD", "--value", "mine")
    get, question = ["vault", "get", "-v", "own.slv.yaml", "-n", "WORD"], "Password of your environment:"
    remember = "Remember this password in the keychain of this system? [y/N]"
    for steps in (
        [(question, f"{PASSWORD}\r"), (remember, "n")],
        [(question, "wrong\r"), (question, f"{PASSWORD}\r"), (remember, "y")],
        # Now SLV knows it.
        [],
    ):
        code, shown = home.talk(get, *steps)
        assert code == 0 and shown.rstrip().endswith("mine") and "warning" not in shown, f"{steps}: {code}\n{shown}"
        assert shown.count(question) == sum(text == question for text, _ in steps), f"{steps}:\n{shown}"
    code, shown = home.talk(["system", "reset"], ("Type yes to go on:", "yes\r"))
    assert code == 0 and "Deleted your environment alice" in shown, f"{code}\n{shown}"


def programs(home: Home) -> None:
    """A program gets the secrets. Ctrl+C is for the program, and SLV ends when that has finished its work."""
    run = ["vault", "run", "-v", "app.slv.yaml"]
    code, shown = home.talk([*run, "--", "cmd", "/c", "echo %WORD%& exit 6"])
    assert code == 6 and shown.startswith("hello"), f"{code}\n{shown}"
    home.tool("tool", "echo %WORD% %1 %2\nexit /b 5")
    for name in ("tool", "TOOL.CMD", "../my tools/tool", str(home.tools / "tool")):
        code, shown = home.talk([*run, "--", name, "a b", "c"])
        assert code == 5 and shown.startswith('hello "a b" c'), f"{name}: {code}\n{shown}"
    code, shown = home.talk([*run, "--", "no-such-tool"])
    assert code == 127 and "there is no program no-such-tool" in shown, f"{code}\n{shown}"
    home.env["SHELL"] = str(home.tools / "tool.cmd")
    code, shown = home.talk(run)
    assert code == 5 and "hello" in shown, f"{code}\n{shown}"
    (home.work / "work.py").write_text(textwrap.dedent("""
        import signal, sys, time
        def finish(*_):
            print("finishing", flush=True)
            time.sleep(1)
            print("finished", flush=True)
            sys.exit(3)
        signal.signal(signal.SIGINT, finish)
        print("ready", flush=True)
        while True: time.sleep(0.1)
    """))
    code, shown = home.talk([*run, "--", sys.executable, "work.py"], ("ready", "\x03"))
    assert code == 3 and "finished" in shown, f"after Ctrl+C: {code}\n{shown}"


def tab(home: Home) -> None:
    """Tab completes names in PowerShell."""
    home.env["PATH"] = f"{SLV.parent};{home.env['PATH']}"
    # Whoever runs this may have started it in the new version. The old one can't use the modules of that.
    home.env.pop("PSMODULEPATH", None)
    home.new_vault("J\u00f6rg's vault.slv.yaml", "OTHER", "it is me")
    for shell in POWERSHELLS:
        with Console([shell, "-NoLogo", "-NoProfile"], home.work, home.env) as console:
            console.wait_for("PS ", seconds=60)
            console.press("function prompt { '> ' }; slv completion powershell | Out-String | Invoke-Expression\r")
            console.wait_for(re.compile("^>", re.MULTILINE))
            for keys, text in (
                ("slv vaul\t", "> slv vault"), (" get -v J\t", "-v 'J\u00f6rg''s vault.slv.yaml'"),
                (" -n O\t", "-n OTHER"), ("\r", "it is me"),
            ):
                console.press(keys)
                console.wait_for(text)


def powershell(home: Home) -> None:
    """What the documentation says about PowerShell, with its own commands"""
    home.env["PATH"] = f"{SLV.parent};{home.env['PATH']}"
    home.env.pop("PSMODULEPATH", None)
    docs = pathlib.Path(__file__).parents[2] / "website" / "content" / "docs.md"
    section = docs.read_text(encoding="utf-8").split("\n### In PowerShell\n")[1].split("\n### ")[0]
    commands = "".join(re.findall("```powershell\n(.*?)```", section, re.DOTALL))
    vault, script = home.work / "shop.slv.yaml", home.work / "commands.ps1"
    script.write_text(f"{commands}[IO.File]::WriteAllText(\"$PWD\\key.txt\", $key)\n'the end'\n")
    (home.work / "server.key").write_bytes(f"{LETTERS}\n".encode())
    for shell in POWERSHELLS:
        vault.unlink(missing_ok=True)
        home.new_vault(vault.name, "API_KEY", LETTERS)
        args = [shell, "-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script.name]
        with Console(args, home.work, home.env) as console:
            shown = console.wait_for("the end", seconds=60)
        values = json.loads(home.slv("vault", "get", "-v", vault.name, "--format", "json"))
        assert values == {"API_KEY": LETTERS, "TLS_KEY": f"{LETTERS}\n"}, f"{shell}: {values!a}\n{shown}"
        lines = (home.work / ".env").read_text(encoding="utf-8")
        assert lines == home.slv("vault", "get", "-v", vault.name, "--format", "envar"), f"{shell}: {lines!a}"
        key = (home.work / "key.txt").read_text(encoding="utf-8")
        assert key == LETTERS, f"{shell}: {key!a}"


def tui(home: Home) -> None:
    """`slv tui` starts programs, and shows a message until somebody has seen it."""
    home.tool("fail", f"""
        echo ready
        "{sys.executable}" -c "import time; time.sleep(2)"
        exit /b 4
    """)
    with home.open("tui") as console:
        time.sleep(1)
        for keys, text in (
            (" ", "Main Menu"), ("1", "app.slv.yaml"), ("\t\r", "[UNLOCKED]"), ("m", "Vault Actions"),
            ("\x1b[F" + 4 * "\x1b[A", "Run command with secrets"), ("\r", "Run with Vault Secrets"),
            ("fail", "fail"), ("\x13", "ready"),
        ):
            console.press(keys)
            console.wait_for(text)
        # The program is still running, so all of that is for it.
        console.press("\r\x1bY")
        console.wait_for("Command failed: exit code: 4")
        time.sleep(1)
        assert "Command failed" in console.text(), f"the message is gone:\n{console.text()}"
        console.press("\x1b")
        console.wait_for("Vault Name")
        console.press("\x03")
        code, shown = console.end()
    assert code == 0, f"{code}\n{shown}"


def clipboard(home: Home) -> None:
    """Other programs get exactly what `slv tui` copies, and the other way around."""
    home.slv("vault", "put", "-v", "app.slv.yaml", "-n", "WORD", "--value", LETTERS, "--force")
    with home.open("tui") as console:
        time.sleep(1)
        for keys, text in (
            (" ", "Main Menu"), ("1", "app.slv.yaml"), ("\t\r", "[UNLOCKED]"), ("\t\tc", "Copied value of 'WORD'"),
        ):
            console.press(keys)
            console.wait_for(text)
        assert copied() == LETTERS, repr(copied())
        # Most programs on Windows end a line with both of these.
        copy(f"{LETTERS}\r\n\tline 2")
        pasted = f"{LETTERS}\n\tline 2"
        for keys, text in (
            ("a", "Add New Item"), ("\x1b[ZPASTED\t", "PASTED"), ("\x16", len(pasted) * "\u2022"),
            ("\x13", "Added item 'PASTED'"),
        ):
            console.press(keys)
            console.wait_for(text)
        console.press("\x03")
        code, shown = console.end()
    assert code == 0, f"{code}\n{shown}"
    assert home.value("PASTED") == pasted, repr(home.value("PASTED"))


def web(home: Home) -> None:
    """A browser can open the page, and the terminal says which one that is."""
    browser = next((path for path in BROWSERS if pathlib.Path(path).exists()), None)
    if not browser:
        assert not os.environ.get("CI"), "there is no browser"
        print("slv web: skipped, because there is no browser")
        return
    with home.open("web", "--no-open") as console:
        link = console.wait_for(re.compile(r"http://127\.0\.0\.1:\d+/#[\w-]{43}"))
        profile = home.work.parent / "browser"
        page = subprocess.Popen([browser, "--headless=new", "--no-first-run", f"--user-data-dir={profile}", link])
        try:
            console.wait_for("A browser wants to connect", seconds=90)
            console.wait_for("Enter  yes")
            assert pathlib.Path(browser).stem in console.text(), console.text()
            console.press("\r")
            console.wait_for("Connected")
            # Windows has a second way to write a folder, which begins like this and is only for programs.
            assert r"\\?" not in console.text(), console.text()
            console.press("\x03")
            code, shown = console.end()
        finally:
            subprocess.run(["taskkill", "/F", "/T", "/PID", str(page.pid)], capture_output=True)
    assert code == 0, f"{code}\n{shown}"


TESTS = [
    questions, colors, early_keys, git_bash, hidden_text, password, programs, tab, powershell, tui, clipboard, web,
]


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8")
    if os.environ.get("CI") != "true":
        print("this keeps a password in the Credential Manager, so it only runs with CI=true", file=sys.stderr)
        return 2
    wanted = sys.argv[2:]
    failed = 0
    for test in TESTS:
        if wanted and test.__name__ not in wanted:
            continue
        begin = time.time()
        with tempfile.TemporaryDirectory(prefix="slv-", ignore_cleanup_errors=True) as folder:
            try:
                # Many people have a name that is more than English letters, and so has their folder.
                test(Home(pathlib.Path(folder).resolve() / "J\u00f6rg M\u00fcller"))
                print(f"{test.__name__}: ok, {time.time() - begin:.1f} s", flush=True)
            except Exception as error:  # noqa: BLE001
                failed += 1
                print(f"{test.__name__}: FAILED\n{type(error).__name__}: {error}", flush=True)
                # Not everybody can read the log, so the end of it is also on the page.
                text = "\n".join(line.rstrip() for line in str(error).splitlines() if line.strip())[-3000:]
                text = text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
                print(f"::error::{test.__name__}: {text}", flush=True)
    print("SLV for Windows: ok" if not failed else f"SLV for Windows: {failed} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
