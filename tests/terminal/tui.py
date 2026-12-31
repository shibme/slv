#!/usr/bin/env python3
"""Uses `slv tui` like a person does, in a terminal and with an empty folder for what SLV keeps.

    python3 tests/terminal/tui.py path/to/slv

`slv tui` only sends what changes. `screen.py` puts it together to what a person sees.
"""
from __future__ import annotations

import fcntl
import functools
import http.server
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
import threading
import time

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "web")]
import gitserver  # noqa: E402
import screen  # noqa: E402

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
    shown = screen.Screen(WIDTH, HEIGHT)
    screen.feed(shown, raw)
    return shown.text()


def cli(args: list[str], cwd: pathlib.Path, env: dict[str, str]) -> str:
    return subprocess.run(
        [str(BIN), *args], cwd=cwd, env=env, check=True, capture_output=True, text=True, timeout=30
    ).stdout


def new_environment(name: str, cwd: pathlib.Path, env: dict[str, str]) -> tuple[str, str]:
    """The public and the secret key"""
    created = cli(["env", "new", "service", "direct", "--name", name, "--ecc"], cwd, env)
    fields = dict(line.split(":", 1) for line in created.splitlines() if ":" in line)
    return fields["Public Key"].strip(), fields["Secret Key"].strip()


def check_root_environment(base: pathlib.Path, env: dict[str, str]) -> str:
    """Whoever gets access to a new vault, the root environment gets it too, for everybody to see."""
    work = base / "root"
    work.mkdir()
    env = {**env, "SLV_APP_DATA_DIR": str(base / "app-with-profile")}
    (root, _), (bob, _) = (new_environment(name, work, env) for name in ("recovery", "bob"))
    site = base / "site"
    site.mkdir()
    environment = "{{publicKey: {}, name: {}, type: service}}"
    (site / "environments.yaml").write_text(
        f"root: {environment.format(root, 'recovery')}\nenvironments:\n  {bob}: {environment.format(bob, 'bob')}\n"
    )
    handler = functools.partial(QuietHandler, directory=site)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    cli(["profile", "new", "http", "--name", "team", "--url", f"http://127.0.0.1:{server.server_port}"], work, env)
    server.shutdown()
    proc, master, raw = start(work, env)

    def press(keys: bytes, seconds: float = 0.3) -> str:
        os.write(master, keys)
        pump(master, raw, seconds)
        return screen_text(bytes(raw))

    try:
        pump(master, raw, 0.8)
        press(b" ")  # skip splash
        press(b"1a")
        # The letters j and k move the selection elsewhere, but here, they are part of a name.
        if "kafka-jobs.slv.yaml" not in press(b"kafka-jobs"):
            return f"the name can't be typed:\n{screen_text(bytes(raw))}"
        text = press(b"\t\tbob", 0.5)
        if "recovery" in text:
            return f"the root environment is there before anybody else:\n{text}"
        press(b"\x1b[B")
        text = press(b"\r", 0.5)
        if "recovery" not in text:
            return f"the root environment is not on the list:\n{text}"
        text = press(b"\x13", 0.8)
        if "recovery" not in text or "Root" not in text:
            return f"the root environment is not among the readers:\n{text}"
        press(b"\x03")
        if proc.wait(timeout=3) != 0:
            return f"TUI exited with {proc.returncode}"
    finally:
        stop(proc, master)
    content = (work / "kafka-jobs.slv.yaml").read_text()
    readers = content.count("SLV_EWK_")
    return "" if readers == 2 else f"{readers} readers instead of 2:\n{content}"


def follow(steps: list[tuple[bytes, str]], work: pathlib.Path, env: dict[str, str], ending: bytes = b"\x03") -> str:
    """Presses keys, and waits every time until this text is there"""
    proc, master, raw = start(work, env)
    try:
        pump(master, raw, 0.8)
        for keys, expected in [(b" ", "Main Menu"), *steps]:
            os.write(master, keys)
            deadline = time.time() + 20
            while expected not in screen_text(bytes(raw)):
                if time.time() > deadline:
                    return f"after {keys[:20]!r}, {expected!r} is missing:\n{screen_text(bytes(raw))}"
                pump(master, raw, 0.2)
        os.write(master, ending)
        deadline = time.time() + 20
        while proc.poll() is None and time.time() < deadline:
            # SLV can't end before somebody has read what it still writes. A Mac keeps less of that than Linux.
            pump(master, raw, 0.05)
        return "" if proc.poll() == 0 else f"TUI exited with {proc.poll()}"
    finally:
        stop(proc, master)


