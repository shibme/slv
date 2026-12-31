#!/usr/bin/env python3
"""Answers what `slv` asks, like a person in a terminal, with an empty folder for what SLV keeps.

    python3 tests/terminal/cli.py path/to/slv
"""
from __future__ import annotations

import collections.abc
import contextlib
import fcntl
import functools
import http.server
import json
import os
import pathlib
import pty
import re
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "web")]
import gitserver  # noqa: E402
import keychain  # noqa: E402

BIN = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/slv").resolve()
SLV = keychain.command(BIN)
ANSI_RE = re.compile(r"\x1b\[[0-9;?]*[ -/]*[@-~]")
# It shows what somebody types, waits for the end of a line, and Ctrl+C ends a program.
NORMAL = termios.ECHO | termios.ICANON | termios.ISIG


def talk(
    args: list[str], steps: list[tuple[str, str]], cwd: pathlib.Path, env: dict[str, str], width: int = 120,
) -> tuple[int, str]:
    """Runs `slv` in a terminal, and presses the keys of a step as soon as its text is there. Returns the exit
    code, or the negative number of a signal, and everything that was visible."""
    pid, master = pty.fork()
    if pid == 0:
        os.chdir(cwd)
        fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 40, width, 0, 0))
        os.execve(SLV[0], [*SLV, *args], env)
    shown, position, steps = "", 0, list(steps)
    deadline = time.time() + 30
    while time.time() < deadline:
        while steps and (place := shown.find(steps[0][0], position)) >= 0:
            position = place + len(steps[0][0])
            os.write(master, steps.pop(0)[1].encode())
        if not select.select([master], [], [], 0.1)[0]:
            continue
        try:
            chunk = os.read(master, 65536)
        except OSError:  # That's how Linux says that nobody is there any more.
            break
        if not chunk:
            break
        shown = ANSI_RE.sub("", shown + chunk.decode("utf-8", "replace")).replace("\r\n", "\n")
    else:
        os.kill(pid, signal.SIGKILL)
    _, status = os.waitpid(pid, 0)
    modes = termios.tcgetattr(master)[3]
    os.close(master)
    assert not steps, f"{args}: {steps[0][0]!r} is missing in {shown!r}"
    assert modes & NORMAL == NORMAL, f"{args}: the terminal is not back to normal after {shown!r}"
    return os.waitstatus_to_exitcode(status), shown


def run_isolated(args: list[str], cwd: pathlib.Path, env: dict[str, str]) -> subprocess.CompletedProcess[str]:
    proc = subprocess.run(
        [*SLV, *args],
        cwd=cwd,
        env=env,
        capture_output=True,
        text=True,
        timeout=30,
    )
    if proc.returncode != 0:
        raise AssertionError(f"{args} failed: {proc.stdout}\n{proc.stderr}")
    return proc


def new_environment(name: str, cwd: pathlib.Path, env: dict[str, str]) -> tuple[str, str]:
    """Creates an environment and returns its public and its secret key."""
    out = run_isolated(["env", "new", "service", "direct", "--name", name, "--ecc"], cwd, env).stdout
    lines = [line.strip().split(":", 1) for line in out.splitlines() if ":" in line]
    fields = {name: value.strip() for name, value in lines}
    return fields["Public Key"], fields["Secret Key"]


def check_unanswered_questions(work: pathlib.Path, env: dict[str, str], secret_key: str) -> None:
    """Without a terminal, nothing may be replaced, and a script has to notice."""
    vault = ["-v", "pty.slv.yaml", "-n", "interactive_secret"]
    reader = {**env, "SLV_ENV_SECRET_KEY": secret_key}
    for args, given in ((["--value", "-"], "y\nnew value"), (["--value", "new value"], "")):
        proc = subprocess.run(
            [*SLV, "vault", "put", *vault, *args],
            cwd=work, env=env, input=given, capture_output=True, text=True, timeout=30,
        )
        assert proc.returncode == 1, f"put {args} ended with {proc.returncode}: {proc.stdout}"
        assert "Add --force to replace it." in proc.stderr, proc.stderr
        assert run_isolated(["vault", "get", *vault], work, reader).stdout.strip() == "hidden-value-123"
    subprocess.run(
        [*SLV, "vault", "put", *vault, "--value", "-", "--force"],
        cwd=work, env=env, input="new value", check=True, capture_output=True, text=True, timeout=30,
    )
    assert run_isolated(["vault", "get", *vault], work, reader).stdout.strip() == "new value"


