#!/usr/bin/env python3
"""Presses Tab in real shells, with the scripts that `slv completion` prints.

    python3 tests/terminal/completion.py path/to/slv            all shells that are installed
    python3 tests/terminal/completion.py path/to/slv bash fish  these, and it fails if one is missing

After Tab, the test puts the function `show` in front of the line. It stores the words as the shell
understands them, so a name with spaces has to arrive as one word.
"""
from __future__ import annotations

import fcntl
import functools
import http.server
import json
import os
import pathlib
import pty
import re
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time

ANSI_RE = re.compile(rb"\x1b\[[0-9;?<>=]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[()].|\x1b[=>]")
SHELLS = ["bash", "zsh", "fish", "elvish", "pwsh"]

# Names can come from anybody. Whatever is in them, it may only become a word, and nothing may be run.
QUOTES = "q'; touch pwned; '\\"
COMMANDS = 'r$(touch pwned)`touch pwned`"$HOME'

# What is typed before Tab, and the last words after it. Where it matters, the quotes are those that
# Tab itself writes, and every shell has its own.
UNIQUE = [
    ("slv vaul", ["vault"]),
    ("slv vault der", ["deref"]),
    ("slv completion po", ["powershell"]),
    ("slv vault get -v ap", ["app.slv.yaml"]),
    ("slv vault get --vault ap", ["app.slv.yaml"]),
    ("slv vault get --vault=ap", ["--vault=app.slv.yaml"]),
    ("slv vault -v sub/de", ["sub/deep.slv.yaml"]),
    ("slv vault get -v app.slv.yaml -n db_p", ["-n", "db_password"]),
    ("slv vault get -v app.slv.yaml --name=db_p", ["--name=db_password"]),
    ("slv vault -v app.slv.yaml rm -n db_password -n db_", ["-n", "db_user"]),
    ("slv vault get -v 'my vault.slv.yaml' -n o", ["-n", "only_one"]),
    ("slv vault restore -v app.slv.yaml -n old_", ["-n", "old_token"]),
    ("slv vault get -v app.slv.yaml --commit HEAD~2 -n old_", ["-n", "old_token"]),
    ("slv vault get -v my", ["my vault.slv.yaml"]),
    ("slv vault get -v 'my v", ["my vault.slv.yaml"]),
    ("slv vault get -v app.slv.yaml --form", ["--format"]),
    ("slv vault get -v app.slv.yaml --format j", ["json"]),
    ("slv env ls -s Car", ["Carol Smith"]),
    ("slv env ls -s Dan", ["Dan's laptop"]),
    ("slv env ls -s 'Dan", ["Dan's laptop"]),
    ('slv env ls -s "Dan', ["Dan's laptop"]),
    ("slv env ls -s J", ["Jörg"]),
    ("slv env ls -s Jö", ["Jörg"]),
    ("slv env ls -s tea", ["team:ci"]),
    ("slv env ls -s team:c", ["team:ci"]),
    ("slv env ls -s q", ["-s", QUOTES]),
    ("slv env ls -s 'q", ["-s", QUOTES]),
    ('slv env ls -s "q', ["-s", QUOTES]),
    ("slv env ls -s r", ["-s", COMMANDS]),
    ("slv env ls -s 'r", ["-s", COMMANDS]),
    ('slv env ls -s "r', ["-s", COMMANDS]),
    ("slv env ls -s alice,bo", ["alice,bob"]),
    ("slv profile activate -n te", ["-n", "team"]),
    ("slv vault ref -v app.slv.yaml --file val", ["--file", "values.yaml"]),
    # Nothing that is typed may be run, and files are no suggestion for a name.
    ("slv vault get -v $(touch pwned).slv.yaml -n ", None),
    ("slv vault get -v `touch pwned` -n ", None),
]
REMOVE = "slv vault access rm -v team.slv.yaml"


def beginning(keys: list[str]) -> str:
    """What all of them have in common"""
    return keys[0][: next(i for i, letters in enumerate(zip(*keys)) if len(set(letters)) > 1)]


def with_keys(strangers: list[str]) -> list[tuple[str, list[str]]]:
    """Of people that are not in the profile, there are only keys. They are different each time, and all but
    the first are longer than many windows."""
    first, *others = strangers
    return [
        (f"{REMOVE} -s ", ["-s", "alice"]),
        *((f"{REMOVE} -k {key[:30]}", ["-k", key]) for key in strangers),
        (f"{REMOVE} --env-pubkey={others[0][:30]}", [f"--env-pubkey={others[0]}"]),
        (f"{REMOVE} -k {first},{others[0][:30]}", ["-k", f"{first},{others[0]}"]),
    ]


