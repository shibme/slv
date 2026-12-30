"""Records the screens of `slv tui` for the demo on the website.

Presses every key on every page in STATES, so that the demo leads exactly where
the program does. It creates an environment, a profile and vaults, so run it in
a container, with an `slv` for Linux (takes about 25 minutes):

    docker run --rm -v "$PWD:/repo" -v "$PWD/slv:/usr/local/bin/slv" debian sh -c '
        apt-get update -q && apt-get install -yq git python3 python3-pyte &&
        python3 /repo/website/data/record.py /repo/website/data/tui.json'

With `--check` in front of the file, it only opens every page once, and says
whether it still looks as it was recorded. CI does that with every build. The
version in the recording doesn't matter, because the website shows the one of
the latest release.
"""

import fcntl
import json
import os
import pty
import re
import select
import shutil
import struct
import subprocess
import sys
import termios
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from itertools import zip_longest
from multiprocessing import Pool, Queue
from pathlib import Path

import pyte

COLUMNS, ROWS = 120, 34
HOME = Path("/home/alice")
APP, WORK, SAVED = HOME / ".config/slv", HOME / "shop", Path("/tmp/app")
WORKERS = 6
PASSWORD = "Correct-Horse-9"
ENV = {
    "PATH": os.environ["PATH"], "HOME": str(HOME), "SLV_APP_DATA_DIR": str(APP),
    "TERM": "xterm-256color", "COLORTERM": "truecolor", "LANG": "C.UTF-8", "TZ": "UTC", "SLV_TUI_MOTION": "off",
}
ENTER, TAB, ESCAPE = "\r", "\t", "\x1b"
KEYS = ["1", "2", "3", "4", "5", "h", "j", "k", "m", "x", "l", ENTER, TAB, ESCAPE]
# Not a key: what happens if nobody presses one. A secret on the screen hides again.
WAIT, HIDES_AFTER = "wait", 10.6
# How long a page needs to appear after a key. A busy computer gets more time.
PAUSE, LONGER = 0.35, [1, 3]

# Every page, and the keys that lead to it from the start.
VAULT = "1\t\r"
STATES = {
    "menu": "", "menu-2": "j", "menu-3": "jj", "menu-4": "jjj", "menu-5": "jjjj",
    "vaults": "1", "vaults-2": "1j", "vaults-menu": "1m", "folder": "1j\r", "files": "1\t", "files-menu": "1\tm",
    "vault": VAULT, "vault-2": VAULT + "j", "vault-3": VAULT + "jj",
    "vault-menu": VAULT + "m", "vault-menu-2": VAULT + "mj",
    "access": VAULT + "\t", "access-2": VAULT + "\tj", "access-3": VAULT + "\tjj", "access-4": VAULT + "\tjjj", "access-menu": VAULT + "\tm",
    "reader": VAULT + "\t\r", "reader-2": VAULT + "\tj\r", "reader-3": VAULT + "\tjj\r", "reader-4": VAULT + "\tjjj\r",
    "items": VAULT + "\t\t", "items-2": VAULT + "\t\tj", "items-3": VAULT + "\t\tjj", "items-4": VAULT + "\t\tjjj",
    "items-shown": VAULT + "\t\tx", "items-2-shown": VAULT + "\t\tjx", "items-4-shown": VAULT + "\t\tjjjx",
    "value": VAULT + "\t\t\r", "value-2": VAULT + "\t\tj\r", "value-3": VAULT + "\t\tjj\r", "value-4": VAULT + "\t\tjjj\r",
    "value-shown": VAULT + "\t\t\rx", "value-2-shown": VAULT + "\t\tj\rx", "value-4-shown": VAULT + "\t\tjjj\rx",
    "locked": VAULT + "l", "locked-2": VAULT + "lj", "locked-3": VAULT + "ljj",
    "locked-access": VAULT + "l\t", "locked-access-2": VAULT + "l\tj", "locked-access-3": VAULT + "l\tjj", "locked-access-4": VAULT + "l\tjjj",
    "locked-items": VAULT + "\t\tl", "locked-items-2": VAULT + "\t\tlj", "locked-items-3": VAULT + "\t\tljj", "locked-items-4": VAULT + "\t\tljjj",
    "locked-show": VAULT + "\t\tlx", "locked-show-2": VAULT + "\t\tljx", "locked-show-4": VAULT + "\t\tljjjx",
    "locked-value": VAULT + "\t\tl\r", "locked-value-2": VAULT + "\t\tlj\r", "locked-value-3": VAULT + "\t\tljj\r", "locked-value-4": VAULT + "\t\tljjj\r",
    "actions": VAULT + "\t\tm", "actions-2": VAULT + "\t\tmj", "actions-3": VAULT + "\t\tmjj", "actions-4": VAULT + "\t\tmjjj",
    "actions-5": VAULT + "\t\tmjjjj",
    "profiles": "2", "profiles-menu": "2m",
    "environments": "3", "environments-2": "3j", "environments-3": "3jj", "environments-menu": "3m",
    "environment": "3\r", "environment-2": "3j\r", "environment-3": "3jj\r",
    "system": "4", "system-2": "4j", "system-3": "4jj", "system-4": "4jjj", "help": "5",
}
ITEMS, PLAIN = ["API_KEY", "DATABASE_URL", "LOG_LEVEL", "SESSION_KEY"], "LOG_LEVEL"
# The rows on the page of each commit that `prepare` makes, with the newest first. Without a text, it isn't an item.
COMMITS = [["API_KEY"], ["", "LOG_LEVEL"], ["SESSION_KEY"], ["", "", "", "", "API_KEY", "DATABASE_URL", "LOG_LEVEL"]]