def check_rule_of_team(base: pathlib.Path, env: dict[str, str]) -> str:
    """If only the team gets access, nobody else can become a reader of a new vault, or of one that is there."""
    work, site = base / "rule", base / "site-with-rule"
    work.mkdir()
    site.mkdir()
    env = {**env, "SLV_APP_DATA_DIR": str(base / "app-with-rule")}
    (bob, secret_key), (stranger, _) = (new_environment(name, work, env) for name in ("bob", "stranger"))
    (site / "environments.yaml").write_text(f"environments:\n  {bob}: {{publicKey: {bob}, name: bob, type: user}}\n")
    rule = site / "settings.yaml"
    rule.write_text("accessOnlyForTeam: block\n")
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(QuietHandler, directory=site))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    address = f"http://127.0.0.1:{server.server_port}"
    cli(["profile", "new", "http", "--name", "team", "--url", address, "--sync-interval", "0s"], work, env)
    cli(["vault", "new", "-v", "old.slv.yaml", "--ecc", "-s", "bob"], work, env)
    env = {**env, "SLV_ENV_SECRET_KEY": secret_key}
    refusal, unknown = "and only its environments", "No information"

    def use(steps: list[tuple[bytes, str]]) -> str:
        return follow([(b"1", "old.slv.yaml"), *steps], work, env)

    try:
        name = [(b"a", "New Vault at"), (b"shop", "shop.slv.yaml")]
        create = [*name, (b"\t\t" + stranger.encode() + b"\r", unknown)]
        problem = use([*create, (b"\x13", refusal), (b"\r", "shop.slv.yaml")])
        if problem or (work / "shop.slv.yaml").exists():
            return problem or "there is a vault for a stranger"
        before = (work / "old.slv.yaml").read_text()
        edit = [(b"\t\r", "[UNLOCKED]"), (b"e", "Edit Vault at")]
        problem = use([*edit, (b"\t" + stranger.encode() + b"\r", unknown), (b"\x13", refusal)])
        if problem or (work / "old.slv.yaml").read_text() != before:
            return problem or "a stranger has got access"
        rule.write_text("accessOnlyForTeam: warn\n")
        problem = use([*create, (b"\x13", "Success: "), (b"\r", "Please note: ")])
        return problem or ("" if (work / "shop.slv.yaml").exists() else "there is no vault")
    finally:
        server.shutdown()


def use_git(base: pathlib.Path, env: dict[str, str]) -> tuple[http.server.ThreadingHTTPServer, pathlib.Path, dict[str, str]]:
    """A profile in a Git repository, with the environment of Bob in it"""
    base.mkdir()
    bare = gitserver.make_repository(base)
    server = gitserver.serve(base)
    env = {**env, "SLV_APP_DATA_DIR": str(base / "app")}
    address = f"http://127.0.0.1:{server.server_port}/{bare.name}"
    who = ["--committer-name", "Alice", "--committer-email", "alice@example.com"]
    cli(["profile", "new", "git", "--name", "team", "--repo", address, *who], base, env)
    cli(["env", "new", "service", "direct", "--name", "bob", "--add"], base, env)
    return server, bare, env


NO_DIALOG = "(Or enter EDS to parse)"  # A dialog covers that.


def check_early_keys(base: pathlib.Path, env: dict[str, str]) -> str:
    """What somebody types while SLV is busy can't close a message that nobody has seen yet. But it can end SLV."""
    server, _, env = use_git(base / "early", env)
    server.shutdown()
    server.server_close()
    remove = [(b"3", NO_DIALOG), (b"d", "Are you sure")]
    problem = follow([*remove, (b"y\r", "Error deleting environment"), (b"\r", NO_DIALOG)], base, env)
    return problem or follow(remove, base, env, b"y\x03")


