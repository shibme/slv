#!/usr/bin/env python3
"""Lets SLV for Mac keep its files and a password where they belong: in the folder of the user, and in the keychain.

    python3 tests/macos/keychain.py path/to/slv

This is only for Darling, see run.sh. On a real Mac, both would be those of whoever runs the test.
"""
from __future__ import annotations

import os
import pathlib
import pwd
import signal
import sys
import tempfile

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1] / "terminal"))
from cli import run_isolated, talk  # noqa: E402

PASSWORD = "Correct-Horse-1\r"
QUESTION = "Password of your environment: "
REMEMBER = "Remember this password in the keychain of this system? [y/N] "


def main() -> int:
    user = pwd.getpwuid(os.getuid())
    env = {"PATH": "/usr/bin:/bin", "HOME": f"/Users/{user.pw_name}", "TERM": "xterm-256color", "NO_COLOR": "1"}
    own = pathlib.Path(user.pw_dir) / ".darling/Users" / user.pw_name / "Library/Application Support/slv/.self"
    with tempfile.TemporaryDirectory(prefix="slv-keychain-") as tmp:
        work = pathlib.Path(tmp)
        if sys.platform != "linux" or "darwin/" not in run_isolated(["version"], work, env).stdout:
            print("this test only runs in Darling, see run.sh", file=sys.stderr)
            return 2

        create = ["env", "new", "self", "-n", "alice", "--ecc"]
        code, shown = talk(create, [("New password: ", PASSWORD), ("The same again: ", PASSWORD)], work, env)
        assert code == 0 and own.is_file(), f"{code}: {own}: {shown}"
        run_isolated(["vault", "new", "-v", "app.slv.yaml", "--env-self", "--ecc"], work, env)
        run_isolated(["vault", "put", "-v", "app.slv.yaml", "-n", "WORD", "--value", "hello"], work, env)

        get = ["vault", "get", "-v", "app.slv.yaml", "-n", "WORD"]
        for steps, end in (
            ([(QUESTION, PASSWORD), (REMEMBER, "\x03")], (-signal.SIGINT, "")),
            ([(QUESTION, PASSWORD), (REMEMBER, "n")], (0, "n\nhello\n")),
            ([(QUESTION, PASSWORD), (REMEMBER, "y")], (0, "y\nhello\n")),
            # Now SLV knows it.
            ([], (0, "hello\n")),
        ):
            code, shown = talk(get, steps, work, env)
            before = f"{QUESTION}\n{REMEMBER}" if steps else ""
            assert code == end[0] and shown.startswith(before + end[1]), f"{steps}: {code}: {shown}"
            assert "warning" not in shown, shown
        run = ["vault", "run", "-v", "app.slv.yaml", "--", "sh", "-c", "echo $WORD; exit 6"]
        code, shown = talk(run, [], work, env)
        assert (code, shown) == (6, "hello\n"), f"{code}: {shown}"

        code, shown = talk(["system", "reset"], [("Type yes to go on: ", "yes\r")], work, env)
        assert code == 0 and not own.exists(), f"{code}: {shown}"
    print("password in the keychain: ok")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
