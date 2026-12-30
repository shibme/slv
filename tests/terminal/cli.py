#!/usr/bin/env python3
"""Answers what `slv` asks, like a person in a terminal, with an empty folder for what SLV keeps.

    python3 tests/terminal/cli.py path/to/slv
"""
from __future__ import annotations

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

BIN = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/slv").resolve()
ANSI_RE = re.compile(r"\x1b\[[0-9;?]*[ -/]*[@-~]")


def read_until(fd: int, needle: bytes, timeout: float = 5.0) -> str:
    data = bytearray()
    deadline = time.time() + timeout
    while time.time() < deadline:
        ready, _, _ = select.select([fd], [], [], 0.1)
        if not ready:
            continue
        try:
            chunk = os.read(fd, 65536)
        except OSError:
            break
        if not chunk:
            break
        data.extend(chunk)
        if needle in data:
            return ANSI_RE.sub("", data.decode("utf-8", "replace"))
    raise AssertionError(f"timed out waiting for {needle!r}; got: {data.decode('utf-8', 'replace')!r}")


def run_isolated(args: list[str], cwd: pathlib.Path, env: dict[str, str]) -> subprocess.CompletedProcess[str]:
    proc = subprocess.run(
        [str(BIN), *args],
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
            [str(BIN), "vault", "put", *vault, *args],
            cwd=work, env=env, input=given, capture_output=True, text=True, timeout=30,
        )
        assert proc.returncode == 1, f"put {args} ended with {proc.returncode}: {proc.stdout}"
        assert "already exists. Use --force" in proc.stderr, proc.stderr
        assert run_isolated(["vault", "get", *vault], work, reader).stdout.strip() == "hidden-value-123"
    subprocess.run(
        [str(BIN), "vault", "put", *vault, "--value", "-", "--force"],
        cwd=work, env=env, input="new value", check=True, capture_output=True, text=True, timeout=30,
    )
    assert run_isolated(["vault", "get", *vault], work, reader).stdout.strip() == "new value"


def paste(text: str, args: list[str], cwd: pathlib.Path, env: dict[str, str]) -> str:
    """Pastes a text as a secret, like a terminal does. Returns everything that was visible."""
    pid, master = pty.fork()
    if pid == 0:
        os.chdir(cwd)
        os.execve(BIN, [str(BIN), *args], env)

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
        if keys and b"to submit." in shown:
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
        shown, _, done = shown.partition("to submit.")[2].partition("Successfully")
        assert done, f"{name}: SLV doesn't come to an end: {shown[-300:]!r}"
        assert "secret" not in shown, f"{name}: a part of the secret is visible: {shown[-300:]!r}"
        got = run_isolated(["vault", "get", "-v", "pty.slv.yaml", "-n", name], work, reader).stdout
        assert got.removesuffix("\n") == text, f"{name}: {len(got)} characters instead of {len(text)}: {got[:300]!r}"


def answer(args: list[str], keys: bytes, cwd: pathlib.Path, env: dict[str, str]) -> str:
    """Answers a question with yes or no. Returns everything that was visible."""
    pid, master = pty.fork()
    if pid == 0:
        os.chdir(cwd)
        os.execve(BIN, [str(BIN), *args], env)
    shown = read_until(master, b"(y/n)", 20)
    os.write(master, keys)
    with contextlib.suppress(OSError):
        while chunk := os.read(master, 65536):
            shown += chunk.decode("utf-8", "replace")
    _, status = os.waitpid(pid, 0)
    os.close(master)
    assert status == 0, f"{args} ended with {status}: {shown}"
    return shown


def check_restore(work: pathlib.Path, env: dict[str, str], secret_key: str) -> None:
    """If nobody could get the value of today back, SLV says so before it replaces that."""
    vault = ["-v", "pty.slv.yaml", "-n", "interactive_secret"]
    reader = {**env, "SLV_ENV_SECRET_KEY": secret_key}

    def commit(message: str) -> None:
        for args in (["add", "pty.slv.yaml"], ["commit", "--quiet", "--message", message]):
            git = ["git", "-c", "user.name=Alice", "-c", "user.email=alice@example.com", *args]
            subprocess.run(git, cwd=work, env=env, check=True, timeout=30)

    def restore(keys: bytes, expected: str) -> str:
        shown = answer(["vault", "restore", *vault, "--commit", "HEAD~1"], keys, work, env)
        got = run_isolated(["vault", "get", *vault], work, reader).stdout.strip()
        assert got == expected, f"{got!r} instead of {expected!r}: {shown}"
        return shown

    subprocess.run(["git", "init", "--quiet"], cwd=work, env=env, check=True, timeout=30)
    commit("Add a vault")
    run_isolated(["vault", "put", *vault, "--value", "second value", "--force"], work, env)
    commit("Change a secret")
    assert "isn't in any commit" not in restore(b"n\n", "second value")
    run_isolated(["vault", "put", *vault, "--value", "not committed", "--force"], work, env)
    assert "isn't in any commit" in restore(b"n\n", "not committed")
    restore(b"y\n", "new value")