def check_review(base: pathlib.Path, env: dict[str, str]) -> str:
    """If the server only takes changes to a profile with a review, they can wait on a branch of their own."""
    server, bare, env = use_git(base / "review", env)
    gitserver.protect(bare)
    question, link = "Put this change on a branch of its own?", "https://git.example.com/our-team/profile/pull/new/"
    still_there = "EDS has been copied to clipboard"  # A dialog covers that as well.
    remove = [(b"3", NO_DIALOG), (b"d", "Are you sure")]
    # Pressing a key twice while the server is busy doesn't answer the next question before anybody has seen it.
    refused = [*remove, (b"yy", question)]
    create = [
        (b"3", NO_DIALOG), (b"a", "Select Provider"), (b"\x1b[B\r", "Environment Metadata"),
        (b"dana\x13", "Add to active profile"), (b" \x13", question),
    ]
    try:
        for steps, branches in [
            ([*refused, (b"\x1b", NO_DIALOG)], ["main"]),
            ([*refused, (b"\r", f"{link}slv/remove-bob"), (b"\x1b", NO_DIALOG)], ["main", "slv/remove-bob"]),
            # The secret key is only there once, so it has to be there afterwards.
            ([*create, (b"\r", f"{link}slv/add-dana"), (b"\x1b", still_there), (b"\x1b[B" * 4 + b"x", "SLV_ESK_")],
             ["main", "slv/add-dana", "slv/remove-bob"]),
        ]:
            if problem := follow(steps, base, env):
                return problem
            there = gitserver.git("branch", "--format=%(refname:short)", cwd=bare).split()
            if there != branches:
                return f"the server has {there} instead of {branches}"
        listed = {name: gitserver.git("show", f"{name}:environments.yaml", cwd=bare) for name in there}
        names = {branch: [name for name in ("bob", "dana") if f"name: {name}" in text] for branch, text in listed.items()}
        wanted = {"main": ["bob"], "slv/add-dana": ["bob", "dana"], "slv/remove-bob": []}
        return "" if names == wanted else f"the branches have {names} instead of {wanted}"
    finally:
        server.shutdown()


class QuietHandler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_: object) -> None:
        pass


def check_secrets_on_screen(base: pathlib.Path, env: dict[str, str]) -> str:
    """Secrets are concealed until x is pressed, and a locked vault stays locked."""
    work = base / "secrets"
    work.mkdir()
    public_key, secret_key = new_environment("ci", work, env)
    vault = ["-v", "app.slv.yaml"]
    cli(["vault", "new", *vault, "--ecc", "-k", public_key], work, env)
    cli(["vault", "put", *vault, "-n", "db_password", "--value", "correct-horse-battery"], work, env)
    env = {**env, "SLV_ENV_SECRET_KEY": secret_key}
    proc, master, raw = start(work, env)
    secret = "correct-horse-battery"

    def press(keys: bytes, seconds: float = 0.3) -> str:
        os.write(master, keys)
        pump(master, raw, seconds)
        return screen_text(bytes(raw))

    try:
        pump(master, raw, 0.8)
        press(b" ")  # skip splash
        press(b"1")
        press(b"\t")
        text = press(b"\r\t\t")
        if "[UNLOCKED]" not in text or "db_password" not in text:
            return f"the vault is not open:\n{text}"
        if secret in text:
            return f"the secret is on the screen without being asked for:\n{text}"
        if secret not in press(b"x"):
            return f"x does not show the secret:\n{screen_text(bytes(raw))}"
        if secret in press(b"x"):
            return "x does not conceal the secret again"
        if "[LOCKED]" not in press(b"l", 0.5):
            return f"the vault does not stay locked:\n{screen_text(bytes(raw))}"
        if "[LOCKED]" not in press(b"r", 0.5):
            return "reloading has unlocked the vault"
        text = press(b"x")
        if secret in text or "Cannot show a secret" not in text:
            return f"a locked vault shows its secret:\n{text}"
        press(b"\x1b", 0.5)
        if "[UNLOCKED]" not in press(b"l", 0.5):
            return f"the vault does not open again:\n{screen_text(bytes(raw))}"
        if secret not in press(b"x"):
            return "x does not show the secret after unlocking"
        press(b"\x03")
        if proc.wait(timeout=3) != 0:
            return f"TUI exited with {proc.returncode}"
    finally:
        stop(proc, master)
    return ""


