"""Runs a program in a terminal of Windows, and reads what a person sees there or finds in the clipboard.

Python itself can't do that on Windows. But every terminal there does it with these functions, and they are the same
for SLV as a real window: https://learn.microsoft.com/windows/console/creating-a-pseudoconsole-session
"""
from __future__ import annotations

import _winapi
import codecs
import contextlib
import ctypes
import msvcrt
import os
import pathlib
import re
import subprocess
import sys
import threading
import time
from collections.abc import Iterator
from ctypes import wintypes

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1] / "terminal"))
import screen  # noqa: E402

WIDTH, HEIGHT = 120, 40
# What a terminal has to answer: where the cursor is, and what it can do.
ANSWERS = {"\x1b[6n": b"\x1b[1;1R", "\x1b[c": b"\x1b[?61c"}
# A sequence that isn't complete yet
OPEN = re.compile(r"\x1b(\[[0-9;?>]*|\][^\x07\x1b]*|)$")

EXTENDED_STARTUPINFO_PRESENT = 0x00080000
CREATE_UNICODE_ENVIRONMENT = 0x00000400
STARTF_USESTDHANDLES = 0x00000100
PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE = 0x00020016
GMEM_MOVEABLE = 0x0002
CF_UNICODETEXT = 13


class Coord(ctypes.Structure):
    _fields_ = [("x", wintypes.SHORT), ("y", wintypes.SHORT)]


class StartupInfo(ctypes.Structure):
    _fields_ = [
        ("size", wintypes.DWORD),
        *((name, wintypes.LPWSTR) for name in ("reserved", "desktop", "title")),
        *((name, wintypes.DWORD) for name in ("x", "y", "width", "height", "columns", "rows", "colors", "flags")),
        ("show", wintypes.WORD), ("size_2", wintypes.WORD), ("reserved_2", ctypes.c_void_p),
        ("stdin", wintypes.HANDLE), ("stdout", wintypes.HANDLE), ("stderr", wintypes.HANDLE),
        ("attributes", ctypes.c_void_p),
    ]


class ProcessInformation(ctypes.Structure):
    _fields_ = [
        ("process", wintypes.HANDLE), ("thread", wintypes.HANDLE),
        ("process_id", wintypes.DWORD), ("thread_id", wintypes.DWORD),
    ]


windows = ctypes.WinDLL("kernel32", use_last_error=True)
windows.CreatePseudoConsole.argtypes = [
    Coord, wintypes.HANDLE, wintypes.HANDLE, wintypes.DWORD, ctypes.POINTER(wintypes.HANDLE),
]
windows.CreatePseudoConsole.restype = ctypes.c_long
windows.ClosePseudoConsole.argtypes = [wintypes.HANDLE]
windows.ClosePseudoConsole.restype = None
windows.InitializeProcThreadAttributeList.argtypes = [
    ctypes.c_void_p, wintypes.DWORD, wintypes.DWORD, ctypes.POINTER(ctypes.c_size_t),
]
windows.UpdateProcThreadAttribute.argtypes = [
    ctypes.c_void_p, wintypes.DWORD, ctypes.c_size_t, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p,
    ctypes.c_void_p,
]
windows.CreateProcessW.argtypes = [
    wintypes.LPCWSTR, wintypes.LPWSTR, ctypes.c_void_p, ctypes.c_void_p, wintypes.BOOL, wintypes.DWORD, ctypes.c_void_p,
    wintypes.LPCWSTR, ctypes.POINTER(StartupInfo), ctypes.POINTER(ProcessInformation),
]
windows.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
windows.GetExitCodeProcess.argtypes = [wintypes.HANDLE, ctypes.POINTER(wintypes.DWORD)]
windows.TerminateProcess.argtypes = [wintypes.HANDLE, wintypes.UINT]
windows.CloseHandle.argtypes = [wintypes.HANDLE]
windows.SetConsoleCtrlHandler.argtypes = [ctypes.c_void_p, wintypes.BOOL]
windows.GlobalAlloc.argtypes = [wintypes.UINT, ctypes.c_size_t]
windows.GlobalAlloc.restype = wintypes.HANDLE
windows.GlobalLock.argtypes = windows.GlobalUnlock.argtypes = [wintypes.HANDLE]
windows.GlobalLock.restype = ctypes.c_void_p
desktop = ctypes.WinDLL("user32", use_last_error=True)
desktop.OpenClipboard.argtypes = [wintypes.HWND]
desktop.GetClipboardData.argtypes = [wintypes.UINT]
desktop.SetClipboardData.argtypes = [wintypes.UINT, wintypes.HANDLE]
desktop.GetClipboardData.restype = desktop.SetClipboardData.restype = wintypes.HANDLE


