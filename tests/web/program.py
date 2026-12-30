"""Runs `slv web` in a terminal and reads what a person sees there."""
from __future__ import annotations

import codecs
import fcntl
import os
import pathlib
import pty
import re
import select
import struct
import subprocess
import sys
import termios
import threading
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent / "terminal"))
import screen  # noqa: E402

WIDTH, HEIGHT = 110, 34
LINK = re.compile(r"http://127\.0\.0\.1:\d+/#[\w-]{43}(\.(light|dark))?")
ID = re.compile(r"\b[A-HJ-NP-Z2-9]{4}-[A-HJ-NP-Z2-9]{4}\b")
# On a Mac, SLV starts this program for everything that belongs into the keychain. Then macOS may open a window.
NO_KEYCHAIN = '(version 1) (allow default) (deny process-exec* (literal "/usr/bin/security"))'


def command(binary: pathlib.Path) -> list[str]:
    """How to start SLV. The keychain is not for tests, so it keeps everything in its own folder, as without one."""
    return ["/usr/bin/sandbox-exec", "-p", NO_KEYCHAIN, str(binary)] if sys.platform == "darwin" else [str(binary)]


class Program:
    def __init__(self, binary: pathlib.Path, folder: pathlib.Path, env: dict[str, str], *options: str) -> None:
        self.master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", HEIGHT, WIDTH, 0, 0))
        # Without a window, nothing opens the browser of whoever runs this, or gets into their clipboard.
        env = {**env, "TERM": "xterm-256color", "COLORTERM": "truecolor"}
        self.process = subprocess.Popen(
            [*command(binary), "web", "--no-open", *options],
            stdin=slave, stdout=slave, stderr=slave, cwd=folder, env=env, start_new_session=True,
        )
        os.close(slave)
        self.shown = screen.Screen(WIDTH, HEIGHT)
        self.raw = bytearray()
        self.decoder = codecs.getincrementaldecoder("utf-8")("replace")
        self.lock = threading.Lock()
        self.is_over = False
        self.reader = threading.Thread(target=self._read, daemon=True)
        self.reader.start()

    def _read(self) -> None:
        rest = ""
        while not self.is_over:
            try:
                ready, _, _ = select.select([self.master], [], [], 0.2)
                if not ready:
                    continue
                chunk = os.read(self.master, 65536)
            except (OSError, ValueError):
                return
            if not chunk:
                return
            if b"\x1b[6n" in chunk:
                os.write(self.master, b"\x1b[1;1R")
            with self.lock:
                self.raw.extend(chunk)
                text = rest + self.decoder.decode(chunk)
                # A sequence can come in two parts.
                cut = text.rfind("\x1b")
                is_open = cut >= 0 and not re.match(r"\x1b(\[[0-9;?>]*[@-~]|\][^\x07]*(\x07|\x1b\\)|[^\[\]])", text[cut:])
                rest = text[cut:] if is_open else ""
                screen.feed(self.shown, (text[:cut] if is_open else text).encode())

    def text(self) -> str:
        with self.lock:
            return self.shown.text()

    def wait_for(self, wanted: str | re.Pattern[str], seconds: float = 15) -> str:
        """The text on the screen that was wanted, as soon as it is there"""
        pattern = re.compile(re.escape(wanted)) if isinstance(wanted, str) else wanted
        deadline = time.time() + seconds
        while time.time() < deadline:
            found = pattern.search(self.text())
            if found:
                return found.group()
            if self.process.poll() is not None:
                break
            time.sleep(0.03)
        end = f"It has ended with {self.process.returncode}" if self.process.poll() is not None else "It is still running"
        read = f"{len(self.raw)} bytes, the last ones are {bytes(self.raw[-160:])!r}"
        raise AssertionError(f"{pattern.pattern!r} isn't in the terminal:\n{self.text()}\n{end}. {read}")

    def press(self, keys: str) -> None:
        os.write(self.master, keys.encode())

    def link(self) -> str:
        return self.wait_for(LINK)

    def new_link(self, offer: str = "Enter  new link") -> str:
        """After a session has ended"""
        self.wait_for(offer)
        self.press("\r")
        return self.link()

    def confirm(self) -> str:
        """Lets the browser in that waits, and returns the ID of the session"""
        self.wait_for("A browser wants to connect")
        session_id = self.wait_for(ID)
        self.wait_for("Enter  yes")
        self.press("\r")
        self.wait_for("Connected")
        return session_id

    def stop(self) -> None:
        if self.process.poll() is None:
            try:
                self.press("\x03")
                self.process.wait(timeout=5)
            except (OSError, subprocess.TimeoutExpired):
                self.process.kill()
                self.process.wait(timeout=5)
        # The next terminal gets the same number. If somebody still reads from it, they take away its output.
        self.is_over = True
        self.reader.join()
        os.close(self.master)