def check_without_data_directory(work: pathlib.Path, env: dict[str, str], secret_key: str) -> None:
    """Containers often have a read-only file system. Only what stores something there may fail."""
    a_file = work / "a-file"
    a_file.write_text("")
    env = {**env, "SLV_APP_DATA_DIR": str(a_file / "slv"), "SLV_ENV_SECRET_KEY": secret_key}
    got = run_isolated(["vault", "get", "-v", "pty.slv.yaml", "-n", "interactive_secret"], work, env)
    assert got.stdout.strip() == "new value", got.stdout
    proc = subprocess.run(
        [str(BIN), "profile", "new", "http", "--name", "x", "--url", "http://127.0.0.1:1"],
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
        }
        work = base / "work"
        out = run_isolated(["env", "new", "service", "direct", "--name", "pty-test"], work, env).stdout
        pk = next(line.split(":", 1)[1].strip() for line in out.splitlines() if line.strip().startswith("Public Key:"))
        sk = next(line.split(":", 1)[1].strip() for line in out.splitlines() if line.strip().startswith("Secret Key:"))
        run_isolated(["vault", "new", "-v", "pty.slv.yaml", "--env-pubkey", pk], work, env)

        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
        def attach_tty() -> None:
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)

        proc = subprocess.Popen(
            [str(BIN), "vault", "put", "-v", "pty.slv.yaml", "--name", "interactive_secret"],
            cwd=work,
            env=env,
            stdin=slave,
            stdout=slave,
            stderr=slave,
            close_fds=True,
            preexec_fn=attach_tty,
        )
        os.close(slave)
        try:
            prompt = read_until(master, b"Enter the secret value")
            assert "interactive_secret" in prompt
            os.write(master, b"hidden-value-123\n\n\n")
            deadline = time.time() + 5
            while time.time() < deadline and proc.poll() is None:
                ready, _, _ = select.select([master], [], [], 0.1)
                if ready:
                    try:
                        os.read(master, 65536)
                    except OSError:
                        break
            proc.wait(timeout=5)
            if proc.returncode != 0:
                print(f"interactive put exited with {proc.returncode}", file=sys.stderr)
                return 1
        finally:
            try:
                os.close(master)
            except OSError:
                pass
            if proc.poll() is None:
                proc.kill()
        get_env = dict(env)
        get_env["SLV_ENV_SECRET_KEY"] = sk
        got = run_isolated(
            ["vault", "get", "-v", "pty.slv.yaml", "-n", "interactive_secret"], work, get_env
        ).stdout.strip()
        if got != "hidden-value-123":
            print(f"unexpected secret value: {got!r}", file=sys.stderr)
            return 1

        # Overwrite prompt: answering "n" aborts without changing the stored value.
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
        proc = subprocess.Popen(
            [str(BIN), "vault", "put", "-v", "pty.slv.yaml", "--name", "interactive_secret", "--value", "replacement"],
            cwd=work,
            env=env,
            stdin=slave,
            stdout=slave,
            stderr=slave,
            close_fds=True,
            preexec_fn=attach_tty,
        )
        os.close(slave)
        try:
            prompt = read_until(master, b"overwrite")
            assert "Secret already exists" in prompt
            os.write(master, b"n\n")
            deadline = time.time() + 5
            while time.time() < deadline and proc.poll() is None:
                ready, _, _ = select.select([master], [], [], 0.1)
                if ready:
                    try:
                        os.read(master, 65536)
                    except OSError:
                        break
            proc.wait(timeout=5)
            if proc.returncode != 0:
                print(f"overwrite prompt exited with {proc.returncode}", file=sys.stderr)
                return 1
        finally:
            try:
                os.close(master)
            except OSError:
                pass
            if proc.poll() is None:
                proc.kill()
        got = run_isolated(
            ["vault", "get", "-v", "pty.slv.yaml", "-n", "interactive_secret"], work, get_env
        ).stdout.strip()
        if got != "hidden-value-123":
            print(f"value changed after declining overwrite: {got!r}", file=sys.stderr)
            return 1
        check_unanswered_questions(work, env, sk)
        check_pasted_texts(work, env, sk)
        check_without_data_directory(work, env, sk)
        check_restore(work, env, sk)
        check_root_environment(base, env)
    print("questions of slv: ok")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