def run(slv: pathlib.Path, env: dict[str, str], work: pathlib.Path, *args: str) -> str:
    done = subprocess.run([slv, *args], cwd=work, env=env, capture_output=True, text=True, timeout=30)
    assert done.returncode == 0, f"{args}: {done.stdout}{done.stderr}"
    return done.stdout


def git(env: dict[str, str], work: pathlib.Path, *args: str) -> str:
    who = ["-c", "user.name=Alice", "-c", "user.email=alice@example.com"]
    done = subprocess.run(["git", *who, *args], cwd=work, env=env, capture_output=True, text=True, timeout=30)
    assert done.returncode == 0, f"{args}: {done.stdout}{done.stderr}"
    return done.stdout


def commits(env: dict[str, str], work: pathlib.Path) -> list[str]:
    """The IDs of all commits with the first vault. In the order of the alphabet, they would be wrong."""
    return git(env, work, "log", "--format=%h", "--", "app.slv.yaml").split()


def prepare(slv: pathlib.Path, base: pathlib.Path) -> tuple[dict[str, str], pathlib.Path, list[str]]:
    """Vaults in a Git repository, two profiles and some files that are no vaults. The keys belong to people
    that can read a vault, but are not in the profiles."""
    work, site, programs = base / "work", base / "site", base / "bin"
    for folder in (work / "sub", site, programs, base / "home"):
        folder.mkdir(parents=True)
    (programs / "slv").symlink_to(slv)
    env = {
        "PATH": f"{programs}:{os.environ.get('PATH', '')}",
        "HOME": str(base / "home"),
        "SLV_APP_DATA_DIR": str(base / "app"),
        "TERM": "xterm-256color",
        "LANG": "C.UTF-8" if sys.platform == "linux" else "en_US.UTF-8",
        # PowerShell would ask its maker for news, and has much to unpack before it can begin.
        "POWERSHELL_TELEMETRY_OPTOUT": "1",
        "POWERSHELL_UPDATECHECK": "Off",
        "DOTNET_CLI_TELEMETRY_OPTOUT": "1",
    }

    def new_key(*kind: str) -> str:
        created = run(slv, env, work, "env", "new", "service", "direct", "--name", "x", *kind)
        return next(line.split(":", 1)[1].strip() for line in created.splitlines() if line.startswith("Public Key"))

    names = ["alice", "bob", "Carol Smith", "Dan's laptop", "Jörg", "team:ci", QUOTES, COMMANDS, "evil\x1b]0;hidden\x07", "two\nlines"]
    environments = {new_key("--ecc"): {"name": name, "type": "service"} for name in names}
    for key, environment in environments.items():
        environment["publicKey"] = key
    (site / "environments.yaml").write_text(json.dumps({"environments": environments}))
    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=site)
    handler.func.log_message = lambda *_: None
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    for name in ("other", "team"):
        address = f"http://127.0.0.1:{server.server_port}"
        # The copy is always too old. Suggestions must not try to update it.
        run(slv, env, work, "profile", "new", "http", "--name", name, "--url", address, "--sync-interval", "1ns")
    server.shutdown()
    server.server_close()

    secrets = {"app.slv.yaml": ["db_password", "db_user", "region"], "my vault.slv.yaml": ["only_one"]}
    git(env, work, "init", "--quiet")

    def change(*args: str) -> None:
        run(slv, env, work, "vault", *args)
        git(env, work, "add", "--all")
        git(env, work, "commit", "--quiet", "--message", " ".join(args))

    for file, items in {**secrets, "sub/deep.slv.yaml": []}.items():
        change("new", "-v", file, "-k", next(iter(environments)), "--ecc")
        for item in items:
            change("put", "-v", file, "-n", item, "--value", "x")
    change("put", "-v", "app.slv.yaml", "-n", "old_token", "--value", "x")
    change("rm", "-v", "app.slv.yaml", "-n", "old_token")
    change("put", "-v", "app.slv.yaml", "-n", "region", "--value", "y", "--force")
    strangers = [new_key("--ecc"), new_key(), new_key()]
    run(slv, env, work, "vault", "new", "-v", "team.slv.yaml", "-s", "alice", "-k", ",".join(strangers))
    (work / "values.yaml").write_text("a: b\n")
    return env, work, strangers


