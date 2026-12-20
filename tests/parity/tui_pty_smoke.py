#!/usr/bin/env python3
"""PTY smoke test for the Rust TUI using an isolated temp app-data dir.

Uses a minimal ANSI screen emulator so ratatui's diff updates are
reconstructed into the actual final screen rather than naively stripping ANSI.
"""
from __future__ import annotations

import fcntl
import os
import pathlib
import pty
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import termios
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import pty_screen  # noqa: E402

BIN = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/slv").resolve()
WIDTH, HEIGHT = 120, 40


def pump(master: int, raw: bytearray, seconds: float) -> None:
    deadline = time.time() + seconds
    while time.time() < deadline:
        ready, _, _ = select.select([master], [], [], 0.02)
        if not ready:
            continue
        try:
            chunk = os.read(master, 65536)
        except OSError:
            break
        if not chunk:
            break
        raw.extend(chunk)
        if b"\x1b[6n" in chunk:
            try:
                os.write(master, b"\x1b[1;1R")
            except OSError:
                pass


def screen_text(raw: bytes) -> str:
    screen = pty_screen.Screen(WIDTH, HEIGHT)
    pty_screen.feed(screen, raw)
    return screen.text()


def main() -> int:
    if not BIN.exists():
        print(f"missing slv binary: {BIN}", file=sys.stderr)
        return 1
    with tempfile.TemporaryDirectory(prefix="slv-tui-pty-") as tmp:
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
            "SLV_TUI_MOTION": "off",
        }
        fixture_vault = (
            pathlib.Path(__file__).resolve().parent
            / "fixtures/corpus/vaults/ecc.slv.yaml"
        )
        (base / "work" / "ecc.slv.yaml").write_bytes(fixture_vault.read_bytes())
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", HEIGHT, WIDTH, 0, 0))

        def controlling_tty() -> None:
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)

        proc = subprocess.Popen(
            [str(BIN), "tui"],
            cwd=base / "work",
            env=env,
            stdin=slave,
            stdout=slave,
            stderr=slave,
            close_fds=True,
            preexec_fn=controlling_tty,
        )
        os.close(slave)
        raw = bytearray()

        def expect(text: str, label: str) -> bool:
            if text in screen_text(bytes(raw)):
                return True
            print(f"missing {label}", file=sys.stderr)
            print(screen_text(bytes(raw)), file=sys.stderr)
            return False

        try:
            pump(master, raw, 0.8)
            os.write(master, b"x")  # skip splash
            pump(master, raw, 0.4)
            screen1 = screen_text(bytes(raw))
            for needle in ("Secure Local Vault", "Main Menu", "Vaults", "Profiles", "Environments"):
                if needle not in screen1:
                    print(f"main menu missing {needle}", file=sys.stderr)
                    return 1

            os.write(master, b"1")  # vault browser
            pump(master, raw, 0.3)
            if not expect("Directories", "directory pane") or not expect("Vault Files", "file pane"):
                return 1
            if "ecc.slv.yaml" not in screen_text(bytes(raw)):
                print("fixture vault not listed", file=sys.stderr)
                return 1

            os.write(master, b"\t")  # focus file list
            pump(master, raw, 0.15)
            os.write(master, b"\r")  # open ecc.slv.yaml
            pump(master, raw, 0.4)
            text = screen_text(bytes(raw))
            for needle in ("Metadata", "Access", "Items", "ecc-vault", "plain_text"):
                if needle not in text:
                    print(f"vault view missing {needle}", file=sys.stderr)
                    return 1

            os.write(master, b"\t")  # access table
            pump(master, raw, 0.15)
            if not expect("Accessors:", "accessors status help"):
                return 1
            os.write(master, b"\t")  # items table
            pump(master, raw, 0.15)
            if not expect("Value", "items table Value column"):
                return 1

            os.write(master, b"3")  # environments
            pump(master, raw, 0.3)
            for needle in ("Session Environment", "Self Environment", "Browse Environments"):
                if not expect(needle, f"environment page {needle}"):
                    return 1

            os.write(master, b"5")  # help
            pump(master, raw, 0.3)
            if not expect("SLV TUI Help", "help page"):
                return 1

            os.write(master, b"\x03")
            pump(master, raw, 0.3)
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()
                print("TUI did not exit on Ctrl-C", file=sys.stderr)
                return 1
            if proc.returncode != 0:
                print(f"TUI exited with {proc.returncode}", file=sys.stderr)
                return 1
        finally:
            try:
                os.close(master)
            except OSError:
                pass
            if proc.poll() is None:
                proc.kill()
    print("TUI PTY smoke: ok")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