def add_history(prefix, path, item=None):
    """The pages of the history of the vault, or of one item. With an item, a commit opens in its row."""
    commits = [rows for rows in COMMITS if item in [None, *rows]]
    for number, rows in enumerate(commits, 1):
        STATES[f"{prefix}history-{number}"] = commit = path + "h" + "j" * (number - 1)
        for row, changed in enumerate([item] if item else rows):
            name, keys = f"{prefix}commit-{number}-{row + 1}", commit + ENTER + "j" * row
            pages = {name: keys, f"{name}-value": keys + ENTER}
            if changed in ITEMS and changed != PLAIN:
                pages.update({f"{page}-shown": keys + "x" for page, keys in pages.items()})
            STATES.update(pages)


add_history("", VAULT)
for number, item in enumerate(ITEMS):
    add_history(f"item-{number + 1}-", VAULT + "\t\t" + "j" * number, item)


class GitServer(BaseHTTPRequestHandler):
    """Profiles need a repository that they can push to."""

    protocol_version = "HTTP/1.1"

    def read_body(self):
        if self.headers.get("transfer-encoding", "").lower() != "chunked":
            return self.rfile.read(int(self.headers.get("content-length", 0)))
        body = b""
        while size := int(self.rfile.readline(), 16):
            body += self.rfile.read(size)
            self.rfile.readline()
        self.rfile.readline()
        return body

    def do_GET(self):
        path, _, query = self.path.partition("?")
        body = self.read_body()
        env = {
            "PATH": os.environ["PATH"], "GIT_PROJECT_ROOT": "/srv/git", "GIT_HTTP_EXPORT_ALL": "1",
            "REQUEST_METHOD": self.command, "PATH_INFO": path, "QUERY_STRING": query,
            "CONTENT_TYPE": self.headers.get("content-type", ""), "CONTENT_LENGTH": str(len(body)),
            "HTTP_CONTENT_ENCODING": self.headers.get("content-encoding", ""),
        }
        answer = subprocess.run(["git", "http-backend"], input=body, env=env, capture_output=True).stdout
        head, _, content = answer.partition(b"\r\n\r\n")
        headers = dict(line.split(": ", 1) for line in head.decode().splitlines())
        self.send_response(int(headers.pop("Status", "200").split()[0]))
        for name, value in {**headers, "Content-Length": str(len(content))}.items():
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(content)

    do_POST = do_GET

    def log_message(self, *_):
        pass