class Terminal:
    """A shell that thinks that a person sits in front of it"""

    def __init__(self, command: list[str], env: dict[str, str], work: pathlib.Path) -> None:
        self.master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 50, 150, 0, 0))

        def take_terminal() -> None:
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)

        self.process = subprocess.Popen(
            command, cwd=work, env=env, stdin=slave, stdout=slave, stderr=slave, close_fds=True, preexec_fn=take_terminal
        )
        os.close(slave)
        self.seen = b""

    def read(self, silence: float, patience: float | None = None) -> str:
        """Everything until the shell is silent for a while. The first sign can take longer."""
        data, end = b"", time.monotonic() + 20
        while time.monotonic() < end and select.select([self.master], [], [], silence if data else patience or silence)[0]:
            try:
                chunk = os.read(self.master, 65536)
            except OSError:
                break
            data += chunk
            # Some shells ask the terminal what it can do and where the cursor is, and wait for it.
            if b"\x1b[c" in chunk or b"\x1b[0c" in chunk:
                os.write(self.master, b"\x1b[?62;22c")
            if b"\x1b[6n" in chunk:
                os.write(self.master, b"\x1b[1;1R")
        self.seen += data
        return ANSI_RE.sub(b"", data).decode("utf-8", "replace")

    def send(self, keys: str) -> None:
        os.write(self.master, keys.encode())

    def close(self) -> None:
        self.process.kill()
        self.process.wait()
        os.close(self.master)


class Shell:
    """How to start a shell, how to set up completion as documented, what else has to work, and the key
    for the start of a line"""

    def __init__(self, command: list[str], setup: list[str], more: list = [], home: str = "\x01") -> None:
        self.command, self.setup, self.more, self.home = command, setup, more, home


# The version of Bash that is part of macOS always suggests files if there is nothing else.
IS_OLD_BASH = b"version 3." in subprocess.run(["bash", "--version"], capture_output=True).stdout
NO_FILES = ("slv profile new git --name val", ["--name", "val"])
# In zsh, it is a setting whether upper and lower case matter.
ANY_CASE = ("slv env ls -s car", ["Carol Smith"])
ESCAPED = ("slv vault get -v my\\ vault.slv.yaml -n o", ["-n", "only_one"])


STORE = "> words.new; mv words.new words.txt"
TERMINALS = {
    "bash": Shell(
        ["bash", "--norc", "--noprofile", "-i"],
        [
            "bind 'set show-all-if-ambiguous on'; bind 'set completion-query-items 0'; bind 'set page-completions off'",
            f"show() {{ printf '%s\\n' \"$@\" {STORE}; }}",
            'eval "$(slv completion bash)"',
        ],
        [ANY_CASE, ESCAPED] if IS_OLD_BASH else [ANY_CASE, ESCAPED, NO_FILES],
    ),
    "zsh": Shell(
        ["zsh", "-f", "-i"],
        [f"show() {{ printf '%s\\n' \"$@\" {STORE} }}", "source <(slv completion zsh)"],
        [ESCAPED, NO_FILES],
    ),
    "fish": Shell(
        ["fish", "--no-config", "-i"],
        [f"function show; printf '%s\\n' $argv {STORE}; end", "slv completion fish | source"],
        [ANY_CASE, ESCAPED, NO_FILES],
    ),
    "elvish": Shell(
        ["elvish", "-norc"],
        [
            "fn show {|@words| for word $words { echo $word } > words.new; e:mv words.new words.txt }",
            "eval (slv completion elvish | slurp)",
        ],
        [NO_FILES],
        home="\x1b[H",
    ),
}


def check(problems: list[str], shell: str, typed: str, expected: list[str] | None, words: list[str]) -> None:
    if expected is not None and words[-len(expected) :] != expected:
        problems.append(f"{shell}: {typed!r} and Tab gives {words}, not {expected}")