def check_pasted_secret(base: pathlib.Path, env: dict[str, str]) -> str:
    """A pasted text stays in its field, although the key Tab moves on to the next one."""
    work = base / "pasted"
    work.mkdir()
    public_key, secret_key = new_environment("paster", work, env)
    vault = ["-v", "app.slv.yaml"]
    cli(["vault", "new", *vault, "--ecc", "-k", public_key], work, env)
    env = {**env, "SLV_ENV_SECRET_KEY": secret_key}
    proc, master, raw = start(work, env)

    def press(keys: bytes, seconds: float = 0.3) -> None:
        os.write(master, keys)
        pump(master, raw, seconds)

    def paste(text: str) -> None:
        keys = text.replace("\n", "\r").encode()
        press(b"\x1b[200~" + keys + b"\x1b[201~" if b"\x1b[?2004h" in raw else keys)

    try:
        pump(master, raw, 0.8)
        press(b" ")  # skip splash
        press(b"1")
        press(b"\t")
        press(b"\r\t\t")
        press(b"a")
        press(b"\x1b[Z")  # the field before is the name
        paste("logins\n")
        press(b"\t")
        paste("alice\tpass word\n\n\nbob\t1\n")
        press(b"\x13", 0.8)
        press(b"\x03")
        if proc.wait(timeout=3) != 0:
            return f"TUI exited with {proc.returncode}"
    finally:
        stop(proc, master)
    content = (work / "app.slv.yaml").read_text()
    if "logins: SLV_" not in content:
        return f"the pasted secret isn't encrypted:\n{content}"
    stored = cli(["vault", "get", *vault, "-n", "logins"], work, env)
    return "" if stored.rstrip("\n") == "alice\tpass word\n\n\nbob\t1" else f"this isn't what was pasted: {stored!r}"


def check_question_before_plaintext(base: pathlib.Path, env: dict[str, str]) -> str:
    """Not every terminal marks a pasted text. A tab in it leads to the next field then, but no secret may become
    readable that way."""
    work = base / "unmarked"
    work.mkdir()
    public_key, secret_key = new_environment("reader", work, env)
    vault = ["-v", "app.slv.yaml"]
    cli(["vault", "new", *vault, "--ecc", "-k", public_key], work, env)
    env = {**env, "SLV_ENV_SECRET_KEY": secret_key}
    proc, master, raw = start(work, env)

    def press(keys: bytes, seconds: float = 0.3) -> str:
        os.write(master, keys)
        pump(master, raw, seconds)
        return screen_text(bytes(raw))

    try:
        pump(master, raw, 0.8)
        press(b" ")  # skip splash
        press(b"1")
        press(b"\t")
        press(b"\r\t\t")
        press(b"a")
        press(b"\x1b[Z")  # the field before is the name
        press(b"login\t")
        # This gets to the button that saves. What comes after it is no answer to the question.
        text = press(b"alice\tsecret\r\t\t\ry\ty\ry", 0.8)
        if "Save without encryption?" not in text:
            return f"nobody was asked:\n{text}\n{(work / 'app.slv.yaml').read_text()}"
        text = press(b"\r")
        if "Add New Item" not in text or "login" not in text:
            return f"the form is gone:\n{text}"
        press(b" ")  # the mark for the encryption
        press(b"\x13", 0.8)
        press(b"\x03")
        if proc.wait(timeout=3) != 0:
            return f"TUI exited with {proc.returncode}"
    finally:
        stop(proc, master)
    content = (work / "app.slv.yaml").read_text()
    return "" if "login: SLV_" in content and "alice" not in content else f"the secret isn't encrypted:\n{content}"


def check_history(base: pathlib.Path, env: dict[str, str]) -> str:
    """In a Git repository, everybody sees who has changed what, and an old value can come back."""
    work = base / "history"
    work.mkdir()
    public_key, secret_key = new_environment("team", work, env)
    vault = ["-v", "app.slv.yaml"]

    def git(author: str, *args: str) -> None:
        who = ["-c", f"user.name={author}", "-c", f"user.email={author.lower()}@example.com"]
        subprocess.run(["git", *who, *args], cwd=work, env=env, check=True, timeout=30)

    def change(author: str, message: str, value: str) -> None:
        cli(["vault", "put", *vault, "-n", "api_key", "--value", value, "--force"], work, env)
        git(author, "add", "app.slv.yaml")
        git(author, "commit", "--quiet", "--message", message)

    git("Alice", "init", "--quiet")
    cli(["vault", "new", *vault, "--ecc", "-k", public_key], work, env)
    change("Alice", "Add the vault", "first-value")
    change("Bob", "Rotate the key", "second-value")
    env = {**env, "SLV_ENV_SECRET_KEY": secret_key}
    proc, master, raw = start(work, env)

    def press(keys: bytes, seconds: float = 0.3) -> str:
        os.write(master, keys)
        pump(master, raw, seconds)
        return screen_text(bytes(raw))

    try:
        pump(master, raw, 0.8)
        press(b" ")  # skip splash
        press(b"1")
        press(b"\t")
        steps = {
            b"\r": ("Changed By", "Bob", "h: History"),
            b"h": ("Rotate the key", "Changed: api_key", "Alice", "Add the vault"),
            b"\x1b[B\r": ("Alice <alice@example.com>", "Added", "api_key"),
            b"\x1b[B\x1b[Bx": ("first-value",),
            b"b": ("It replaces the value of today",),
            b"y": ("has its old value",),
        }
        for keys, texts in steps.items():
            shown = press(keys, 0.6)
            missing = [text for text in texts if text not in shown]
            if missing:
                return f"after {keys!r}, {missing} is missing:\n{shown}"
        press(b"\x03")
        if proc.wait(timeout=3) != 0:
            return f"TUI exited with {proc.returncode}"
    finally:
        stop(proc, master)
    value = cli(["vault", "get", *vault, "-n", "api_key"], work, env)
    return "" if value.strip() == "first-value" else f"the old value isn't back: {value!r}"