def check(is_good: object) -> None:
    if not is_good:
        raise ctypes.WinError(ctypes.get_last_error())


@contextlib.contextmanager
def clipboard() -> Iterator[None]:
    # Another program may have it for a moment.
    is_open = any(desktop.OpenClipboard(None) or time.sleep(0.05) for _ in range(40))
    check(is_open)
    try:
        yield
    finally:
        desktop.CloseClipboard()


def copy(text: str) -> None:
    data = text.encode("utf-16-le") + b"\0\0"
    memory = windows.GlobalAlloc(GMEM_MOVEABLE, len(data))
    ctypes.memmove(windows.GlobalLock(memory), data, len(data))
    windows.GlobalUnlock(memory)
    with clipboard():
        check(desktop.EmptyClipboard())
        check(desktop.SetClipboardData(CF_UNICODETEXT, memory))


def copied() -> str:
    """The text in the clipboard"""
    with clipboard():
        memory = desktop.GetClipboardData(CF_UNICODETEXT)
        check(memory)
        text = ctypes.wstring_at(windows.GlobalLock(memory))
        windows.GlobalUnlock(memory)
    return text


def in_git_bash(command: list[str], folder: pathlib.Path, env: dict[str, str], lines: str = "") -> tuple[int, str]:
    """What a program does in the window that Git Bash has on many computers. That is no terminal for Windows: a
    program only gets two pipes with special names, and through them the lines that somebody types."""
    pipes, number = [], os.urandom(8).hex()
    for end in ("from", "to"):
        name = rf"\\.\pipe\msys-{number}-pty0-{end}-master"
        handle = _winapi.CreateNamedPipe(name, _winapi.PIPE_ACCESS_DUPLEX, 0, 1, 65536, 65536, 0, 0)
        pipes.append((msvcrt.open_osfhandle(handle, 0), os.open(name, os.O_RDWR | os.O_BINARY)))
    (keys, stdin), (output, stdout) = pipes
    no_window = subprocess.CREATE_NO_WINDOW
    with subprocess.Popen(
        command, cwd=folder, env=env, stdin=stdin, stdout=stdout, stderr=stdout, creationflags=no_window
    ) as program:
        os.close(stdin)
        os.close(stdout)
        os.write(keys, lines.encode())
        try:
            code = program.wait(30)
        except subprocess.TimeoutExpired:
            program.kill()
            raise
        finally:
            os.close(keys)
    with os.fdopen(output, "rb") as shown:
        return code, shown.read().decode()