def words_in(terminal: Terminal, work: pathlib.Path, shell: Shell, typed: str) -> tuple[str, list[str]]:
    """What the shell shows after Tab, and the words of the line"""
    stored = work / "words.txt"
    stored.unlink(missing_ok=True)
    terminal.send(typed)
    terminal.read(0.1)
    terminal.send("\t")
    shown = terminal.read(0.6, 5)
    if "COMPLETING" in shown:
        # Elvish opens a menu if a suggestion needs quotes. Enter takes the first one.
        terminal.send("\r")
        terminal.read(0.1)
    terminal.send(shell.home + "show ")
    terminal.read(0.1)
    terminal.send("\r")
    end = time.monotonic() + 10
    while not stored.exists() and time.monotonic() < end:
        terminal.read(0.05)
    if not stored.exists():
        terminal.send("\x03")
        terminal.read(0.3)
        return shown, []
    terminal.read(0.1)
    return shown, stored.read_text().splitlines()


def test_terminal(name: str, env: dict[str, str], work: pathlib.Path, strangers: list[str]) -> list[str]:
    shell, problems = TERMINALS[name], []
    terminal = Terminal(shell.command, env, work)
    try:
        terminal.read(1.0, 10)
        for line in shell.setup:
            terminal.send(line + "\r")
            terminal.read(0.5)
        for typed, expected in UNIQUE + with_keys(strangers) + shell.more:
            is_harmless = "touch" not in typed
            if is_harmless:
                _, words = words_in(terminal, work, shell, typed)
                check(problems, name, typed, expected, words)
            else:
                terminal.send(typed)
                terminal.read(0.1)
                terminal.send("\t")
                terminal.read(0.6, 5)
                terminal.send("\x03")
                terminal.read(0.3)
            if (work / "pwned").exists():
                problems.append(f"{name}: Tab has run a part of {typed!r}")
                (work / "pwned").unlink()
        for typed, wanted, unwanted in [
            ("slv ", ["vault", "env", "profile", "tui", "web"], ["__complete", "values.yaml"]),
            ("slv vault get -v app.slv.yaml -n ", ["db_password", "db_user", "region"], ["values.yaml"]),
            ("slv env ls -s ", ["alice", "bob", "Carol"], ["evil", "hidden", "two"]),
            # A key says nothing, so what comes after it has to fit into the window.
            (
                f"{REMOVE} -k {beginning(strangers)}",
                [f"{key[-4:]}, not in the profile" for key in strangers],
                ["alice", "values.yaml"],
            ),
        ]:
            shown, _ = words_in(terminal, work, shell, typed)
            problems += [f"{name}: {typed!r} doesn't show {text}" for text in wanted if text not in shown]
            problems += [f"{name}: {typed!r} shows {text}" for text in unwanted if text in shown]
        # Behind a comma, most shells add what the other keys have in common, and Elvish opens its menu.
        # The first key has to stay as it is.
        first, *others = strangers
        _, words = words_in(terminal, work, shell, f"{REMOVE} -k {first},")
        if not words or not words[-1].startswith(f"{first},{beginning(others)}"):
            problems.append(f"{name}: a second key behind a comma gives {words}")
        ids = commits(env, work)
        shown, _ = words_in(terminal, work, shell, "slv vault get -v app.slv.yaml --commit ")
        # The first one can also be in the line already.
        places = [shown.rfind(id) for id in ids]
        # Elvish and an old bash sort every list themselves.
        keeps_order = name != "elvish" and not (name == "bash" and IS_OLD_BASH)
        if -1 in places or (keeps_order and places != sorted(places)):
            problems.append(f"{name}: the commits {ids} are not in this order: {shown}")
    finally:
        terminal.close()
    if problems:
        print(ANSI_RE.sub(b"", terminal.seen).decode("utf-8", "replace")[-6000:], file=sys.stderr)
    return problems


def test_installed_for_zsh(
    slv: pathlib.Path, env: dict[str, str], work: pathlib.Path, strangers: list[str]
) -> list[str]:
    """Homebrew and others put the script into a folder where zsh looks for a file per command."""
    folder = work.parent / "functions"
    folder.mkdir()
    (folder / "_slv").write_text(run(slv, env, work, "completion", "zsh"))
    source = TERMINALS["zsh"]
    setup = [source.setup[0], f"fpath=({folder} $fpath); autoload -Uz compinit; compinit -u -D"]
    TERMINALS["zsh, as a file"] = Shell(source.command, setup, source.more)
    return test_terminal("zsh, as a file", env, work, strangers)