def paste(text: str, args: list[str], cwd: pathlib.Path, env: dict[str, str]) -> str:
    """Pastes a text as a secret, like a terminal does. Returns everything that was visible."""
    pid, master = pty.fork()
    if pid == 0:
        os.chdir(cwd)
        os.execve(SLV[0], [*SLV, *args], env)

    def write(keys: bytes) -> None:
        with contextlib.suppress(OSError):
            while keys:
                keys = keys[os.write(master, keys):]

    shown, keys = b"", text.replace("\n", "\r").encode()
    deadline = time.time() + 20
    while time.time() < deadline:
        if not select.select([master], [], [], 0.1)[0]:
            continue
        try:
            chunk = os.read(master, 65536)
        except OSError:  # That's how Linux says that nobody is there any more.
            break
        if not chunk:
            break
        shown += chunk
        if keys and b"or Ctrl+D:" in shown:
            if b"\x1b[?2004h" in shown:
                keys = b"\x1b[200~" + keys + b"\x1b[201~"
            threading.Thread(target=write, args=(keys + b"\r\r\r",), daemon=True).start()
            keys = b""
    else:
        os.kill(pid, signal.SIGKILL)
    os.waitpid(pid, 0)
    os.close(master)
    return shown.decode("utf-8", "replace")


def check_pasted_texts(work: pathlib.Path, env: dict[str, str], secret_key: str) -> None:
    """A pasted text has to be in the vault as it is, and it must never be visible."""
    texts = {
        # Two empty lines end the input, but not in the middle of what was pasted.
        "with_empty_lines": ("xterm", "secret 1\n\n\nsecret\t2"),
        "long": ("xterm", "\n".join(f"{number} {'secret' * 10}" for number in range(200))),
        # A terminal that doesn't say what was pasted
        "long_in_a_simple_terminal": ("dumb", "\n".join(f"{number}\t{'secret' * 10}" for number in range(200))),
    }
    reader = {**env, "SLV_ENV_SECRET_KEY": secret_key}
    for name, (term, text) in texts.items():
        shown = paste(text, ["vault", "put", "-v", "pty.slv.yaml", "-n", name], work, {**env, "TERM": term})
        shown, _, done = shown.partition("or Ctrl+D:")[2].partition("Added ")
        assert done, f"{name}: SLV doesn't come to an end: {shown[-300:]!r}"
        assert "secret" not in shown, f"{name}: a part of the secret is visible: {shown[-300:]!r}"
        got = run_isolated(["vault", "get", "-v", "pty.slv.yaml", "-n", name], work, reader).stdout
        assert got.removesuffix("\n") == text, f"{name}: {len(got)} characters instead of {len(text)}: {got[:300]!r}"


