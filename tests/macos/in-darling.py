#!/usr/bin/env python3
"""Runs a program for macOS in Darling, and looks like that program itself: in the same folder and terminal, and with
the same end.

    tests/macos/in-darling.py PROGRAM ARGUMENT...
"""
from __future__ import annotations

import os
import pwd
import signal
import subprocess
import sys

DARLING = "/opt/darling/bin/darling"
# The files of this machine, as run.sh has set it up. Darling itself only wants to know the rest of the path.
ROOT = "/Volumes/SystemRoot"


def main() -> int:
    program, *args = sys.argv[1:]
    os.chdir(os.getcwd().removeprefix(ROOT) or "/")
    # Every test has a home of its own, but there is only one Darling.
    env = {**os.environ, "DPREFIX": f"{pwd.getpwuid(os.getuid()).pw_dir}/.darling"}
    # The terminal sends Ctrl+C to both, and only the program knows what to do then.
    signal.signal(signal.SIGINT, lambda *_: None)
    code = subprocess.call([DARLING, "exec", program.removeprefix(ROOT), *args], env=env)
    if code > 128:
        # Like a shell, Darling only has a number if a signal has ended the program.
        number = code - 128
        if number != signal.SIGKILL:
            signal.signal(number, signal.SIG_DFL)
        os.kill(os.getpid(), number)
    return code


if __name__ == "__main__":
    raise SystemExit(main())