# PowerShell can be asked for the result of Tab. An error there means that nothing happens. The program
# `printf` then shows the words, because PowerShell reads a line for its own functions differently.
POWERSHELL = r"""
slv completion powershell | Out-String | Invoke-Expression
$utf8 = [Console]::OutputEncoding
foreach ($line in [Console]::In.ReadToEnd() | ConvertFrom-Json) {
    $texts = @()
    $PSNativeCommandArgumentPassing = $passing
    [Console]::OutputEncoding = [System.Text.Encoding]::Latin1
    try {
        $found = TabExpansion2 $line -cursorColumn $line.Length
        $texts = @($found.CompletionMatches | ForEach-Object { $_.CompletionText })
    } catch { }
    if ([Console]::OutputEncoding.WebName -ne 'iso-8859-1') { throw 'The encoding has changed' }
    [Console]::OutputEncoding = $utf8
    $PSNativeCommandArgumentPassing = 'Standard'
    $words = @()
    if ($texts.Count -eq 1) {
        $begin = $line.Substring(0, $found.ReplacementIndex)
        $words = @(Invoke-Expression ("printf '%s\n' " + $begin + $texts[0]))
    }
    "$(ConvertTo-Json -Compress $texts)`t$(ConvertTo-Json -Compress $words)"
}
"""


def test_powershell(env: dict[str, str], work: pathlib.Path, strangers: list[str], passing: str) -> list[str]:
    lists = [
        "slv ",
        "slv vault get -v app.slv.yaml -n ",
        "slv env ls -s ",
        "slv vault get -v app.slv.yaml --commit ",
    ]
    unique = [*UNIQUE, *with_keys(strangers), ANY_CASE, (ESCAPED[0].replace("\\", "`"), ESCAPED[1]), NO_FILES]
    lines = [typed for typed, _ in unique] + lists
    command = ["pwsh", "-NoProfile", "-NonInteractive", "-Command", f"$passing = '{passing}'" + POWERSHELL]
    done = subprocess.run(command, cwd=work, env=env, input=json.dumps(lines), capture_output=True, text=True, timeout=300)
    answers = [[json.loads(part) for part in line.split("\t")] for line in done.stdout.splitlines()]
    if len(answers) != len(lines):
        return [f"pwsh: {done.stdout}{done.stderr}"]
    problems = [f"pwsh: {done.stderr}"] if done.stderr else []
    for (typed, expected), (_, words) in zip(unique, answers):
        # PowerShell writes files as ./values.yaml.
        check(problems, "pwsh", typed, expected, [word.removeprefix("./") for word in words])
    if (work / "pwned").exists():
        problems.append("pwsh: Tab has run a part of the line")
    commands, secrets, environments, ids = (texts for texts, _ in answers[len(unique) :])
    if not {"vault", "web"} <= set(commands) or "__complete" in commands or secrets != ["db_password", "db_user", "region"]:
        problems.append(f"pwsh: {commands} {secrets}")
    quoted = ["'" + name.replace("'", "''") + "'" for name in ("Carol Smith", "Dan's laptop", QUOTES, COMMANDS)]
    if environments != [*quoted[:2], "Jörg", "alice", "bob", *quoted[2:], "team:ci"]:
        problems.append(f"pwsh: {environments}")
    if ids != commits(env, work):
        problems.append(f"pwsh: {ids}")
    return problems


def main() -> int:
    slv = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/slv").resolve()
    wanted = sys.argv[2:]
    problems = [f"{name} is not installed" for name in wanted if not shutil.which(name)]
    tested = [name for name in wanted or SHELLS if shutil.which(name)]
    for name in tested:
        with tempfile.TemporaryDirectory(prefix="slv-completion-") as folder:
            env, work, strangers = prepare(slv, pathlib.Path(folder).resolve())
            if name == "pwsh":
                # Up to version 7.2, it leaves out empty arguments.
                for passing in ("Legacy", "Standard"):
                    problems += test_powershell(env, work, strangers, passing)
                continue
            problems += test_terminal(name, env, work, strangers)
            if name == "zsh":
                problems += test_installed_for_zsh(slv, env, work, strangers)
    print("\n".join(problems), file=sys.stderr, end="\n" if problems else "")
    print(f"completion in {', '.join(tested)}: {'FAILED' if problems else 'ok'}")
    return 1 if problems or not tested else 0


if __name__ == "__main__":
    raise SystemExit(main())