def check_answers(work: pathlib.Path, env: dict[str, str], secret_key: str) -> None:
    """One key is an answer. Everything but `y` means no, or nothing."""
    vault = ["-v", "pty.slv.yaml", "-n", "interactive_secret"]
    question = "Replace interactive_secret in pty.slv.yaml? [y/N] "
    reader = {**env, "SLV_ENV_SECRET_KEY": secret_key}

    def value() -> str:
        return run_isolated(["vault", "get", *vault], work, reader).stdout.removesuffix("\n")

    def replace(keys: str, new: str) -> tuple[int, str]:
        return talk(["vault", "put", *vault, "--value", new], [(question, keys)], work, env)

    before = value()
    for name, keys in (("n", "n"), ("Enter", "\r"), ("Esc", "\x1b"), ("Ctrl+D", "\x04"), ("up, x and n", "\x1b[Axn")):
        code, shown = replace(keys, "not wanted")
        assert (code, value()) == (1, before), f"{name}: {code}: {shown}"
        assert shown == f"{question}n\nNothing was changed.\n", f"{name}: {shown!r}"
    code, shown = replace("\x03", "not wanted")
    assert (code, value()) == (-signal.SIGINT, before), f"Ctrl+C: {code}: {shown}"
    # What somebody pastes here was meant for another place.
    assert replace("\x1b[200~y\ry\r\x1b[201~n", "not wanted")[0] == 1 and value() == before
    code, shown = replace("y", "by a single key")
    assert (code, value()) == (0, "by a single key"), f"y: {code}: {shown}"
    assert shown == f"{question}y\n✓ Replaced interactive_secret in pty.slv.yaml\n", repr(shown)

    # Many write `yes` and Enter. The rest of that must never become a part of the secret.
    prompt = "Value of interactive_secret (stays hidden). Press Enter three times to finish, or Ctrl+D:\n"
    for habit in ("y", "y\r", "yes\r"):
        steps = [(question, habit), (prompt, "line 1\rline 2\r\r\r")]
        code, shown = talk(["vault", "put", *vault], steps, work, env)
        assert (code, value()) == (0, "line 1\nline 2"), f"{habit!r}: {code}: {value()!r}: {shown!r}"
        assert "line" not in shown, repr(shown)
    code, shown = talk(["vault", "put", *vault], [(question, "y"), (prompt, "ended by Ctrl+D\x04")], work, env)
    assert (code, value()) == (0, "ended by Ctrl+D"), f"{code}: {shown!r}"
    code, shown = talk(["vault", "put", *vault, "--force"], [(prompt, "never mind\x03")], work, env)
    assert (code, value()) == (-signal.SIGINT, "ended by Ctrl+D"), f"{code}: {shown!r}"
    run_isolated(["vault", "put", *vault, "--force", "--value", before], work, env)

    # Several names are one question, and it names all of them.
    names = [f"IMPORTED_{number}" for number in range(8)]
    (work / "many.env").write_text("".join(f"{name}=x\n" for name in names))
    args = ["vault", "put", "-v", "pty.slv.yaml", "--file", "many.env"]
    run_isolated(args, work, env)
    code, shown = talk(args, [("[y/N] ", "y")], work, env)
    assert code == 0 and all(name in shown for name in names), f"{code}: {shown}"