class Console:
    """A window with one program in it"""

    def __init__(self, command: list[str], folder: pathlib.Path, env: dict[str, str]) -> None:
        self.command = command
        self.screen = screen.Screen(WIDTH, HEIGHT)
        self.raw = b""
        self.lock = threading.Lock()
        keys, self.keys = os.pipe()
        self.output, output = os.pipe()
        self.console = wintypes.HANDLE()
        ends = [msvcrt.get_osfhandle(end) for end in (keys, output)]
        problem = windows.CreatePseudoConsole(Coord(WIDTH, HEIGHT), *ends, 0, ctypes.byref(self.console))
        if problem:
            raise OSError(f"there is no terminal: {problem & 0xFFFFFFFF:#x}")
        os.close(keys)
        os.close(output)
        self.process = self._start(folder, env)
        self.reader = threading.Thread(target=self._read, daemon=True)
        self.reader.start()

    def _start(self, folder: pathlib.Path, env: dict[str, str]) -> int:
        size = ctypes.c_size_t()
        windows.InitializeProcThreadAttributeList(None, 1, 0, ctypes.byref(size))
        attributes = ctypes.create_string_buffer(size.value)
        check(windows.InitializeProcThreadAttributeList(attributes, 1, 0, ctypes.byref(size)))
        check(windows.UpdateProcThreadAttribute(
            attributes, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, self.console, ctypes.sizeof(self.console), None, None
        ))
        start = StartupInfo(size=ctypes.sizeof(StartupInfo), attributes=ctypes.addressof(attributes))
        # Without that, the program writes into the log of this test, if that isn't a terminal.
        start.flags = STARTF_USESTDHANDLES
        # Whoever has started this test may have turned off Ctrl+C, also for every program that it starts.
        windows.SetConsoleCtrlHandler(None, False)
        variables = "".join(f"{name}={value}\0" for name, value in sorted(env.items())) + "\0"
        started = ProcessInformation()
        check(windows.CreateProcessW(
            None, ctypes.create_unicode_buffer(subprocess.list2cmdline(self.command)), None, None, False,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT, ctypes.create_unicode_buffer(variables),
            str(folder), ctypes.byref(start), ctypes.byref(started),
        ))
        windows.CloseHandle(started.thread)
        return started.process

    def _read(self) -> None:
        decoder, rest = codecs.getincrementaldecoder("utf-8")("replace"), ""
        while True:
            try:
                chunk = os.read(self.output, 65536)
            except OSError:
                return
            if not chunk:
                return
            text = rest + decoder.decode(chunk)
            is_open = OPEN.search(text)
            text, rest = (text[: is_open.start()], text[is_open.start():]) if is_open else (text, "")
            with self.lock:
                self.raw += chunk
                screen.feed(self.screen, text.encode())
            for question, answer in ANSWERS.items():
                if question in text:
                    self.press(answer)

    def press(self, keys: str | bytes) -> None:
        os.write(self.keys, keys.encode() if isinstance(keys, str) else keys)

    def text(self) -> str:
        with self.lock:
            return self.screen.text().rstrip()

    def wait_for(self, wanted: str | re.Pattern[str], times: int = 1, seconds: float = 30) -> str:
        """The text on the screen that was wanted, as soon as it is there that often"""
        pattern = re.compile(re.escape(wanted)) if isinstance(wanted, str) else wanted
        deadline = time.time() + seconds
        while time.time() < deadline:
            # What the program has written before its end can still be on its way.
            is_over = self.exit_code(0) is not None
            if is_over:
                time.sleep(0.5)
            found = [match.group() for match in pattern.finditer(self.text())]
            if len(found) >= times:
                return found[-1]
            if is_over:
                break
            time.sleep(0.03)
        state = "it has ended" if self.exit_code(0) is not None else "it is still running"
        shown = f"{self.text()}\nThe last bytes are {self.raw[-200:]!r}"
        raise AssertionError(f"{getattr(wanted, 'pattern', wanted)!r} is missing, {state}:\n{shown}")

    def exit_code(self, seconds: float) -> int | None:
        """Nothing if the program is still running after this time."""
        if windows.WaitForSingleObject(self.process, int(seconds * 1000)):
            return None
        code = wintypes.DWORD()
        check(windows.GetExitCodeProcess(self.process, ctypes.byref(code)))
        return code.value

    def end(self, seconds: float = 30) -> tuple[int, str]:
        """Waits until the program has ended. Returns its exit code, and what is on the screen then."""
        code = self.exit_code(seconds)
        if code is None:
            raise AssertionError(f"{self.command[1:]} doesn't come to an end:\n{self.text()}")
        self.close()
        return code, self.text()

    def close(self) -> None:
        if self.process:
            windows.TerminateProcess(self.process, 1)
            # The terminal shows the rest before it goes away.
            windows.ClosePseudoConsole(self.console)
            self.reader.join(10)
            os.close(self.keys)
            os.close(self.output)
            windows.CloseHandle(self.process)
            self.process = 0

    def __enter__(self) -> Console:
        return self

    def __exit__(self, *_: object) -> None:
        self.close()