def terminal(args, keys, env):
    """Types into a program and returns what is on its screen, or None if it has ended.

    Each key comes with the time that its effect takes, and maybe with a text to wait for."""
    screen = pyte.Screen(COLUMNS, ROWS)
    stream = pyte.ByteStream(screen)
    outside, inside = pty.openpty()
    fcntl.ioctl(inside, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLUMNS, 0, 0))

    def own_terminal():
        os.setsid()
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)

    program = subprocess.Popen(args, cwd=WORK, env=env, stdin=inside, stdout=inside, stderr=inside, preexec_fn=own_terminal)
    os.close(inside)
    ended = False

    def read(seconds, until=""):
        nonlocal ended
        end = time.time() + (20 if until else seconds)
        while time.time() < end:
            if until and any(until in line for line in screen.display):
                until, end = "", time.time() + seconds
            if not select.select([outside], [], [], 0.03)[0]:
                continue
            try:
                stream.feed(os.read(outside, 65536))
            except OSError:
                ended = True  # It has closed its side of the terminal.
                return

    for key, *time_and_text in keys:
        os.write(outside, key.encode())
        read(*time_and_text)
    cells = [
        [(cell.data, cell.fg, cell.bg, cell.bold, cell.reverse) for cell in (screen.buffer[row][column] for column in range(COLUMNS))]
        for row in range(ROWS)
    ]
    ended = ended or program.poll() is not None
    program.kill()
    program.wait()
    os.close(outside)
    return None if ended else cells


def take_copy(numbers):
    """Every worker has its own copy of the data, in a folder whose name is as long as the real one."""
    global copy
    copy = APP.with_name(f"s{numbers.get()}")


def with_real_name(row):
    """Puts the real folder back into a row of the screen. Nothing moves, because both are equally long."""
    at = "".join(cell[0][:1] or " " for cell in row).find(f"{copy.parent.name}/{copy.name}")
    if at < 0:
        return row
    at += len(copy.parent.name) + 1
    return row[:at] + [(letter, *cell[1:]) for letter, cell in zip(APP.name, row[at:])] + row[at + len(APP.name):]


def play(path, wait=0, pause=PAUSE):
    """Starts the program with the same data as before and types a path."""
    shutil.rmtree(copy, ignore_errors=True)
    shutil.copytree(SAVED, copy)
    keys, opened, locked = [("", pause, "Main Menu")], False, False
    for index, key in enumerate(path):
        # This takes a while, because the password has to be turned into a key. The history comes after that.
        opens = (key == ENTER and not opened and TAB in path[:index]) or (key == "l" and locked)
        keys.append((key, pause, "[UNLOCKED]" if locked else "Changed By") if opens else (key, pause))
        opened, locked = opened or opens, (key == "l" and opened) != locked
    if wait:
        keys.append(("", wait))
    cells = terminal(["slv", "tui"], keys, {**ENV, "SLV_APP_DATA_DIR": str(copy), "SLV_ENV_SECRET_PASSWORD": PASSWORD})
    return cells and [with_real_name(row) for row in cells]


def attempt(name_and_key):
    """What a key does on a page."""
    name, key = name_and_key
    return play(STATES[name], HIDES_AFTER) if key == WAIT else play(STATES[name] + key)


def slv(*args, field=None):
    env = {**ENV, "SLV_ENV_SECRET_PASSWORD": PASSWORD}
    output = subprocess.run(["slv", *args], env=env, cwd=WORK, check=True, capture_output=True, text=True).stdout
    return next((line.split(":", 1)[1].strip() for line in output.splitlines() if field and line.startswith(field)), "")


def commit(name, date, message):
    """Commits everything, at a time that is the same in every recording."""
    who = {"NAME": name, "EMAIL": f"{name.lower()}@example.com", "DATE": date}
    env = {**ENV, **{f"GIT_{role}_{field}": value for role in ("AUTHOR", "COMMITTER") for field, value in who.items()}}
    for args in (["add", "-A"], ["commit", "-q", "-m", message]):
        subprocess.run(["git", *args], cwd=WORK, env=env, check=True)