def check_passwords(base: pathlib.Path, env: dict[str, str]) -> None:
    """Whoever makes a mistake gets told what it is, and can try again."""
    work, env = base / "work", {**env, "SLV_APP_DATA_DIR": str(base / "own")}
    first, second, again = "New password: ", "The same again: ", "Try again: "
    right = "Correct-Horse-1"
    steps = [
        (first, "short\r"), (again, ""), (first, right + "\r"), (second, "Correct-Horse-2\r"), (again, ""),
        # Many don't wait for the second question.
        (first, f"{right}\r{right}\r"),
    ]
    create = ["env", "new", "self", "-n", "alice", "--ecc"]
    code, shown = talk(create, [(first, "\x04")], work, env)
    assert code == 1 and shown.endswith(f"\n{first}\nerror: nothing was entered\n"), f"{code}: {shown}"
    assert not list((base / "own").glob(".self")), "Ctrl+D has created an environment"
    code, shown = talk(create, steps, work, env)
    assert code == 0 and "✓ Created your environment alice" in shown, f"{code}: {shown}"
    assert "Your password needs at least 10 characters, an upper-case letter" in shown, shown
    assert "the password still needs at least 10 characters, an upper-case letter, a digit and" in shown, shown
    assert "the two were not the same" in shown and "orse" not in shown, shown

    # SLV doesn't offer to remember the password, because there is no keychain here.
    run_isolated(["vault", "new", "-v", "own.slv.yaml", "--env-self"], work, env)
    run_isolated(["vault", "put", "-v", "own.slv.yaml", "-n", "A", "--value", "mine"], work, env)
    get, question = ["vault", "get", "-v", "own.slv.yaml", "-n", "A"], "Password of your environment: "
    for wrong in ("wrong", ""):
        code, shown = talk(get, [(question, wrong + "\r"), ("Try again.", ""), (question, right + "\r")], work, env)
        assert code == 0 and shown.endswith("\nmine\n"), f"{wrong!r}: {code}: {shown}"
    # It takes a while to try a password. Whoever notices a typo is already typing the right one then, and that
    # must not be visible, either.
    code, shown = talk(get, [(question, "wrong\r"), ("\n", right + "\r")], work, env)
    assert code == 0 and shown.endswith(f"\n{question}\nmine\n") and "orse" not in shown, f"{code}: {shown}"
    code, shown = talk(get, [(question, right + "\r"), ("\n", "\x03")], work, env)
    assert (code, shown) == (-signal.SIGINT, f"{question}\n"), f"{code}: {shown}"
    code, shown = talk(get, [(question, "\x04")], work, env)
    assert (code, shown) == (1, f"{question}\nerror: nothing was entered\n"), f"{code}: {shown}"
    code, shown = talk(get, [(question, "wrong\r")] * 3, work, env)
    assert code == 4 and "error: the password is wrong" in shown, f"{code}: {shown}"
    proc = subprocess.run([*SLV, *get], cwd=work, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True)
    assert proc.returncode == 4 and "SLV_ENV_SECRET_PASSWORD" in proc.stderr, f"{proc.returncode}: {proc.stderr}"

    # Nobody can undo these, so they take the whole word.
    (own,), whole = (base / "own").glob(".self"), "Type yes to go on: "
    before = own.read_text()
    for args in (create, ["system", "reset"], ["system", "reset", "--yes"]):
        for answer in ("y\r", "\r", "no\r", "\x04"):
            code, shown = talk(args, [(whole, answer)], work, env)
            assert code == 1 and own.read_text() == before, f"{args}, {answer!r}: {code}: {shown}"
            assert "Secret Binding:  SLV_ESB_" in shown and shown.endswith("\nNothing was changed.\n"), shown
    code, shown = talk(["system", "reset"], [(whole, "yes\r")], work, env)
    assert code == 0 and not (base / "own").exists(), f"{code}: {shown}"
    assert "\n✓ Deleted your environment alice and all profiles on this computer\n" in shown, shown
    assert shown.endswith("in the keychain, it is still there, under the name slv.\n"), shown
    # Now there is nothing left, and that is what the command is for.
    again = run_isolated(["system", "reset", "--yes"], work, env)
    assert again.stderr == "Deleted all profiles on this computer\n", again.stderr

    # The other way around, with a definition and a binding that nobody sees.
    fields = dict(re.findall(r"^(Secret Binding|Env Definition): +(\S+)$", shown, re.MULTILINE))
    use, prompt = ["env", "set-self", "-e", fields["Env Definition"]], "Secret binding (stays hidden): "
    binding = fields["Secret Binding"]
    code, shown = talk(use, [(prompt, binding[:-20] + "\r")], work, env)
    assert code == 1 and "or only a part of one" in shown and not (base / "own/.self").exists(), f"{code}: {shown}"
    code, shown = talk(use, [(prompt, binding + "\r")], work, env)
    assert code == 0 and "✓ This computer uses the environment alice now" in shown, f"{code}: {shown}"
    assert own.read_text() == before


LOOK = """
look.slv.yaml    3 values, 1 reader

NAME        VALUE                    TYPE     ENCRYPTED
API_KEY     pay-4fQ2m9LkVx7T         secret   01 Jan 2026, 12:00
LOG_LEVEL   info                     plain
MOTTO       Keep it in the open,     secret   01 Jan 2026, 12:00
            but keep it closed.

READER      PUBLIC KEY
(unknown)   SLV_EPK_AEAU…WXYZ
"""


