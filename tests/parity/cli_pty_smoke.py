#!/usr/bin/env python3
"""PTY smoke test for interactive CLI prompts using isolated temp state."""
from __future__ import annotations

import fcntl
import os
import pathlib
import pty
import re
import select
import struct
import subprocess
import sys
import tempfile
import termios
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
    print("CLI PTY smoke: ok")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