def check_stopped_program(base: pathlib.Path, env: dict[str, str]) -> str:
    """Ctrl+C ends a program that somebody has started with the secrets of a vault, but not `slv tui`."""
    work = base / "program"
    work.mkdir()
    public_key, secret_key = new_environment("runner", work, env)
    vault = ["-v", "app.slv.yaml"]
    cli(["vault", "new", *vault, "--ecc", "-k", public_key], work, env)
    cli(["vault", "put", *vault, "-n", "WORD", "--value", "finished"], work, env)
    (work / "wait.sh").write_text("trap 'sleep 0.3; echo $WORD; exit 3' INT\necho ready\nwhile :; do sleep 0.1; done\n")
    proc, master, raw = start(work, {**env, "SLV_ENV_SECRET_KEY": secret_key})

    def press(keys: bytes, seconds: float = 0.4) -> str:
        os.write(master, keys)
        pump(master, raw, seconds)
        return screen_text(bytes(raw))

    try:
        pump(master, raw, 0.8)
        press(b" ")  # skip splash
        press(b"1")
        press(b"\t")
        press(b"\r")
        press(b"m")
        text = press(b"\x1b[F" + 4 * b"\x1b[A" + b"\r")  # the fifth item from the end
        if "Run with Vault Secrets" not in text:
            return f"the form for a command is not there:\n{text}"
        press(b"sh wait.sh")
        press(b"\x13", 1.0)
        if b"ready" not in raw:
            return f"the program doesn't start:\n{screen_text(bytes(raw))}"
        # The program needs a moment to end. Until then, every key is for it, so this Esc doesn't close the message.
        text = press(b"\x03\x1b", 1.5)
        if b"finished" not in raw or "exit status: 3" not in text:
            return f"the program could not finish its work:\n{text}"
        if proc.poll() is not None:
            return "Ctrl+C has ended `slv tui` along with the program"
        press(b"\x1b")
        press(b"\x03")
        if proc.wait(timeout=3) != 0:
            return f"TUI exited with {proc.returncode}"
    finally:
        stop(proc, master)
    return ""


def start(cwd: pathlib.Path, env: dict[str, str]) -> tuple[subprocess.Popen, int, bytearray]:
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", HEIGHT, WIDTH, 0, 0))

    def controlling_tty() -> None:
        os.setsid()
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)

    proc = subprocess.Popen(
        [str(BIN), "tui"],
        cwd=cwd,
        env=env,
        stdin=slave,
        stdout=slave,
        stderr=slave,
        close_fds=True,
        preexec_fn=controlling_tty,
    )
    os.close(slave)
    return proc, master, bytearray()


def stop(proc: subprocess.Popen, master: int) -> None:
    try:
        os.close(master)
    except OSError:
        pass
    if proc.poll() is None:
        proc.kill()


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
        fixture_vault = HERE.parent / "fixtures/vaults/ecc.slv.yaml"
        (base / "work" / "ecc.slv.yaml").write_bytes(fixture_vault.read_bytes())
        # A Mac checks a new program when it starts for the first time, and that takes a while.
        cli(["--version"], base / "work", env)
        proc, master, raw = start(base / "work", env)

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
            stop(proc, master)
        checks = (
            check_secrets_on_screen,
            check_pasted_secret,
            check_question_before_plaintext,
            check_history,
            check_stopped_program,
            check_root_environment,
            check_rule_of_team,
            check_early_keys,
            check_review,
        )
        problem = next(filter(None, (check(base, env) for check in checks)), "")
        if problem:
            print(problem, file=sys.stderr)
            return 1
    print("slv tui: ok")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