def check_look(work: pathlib.Path, env: dict[str, str]) -> None:
    """In a terminal, everything fits into the window, and long keys are short."""
    public_key, secret_key = new_environment("ci", work, env)
    vault, reader = ["-v", "look.slv.yaml"], {**env, "SLV_ENV_SECRET_KEY": secret_key}
    run_isolated(["vault", "new", *vault, "-k", public_key], work, env)
    for name, value, *more in (
        ("API_KEY", "pay-4fQ2m9LkVx7T"),
        ("MOTTO", "Keep it in the open, but keep it closed."),
        ("LOG_LEVEL", "info", "--plaintext"),
    ):
        run_isolated(["vault", "put", *vault, "-n", name, "--value", value, *more], work, env)
    code, shown = talk(["vault", *vault], [], work, reader, 64)
    same_every_time = re.sub(r"\d\d \w{3} \d{4}, \d\d:\d\d", "01 Jan 2026, 12:00", shown)
    same_every_time = same_every_time.replace(f"…{public_key[-4:]}\n", "…WXYZ\n")
    assert code == 0 and f"\n{same_every_time}" == LOOK, shown
    code, shown = talk(["vault", *vault], [], work, env, 64)
    assert code == 0 and shown.startswith("The values stay locked: "), shown
    assert "(locked)" in shown and "info" in shown and "pay" not in shown, shown

    code, shown = talk(["version"], [], work, env)
    assert "▓▓▓" in shown and "SLV Version  : v" in shown, shown
    assert "▓" not in run_isolated(["version"], work, env).stdout


def check_restore(work: pathlib.Path, env: dict[str, str], secret_key: str) -> None:
    """If nobody could get the value of today back, SLV says so before it replaces that."""
    vault = ["-v", "pty.slv.yaml", "-n", "interactive_secret"]
    reader = {**env, "SLV_ENV_SECRET_KEY": secret_key}

    def commit(message: str) -> None:
        for args in (["add", "pty.slv.yaml"], ["commit", "--quiet", "--message", message]):
            git = ["git", "-c", "user.name=Alice", "-c", "user.email=alice@example.com", *args]
            subprocess.run(git, cwd=work, env=env, check=True, timeout=30)

    def restore(key: str, expected: str) -> str:
        code, shown = talk(["vault", "restore", *vault, "--commit", "HEAD~1"], [("[y/N] ", key)], work, env)
        got = run_isolated(["vault", "get", *vault], work, reader).stdout.strip()
        assert got == expected, f"{got!r} instead of {expected!r}: {shown}"
        assert code == (0 if key == "y" else 1), f"{key} ended with {code}: {shown}"
        return shown

    subprocess.run(["git", "init", "--quiet"], cwd=work, env=env, check=True, timeout=30)
    commit("Add a vault")
    run_isolated(["vault", "put", *vault, "--value", "second value", "--force"], work, env)
    commit("Change a secret")
    assert "is in no commit" not in restore("n", "second value")
    run_isolated(["vault", "put", *vault, "--value", "not committed", "--force"], work, env)
    assert "is in no commit" in restore("n", "not committed")
    restore("y", "new value")


def check_stopped_program(work: pathlib.Path, env: dict[str, str], secret_key: str) -> None:
    """Whoever presses Ctrl+C means the program. It may have something to finish, and until then, no shell
    may be there again."""
    script = "trap 'echo finishing; sleep 0.5; echo finished; exit 3' INT; echo ready; while :; do sleep 0.1; done"
    program = ["vault", "run", "-v", "pty.slv.yaml", "--", "sh", "-c", script]
    code, shown = talk(program, [("ready", "\x03")], work, {**env, "SLV_ENV_SECRET_KEY": secret_key})
    assert code == 3 and shown.endswith("finishing\nfinished\n"), f"{code}: {shown}"


def check_without_data_directory(work: pathlib.Path, env: dict[str, str], secret_key: str) -> None:
    """Containers often have a read-only file system. Only what stores something there may fail."""
    a_file = work / "a-file"
    a_file.write_text("")
    env = {**env, "SLV_APP_DATA_DIR": str(a_file / "slv"), "SLV_ENV_SECRET_KEY": secret_key}
    got = run_isolated(["vault", "get", "-v", "pty.slv.yaml", "-n", "interactive_secret"], work, env)
    assert got.stdout.strip() == "new value", got.stdout
    proc = subprocess.run(
        [*SLV, "profile", "new", "http", "--name", "x", "--url", "http://127.0.0.1:1"],
        cwd=work, env=env, capture_output=True, text=True, timeout=30,
    )
    assert proc.returncode == 1 and proc.stderr.strip(), f"{proc.returncode}: {proc.stdout}{proc.stderr}"


