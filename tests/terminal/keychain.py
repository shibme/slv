"""Keeps the tests away from the keychain, because there is only one: that of the person who runs them.

SLV then does the same as on a computer without a keychain.
"""
from __future__ import annotations

import pathlib
import sys

# On a Mac, SLV starts this program for everything that belongs into the keychain. Then macOS may open a window.
BLOCKED = '(version 1) (allow default) (deny process-exec* (literal "/usr/bin/security"))'
# On Linux, the keychain is a service that programs find with this.
ENV = {"DBUS_SESSION_BUS_ADDRESS": "disabled:"}


def command(binary: pathlib.Path) -> list[str]:
    """How to start SLV."""
    return ["/usr/bin/sandbox-exec", "-p", BLOCKED, str(binary)] if sys.platform == "darwin" else [str(binary)]