def prepare():
    (WORK / "deploy").mkdir(parents=True)
    git = ["git", "-c", "user.name=Alice", "-c", "user.email=alice@example.com"]
    subprocess.run([*git, "init", "-q", "-b", "main", "/tmp/seed"], check=True)
    subprocess.run([*git, "-C", "/tmp/seed", "commit", "-q", "--allow-empty", "-m", "Start"], check=True)
    subprocess.run([*git, "clone", "-q", "--bare", "/tmp/seed", "/srv/git/team.git"], check=True)
    subprocess.run([*git, "-C", "/srv/git/team.git", "config", "http.receivepack", "true"], check=True)
    threading.Thread(target=ThreadingHTTPServer(("127.0.0.1", 8000), GitServer).serve_forever, daemon=True).start()

    alice = ["--name", "alice", "--email", "alice@example.com", "--tags", "backend"]
    slv("profile", "new", "git", "--name", "shop-team", "--repo", "http://127.0.0.1:8000/team.git", "--branch", "main",
        "--committer-name", "Alice", "--committer-email", "alice@example.com")
    slv("env", "add", "--root", "--env-def", slv("env", "new", "service", "direct", "--name", "recovery", field="Env Definition"))
    for name, tag in (("ci", "build"), ("prod", "cluster")):
        slv("env", "new", "service", "direct", "--name", name, "--tags", tag, "--email", "platform@example.com", "--add")
    terminal(["slv", "env", "new", "self", *alice, "--add"], [("", 1), (PASSWORD + ENTER, 1), (PASSWORD + ENTER, 5)], ENV)

    shop, staging = ("-v", "shop.slv.yaml"), ("-v", "deploy/staging.slv.yaml")
    subprocess.run([*git, "init", "-q", "-b", "main", WORK], check=True)
    slv("vault", "new", *staging, "--env-self", "-s", "prod", "-s", "ci")
    slv("vault", "put", *staging, "-n", "DATABASE_URL", "--value", "postgres://staging@db/shop")
    slv("vault", "put", *staging, "-n", "LOG_LEVEL", "--value", "info", "--plaintext")
    slv("vault", "new", *shop, "--env-self", "-s", "ci")
    slv("vault", "put", *shop, "-n", "API_KEY", "--value", "pay-8hT6w1RnYc3B")
    slv("vault", "put", *shop, "-n", "DATABASE_URL", "--value", "postgres://shop:hunter2@db/shop")
    slv("vault", "put", *shop, "-n", "LOG_LEVEL", "--value", "debug", "--plaintext")
    commit("Alice", "2026-11-02T09:41:12Z", "Add a vault for the shop")
    slv("vault", "put", *shop, "-n", "SESSION_KEY", "--value", "b7e1f0c49ad25c3e")
    commit("Bob", "2026-11-19T16:20:45Z", "Sign the sessions")
    slv("vault", "access", "add", *shop, "-s", "prod")
    slv("vault", "put", *shop, "-n", "LOG_LEVEL", "--value", "info", "--plaintext", "--force")
    commit("Alice", "2026-11-24T08:12:33Z", "Deploy to production")
    slv("vault", "put", *shop, "-n", "API_KEY", "--value", "pay-4fQ2m9LkVx7T", "--force")
    commit("Bob", "2026-12-01T10:03:27Z", "Rotate the API key")
    shutil.copytree(APP, SAVED)


def compact(cells, styles):
    """Neighbors with the same look become one piece of text: [[style, text], ...]."""
    runs = []
    for letter, color, background, bold, reverse in cells:
        if not letter:
            continue  # the second half of a wide letter
        color = "cccccc" if color == "default" else color
        background = None if background in ("000000", "default") else background
        if reverse:
            color, background = background or "000000", color
        style = (color, background, bold)
        if letter == " " and runs and runs[-1][0][1] == background:
            style = runs[-1][0]
        if runs and runs[-1][0] == style:
            runs[-1][1] += letter
        else:
            runs.append([style, letter])
    return tuple((styles.setdefault(style, len(styles)), text) for style, text in runs)