def check_root_environment(base: pathlib.Path, env: dict[str, str]) -> None:
    """The root environment gets access to every vault, and keeps it when others lose theirs."""
    work, site = base / "work", base / "site"
    site.mkdir()
    keys = {name: new_environment(name, work, env) for name in ("me", "other", "root")}
    entries = {
        name: {"publicKey": public, "name": name, "type": "service"} for name, (public, _) in keys.items()
    }
    manifest = {"root": entries.pop("root"), "environments": {e["publicKey"]: e for e in entries.values()}}
    (site / "environments.yaml").write_text(json.dumps(manifest))
    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=site)
    handler.func.log_message = lambda *_: None
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        address = f"http://127.0.0.1:{server.server_port}"
        run_isolated(["profile", "new", "http", "--name", "team", "--url", address], work, env)
        run_isolated(["vault", "new", "-v", "team.slv.yaml", "--ecc", "-s", "me", "-s", "other"], work, env)
        before = run_isolated(["vault", "-v", "team.slv.yaml"], work, env).stdout
        assert all(public in before for public, _ in keys.values()), before
        reader = {**env, "SLV_ENV_SECRET_KEY": keys["me"][1]}
        run_isolated(["vault", "access", "rm", "-v", "team.slv.yaml", "--ecc", "-s", "other"], work, reader)
        after = run_isolated(["vault", "-v", "team.slv.yaml"], work, env).stdout
        assert keys["other"][0] not in after, "the removed environment still has access"
        assert keys["root"][0] in after, "the root environment has lost its access"
        assert keys["me"][0] in after, after
    finally:
        server.shutdown()


def check_refused_change(base: pathlib.Path, env: dict[str, str]) -> None:
    """On a protected branch, the list of a team only changes with a review. SLV has to say so, and may not
    believe in a change that nobody else has."""
    work, repositories, copy = base / "work", base / "repositories", base / "app/profiles/reviewed/data"
    repositories.mkdir()
    bare = gitserver.make_repository(repositories)
    server = gitserver.serve(repositories)

    def names() -> list[str]:
        listed = json.loads(run_isolated(["env", "ls", "--format", "json"], work, env).stdout)
        return sorted(entry["name"] for entry in listed)

    def refused(*args: str) -> None:
        proc = subprocess.run([*SLV, *args], cwd=work, env=env, capture_output=True, text=True, timeout=30)
        assert proc.returncode == 1, f"{args}: {proc.returncode} {proc.stdout}{proc.stderr}"
        assert "the server has refused the change: " in proc.stderr, proc.stderr
        assert "Changes must be made through a pull request." in proc.stderr, proc.stderr
        assert "--propose" in proc.stderr and "[Y/n]" not in proc.stderr, proc.stderr
        assert "\nAdded" not in proc.stderr and "Removed" not in proc.stderr, proc.stderr
        assert "name: bob" in (copy / "environments.yaml").read_text(), "the copy of the profile is gone"

    try:
        address = f"http://127.0.0.1:{server.server_port}/{bare.name}"
        who = ["--committer-name", "Alice", "--committer-email", "alice@example.com"]
        run_isolated(["profile", "new", "git", "--name", "reviewed", "--repo", address, *who], work, env)
        run_isolated(["profile", "activate", "--name", "reviewed"], work, env)
        run_isolated(["env", "new", "service", "direct", "--name", "bob", "--add"], work, env)

        gitserver.protect(bare)
        refused("env", "rm", "-s", "bob", "--yes")
        refused("env", "new", "service", "direct", "--name", "dana", "--add")
        assert names() == ["bob"], names()
        check_proposals(bare, work, env, names)

        # Up to version 0.34.0, SLV believed in such a change, and could never update its copy again.
        (copy / "environments.yaml").write_text("environments: {}\n")
        gitserver.git("commit", "--quiet", "--all", "-m", "Removing environment", cwd=copy)
        assert names() == [], names()
        (bare / "hooks/update").unlink()
        gitserver.git("clone", "--quiet", str(bare), "other", cwd=repositories)
        (repositories / "other/README.md").write_text("# With a review\n")
        gitserver.git("commit", "--quiet", "--all", "-m", "Say more", cwd=repositories / "other")
        gitserver.git("push", "--quiet", cwd=repositories / "other")
        warning = run_isolated(["profile", "sync"], work, env).stderr
        assert "a change to the profile reviewed never got from this computer to the server" in warning, warning
        assert names() == ["bob", "dana"], names()
        assert "warning" not in run_isolated(["profile", "sync"], work, env).stderr

        # Several changes at the same time wait for each other, so all of them get to the others.
        jobs = [f"job-{number}" for number in range(4)]
        create = [*SLV, "env", "new", "service", "direct", "--add", "--name"]
        output = {"stdout": subprocess.DEVNULL, "stderr": subprocess.PIPE, "text": True}
        running = [subprocess.Popen([*create, job], cwd=work, env=env, **output) for job in jobs]
        for proc in running:
            _, problem = proc.communicate(timeout=60)
            assert proc.returncode == 0, problem
        listed = gitserver.git("show", "main:environments.yaml", cwd=bare)
        assert all(f"name: {name}\n" in listed for name in ["bob", "dana", *jobs]), listed

        # If the server is gone, the new environment is still there, and nobody talks about a review.
        server.shutdown()
        server.server_close()
        result = subprocess.run([*create, "eve"], cwd=work, env=env, capture_output=True, text=True, timeout=60)
        assert result.returncode == 1 and "Secret Key: " in result.stdout, result
        assert "It exists now, so add it with `slv env add` and its definition.\n" in result.stderr, result.stderr
    finally:
        server.shutdown()


def check_proposals(
    bare: pathlib.Path, work: pathlib.Path, env: dict[str, str], names: collections.abc.Callable[[], list[str]],
) -> None:
    """If the server only takes changes with a review, SLV can put them on a branch of their own."""

    def branches() -> list[str]:
        return gitserver.git("branch", "--format=%(refname:short)", cwd=bare).split()

    def listed(branch: str) -> list[str]:
        return sorted(re.findall(r"name: (.+)", gitserver.git("show", f"{branch}:environments.yaml", cwd=bare)))

    created = run_isolated(["env", "new", "service", "direct", "--name", "dana", "--format", "json"], work, env)
    dana = json.loads(created.stdout)["definition"]
    add = ["env", "add", "--env-def", dana]
    question = (
        "Your team reviews changes to the profile reviewed first.\nPut this change on a branch of its own? [Y/n] "
    )
    for keys in ("n", "\x1b", "\x1b[200~y\r\x1b[201~n"):
        code, shown = talk(add, [(question, keys)], work, env)
        assert (code, shown) == (1, f"{question}n\nNothing was changed.\n"), f"{keys!r}: {code} {shown}"
    # What somebody typed while the server was busy isn't an answer to this, such as an Enter behind the last answer.
    for args, first in ((add, ("", "y\r\r")), (["env", "rm", "-s", "bob"], ("[y/N] ", "y\r"))):
        code, shown = talk(args, [first, (question, "n")], work, env)
        assert code == 1 and shown.endswith(f"{question}n\nNothing was changed.\n"), f"{code} {shown}"
    assert branches() == ["main"], branches()

    # An option that says "Don't ask" means every question.
    code, shown = talk(["env", "rm", "-s", "bob", "--yes"], [], work, env)
    assert code == 1 and "[Y/n]" not in shown and "--propose puts this one on a branch" in shown, f"{code} {shown}"
    assert branches() == ["main"], branches()

    # Whoever wants to add somebody most likely wants this as well, so Enter means yes here.
    code, shown = talk(add, [(question, "\r")], work, env)
    assert code == 0, shown
    assert shown == (
        f"{question}y\n"
        "✓ Sent the change to the branch slv/add-dana\n"
        "The profile reviewed stays as it is until somebody merges that into main.\n"
        "Open the pull request: https://git.example.com/our-team/profile/pull/new/slv/add-dana\n"
    ), shown
    assert (names(), listed("main"), listed("slv/add-dana")) == (["bob"], ["bob"], ["bob", "dana"])
    commit = gitserver.git("log", "-1", "--format=%an: %s", "slv/add-dana", cwd=bare)
    assert commit == "Alice: Add the environment dana", commit

    # A script says that in advance. So nobody has to wait for the server to refuse something first.
    for args in (["rm", "-s", "bob", "--yes"], ["new", "service", "direct", "--name", "Carol (ops)"], add[1:]):
        result = run_isolated(["env", *args, "--propose"], work, env)
        assert "Sent the change to the branch slv/" in result.stderr and "slv/" not in result.stdout, result
    proposed = ["main", "slv/add-carol-ops", "slv/add-dana", "slv/add-dana-2", "slv/remove-bob"]
    assert (names(), branches()) == (["bob"], proposed), branches()
    assert (listed("slv/remove-bob"), listed("slv/add-carol-ops")) == ([], ["Carol (ops)", "bob"])

    # Once somebody has merged it, it is like every other change.
    gitserver.git("update-ref", "refs/heads/main", "slv/add-dana", cwd=bare)
    run_isolated(["profile", "sync"], work, env)
    assert names() == ["bob", "dana"], names()
    result = run_isolated([*add, "--propose"], work, env)
    assert (result.stderr, branches()) == ("Updated dana in the profile reviewed\n", proposed), result

    # Some servers don't take every branch either.
    gitserver.protect(bare, "refs/heads/*")
    result = subprocess.run(
        [*SLV, "env", "rm", "-s", "bob", "--yes", "--propose"], cwd=work, env=env, capture_output=True, text=True,
    )
    assert result.returncode == 1 and "refused the branch slv/remove-bob-2: " in result.stderr, result
    assert (names(), branches()) == (["bob", "dana"], proposed), branches()