def as_json(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


def find(screens, result, name, key):
    """The page that a key leads to. None: the program has ended, or shows a page that the demo doesn't know.

    Some pages look the same, for example a commit in the history of the vault and in that of an item. Then it is
    the one with the most similar path, so that the way back is the right one as well."""
    alike = [other for other, cells in screens.items() if cells == result]
    if name in alike:
        return name
    if name.startswith("locked") and key == "h":
        return None  # It looks like the history of an open vault, but the way back would lead into that one.
    return max(alike, key=lambda other: len(os.path.commonprefix([STATES[other], STATES[name] + key])), default=None)


def workers():
    numbers = Queue()
    for number in range(WORKERS):
        numbers.put(10 + number)
    return Pool(WORKERS, take_copy, [numbers])


# The top of every page. How wide its columns are depends on the version.
TOP = 8
ABOUT = re.compile(r"((SLV |Rust )?Version|Built At|Release|Git Commit|Platform)\s*")
# Keys, the ends of keys that are cut off, times, and the IDs of commits
RANDOM = re.compile(r"SLV_[A-Z]{3}_[A-Z2-7]*…?|[A-Z2-7]{12,}…?|[A-Z2-7]+…|\d{4}-\d\d-\d\dT[\d:]{8}\+\d\d:\d\d|\b[\da-f]{7,40}\b")


def steady(rows, looks):
    """What a page always looks like: every row as [(look, text), ...], without what is new each time."""
    page = []
    for number, row in enumerate(rows):
        runs, label = [], ""
        for look, text in row:
            text, label = "" if ABOUT.fullmatch(label) else text, text
            # Further down, a text that moves is a change as well.
            text = RANDOM.sub("*", text) if number < TOP else RANDOM.sub(lambda found: "*" * len(found.group()), text)
            runs.append((looks[look], " ".join(text.split()) if number < TOP else text))
        page.append(runs)
    return page


def check(target):
    """Compares the pages of the program with those of a recording."""
    recording = json.loads(Path(target).read_text())
    looks = [tuple(look) for look in recording["styles"]]
    recorded = {name: steady([recording["rows"][row] for row in rows], looks) for name, rows in recording["screens"].items()}
    prepare()
    pages, different = {}, list(STATES)
    with workers() as pool:
        for pause in [PAUSE, *LONGER]:
            for name, cells in zip(different, pool.starmap(play, [(STATES[name], 0, pause) for name in different])):
                styles = {}
                rows = [compact(row, styles) for row in cells or []]
                pages[name] = steady(rows, list(styles))
            different = [name for name in different if pages[name] != recorded.get(name)]
    different += [name for name in recorded if name not in STATES]
    if not different:
        print(f"All {len(STATES)} pages look as they were recorded.")
        return 0
    print(f"{len(different)} of {len(STATES)} pages look different now: {', '.join(different)}")
    for name in different[:3]:
        print(f"\n{name}")
        lines = [["".join(text for _, text in row) for row in rows] for rows in (recorded.get(name, []), pages.get(name, []))]
        for number, (before, now) in enumerate(zip_longest(*lines, fillvalue="(nothing)")):
            if before != now:
                print(f"  recorded: {before}\n  now:      {now}")
            elif recorded[name][number] != pages[name][number]:
                print(f"  other colors: {now}")
    print("\nRecord the demo again. The start of website/data/record.py says how.")
    return 1


def record(target):
    """Records every page, and where each key leads from there."""
    prepare()
    attempts = [(name, key) for name in STATES for key in KEYS] + [(name, WAIT) for name in STATES if name.endswith("-shown")]
    moves = {name: {} for name in STATES}
    with workers() as pool:
        screens = dict(zip(STATES, pool.imap(play, STATES.values())))
        for done, ((name, key), cells) in enumerate(zip(attempts, pool.imap(attempt, attempts)), 1):
            if (to := find(screens, cells, name, key)) != name:
                moves[name][key] = to
            if key == KEYS[-1]:
                print(f"{done} of {len(attempts)}", name, moves[name], file=sys.stderr, flush=True)

    styles, rows = {}, {}
    pages = {name: [rows.setdefault(compact(row, styles), len(rows)) for row in cells] for name, cells in screens.items()}
    parts = {
        "first": '"menu"',
        "styles": as_json(list(styles)),
        "rows": "[\n" + ",\n".join(map(as_json, rows)) + "\n]",
        "screens": "{\n" + ",\n".join(f"{as_json(name)}:{as_json(page)}" for name, page in pages.items()) + "\n}",
        "moves": "{\n" + ",\n".join(f"{as_json(name)}:{as_json(keys)}" for name, keys in moves.items()) + "\n}",
    }
    # One row or page for each line, so that changes stay readable in Git.
    Path(target).write_text("{\n" + ",\n".join(f'"{name}":{part}' for name, part in parts.items()) + "\n}\n")


if __name__ == "__main__":
    if sys.argv[1] == "--check":
        raise SystemExit(check(sys.argv[2]))
    record(sys.argv[1])