def main() -> int:
    if not BIN.exists():
        print(f"missing slv binary: {BIN}", file=sys.stderr)
        return 1
    with tempfile.TemporaryDirectory(prefix="slv-cli-pty-") as tmp:
        base = pathlib.Path(tmp)
        for name in ("home", "app", "work"):
            (base / name).mkdir()
        env = {
            "PATH": os.environ.get("PATH", ""),
            "HOME": str(base / "home"),
            "TMPDIR": str(base),
            "SLV_APP_DATA_DIR": str(base / "app"),
            "TERM": "xterm-256color",
            "NO_COLOR": "1",
            **keychain.ENV,
        }
        work = base / "work"
        out = run_isolated(["env", "new", "service", "direct", "--name", "pty-test"], work, env).stdout
        pk = next(line.split(":", 1)[1].strip() for line in out.splitlines() if line.strip().startswith("Public Key:"))
        sk = next(line.split(":", 1)[1].strip() for line in out.splitlines() if line.strip().startswith("Secret Key:"))
        run_isolated(["vault", "new", "-v", "pty.slv.yaml", "--env-pubkey", pk], work, env)

        put = ["vault", "put", "-v", "pty.slv.yaml", "--name", "interactive_secret"]
        code, shown = talk(put, [("Value of interactive_secret", "hidden-value-123\n\n\n")], work, env)
        assert code == 0 and "hidden-value" not in shown, f"{code}: {shown}"
        got = run_isolated(
            ["vault", "get", "-v", "pty.slv.yaml", "-n", "interactive_secret"], work, {**env, "SLV_ENV_SECRET_KEY": sk}
        ).stdout.strip()
        assert got == "hidden-value-123", f"unexpected secret value: {got!r}"
        check_look(work, env)
        check_answers(work, env, sk)
        check_unanswered_questions(work, env, sk)
        check_pasted_texts(work, env, sk)
        check_stopped_program(work, env, sk)
        check_without_data_directory(work, env, sk)
        check_restore(work, env, sk)
        check_root_environment(base, env)
        check_refused_change(base, env)
        check_passwords(base, env)
    print("questions of slv: ok")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
