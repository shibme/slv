#!/usr/bin/env python3
"""Uses profiles on servers of its own: over SSH with every kind of key that people have, and over HTTP with a token.

    python3 tests/git/profile.py path/to/slv

Nobody else can connect to these servers. Needs Git, and OpenSSH with its server.
"""
from __future__ import annotations

import base64
import contextlib
import getpass
import http.server
import os
import pathlib
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
from collections.abc import Iterator

SLV = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/slv").resolve()
# Where the SSH server is, if that isn't a folder in which a shell looks for programs.
PROGRAMS = os.pathsep.join([os.environ["PATH"], "/usr/sbin", "/usr/local/sbin"])
KEYS = {
    "ed25519": ["-t", "ed25519"],
    "ecdsa": ["-t", "ecdsa"],
    "rsa": ["-t", "rsa", "-b", "3072"],
    "old-rsa": ["-t", "rsa", "-b", "3072", "-m", "PEM"],
}
GIT = """
import os, subprocess, sys
command, repository = os.environ["SSH_ORIGINAL_COMMAND"].split()
assert repository == "'/profile.git'", repository
sys.exit(subprocess.run(["git", command.removeprefix("git-"), sys.argv[1]]).returncode)
"""


def run(*args: object, **options: object) -> str:
    command = [str(arg) for arg in args]
    done = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True, timeout=60, **options)
    assert done.returncode == 0, f"{command}: {done.returncode}: {done.stdout!r} {done.stderr!r}"
    return done.stdout.decode()


def new_key(file: pathlib.Path, kind: list[str]) -> str:
    """Returns the public key."""
    run("ssh-keygen", "-q", *kind, "-N", "", "-C", file.name, "-f", file)
    return file.with_suffix(".pub").read_text()


class SshServer:
    """Lets in whoever has started it, and only for Git."""

    def __init__(self, base: pathlib.Path, bare: pathlib.Path, allowed: str) -> None:
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            self.port = probe.getsockname()[1]
        self.address = f"ssh://{getpass.getuser()}@127.0.0.1:{self.port}/{bare.name}"
        # This is what `ssh` remembers after the first connection.
        self.known = f"[127.0.0.1]:{self.port} {new_key(base / 'host', KEYS['ed25519'])}"
        (base / "allowed").write_text(allowed)
        # The shell of Windows doesn't understand what Git sends, so this does it instead.
        (base / "git.py").write_text(GIT)
        settings = {
            "ListenAddress": "127.0.0.1", "Port": self.port, "PidFile": "none", "LogLevel": "VERBOSE",
            "StrictModes": "no", "PasswordAuthentication": "no",
            "HostKey": f'"{(base / "host").as_posix()}"', "AuthorizedKeysFile": f'"{(base / "allowed").as_posix()}"',
            "ForceCommand": f'"{sys.executable}" "{base / "git.py"}" "{bare}"',
        }
        (base / "sshd_config").write_text("".join(f"{name} {value}\n" for name, value in settings.items()))
        command = [shutil.which("sshd", path=PROGRAMS) or "sshd", "-D", "-e", "-f", str(base / "sshd_config")]
        self.log = base / "sshd.log"
        with self.log.open("wb") as log:
            self.process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=log, stderr=log)

    def __enter__(self) -> SshServer:
        for _ in range(100):
            try:
                socket.create_connection(("127.0.0.1", self.port), 1).close()
                return self
            except OSError:
                time.sleep(0.1)
        self.process.kill()
        raise AssertionError(f"nobody can connect to the SSH server: {self.said()}")

    def __exit__(self, _: object, error: BaseException | None, __: object) -> None:
        self.process.kill()
        self.process.wait()
        if error:
            error.args = (f"{error}\nThe SSH server says:\n{self.said()}",)

    def said(self) -> str:
        return self.log.read_text(errors="replace")[-2000:]


@contextlib.contextmanager
def ssh_agent(base: pathlib.Path) -> Iterator[dict[str, str]]:
    """The agent keeps the keys of a person. Returns the variables with which other programs find it."""
    if os.name == "nt":
        # There, it is a service, and nobody can start it at first.
        run("sc.exe", "config", "ssh-agent", "start=", "demand")
        run("net", "start", "ssh-agent")
        yield {}
        run("net", "stop", "ssh-agent")
        return
    place = base / "agent"
    agent = subprocess.Popen(["ssh-agent", "-D", "-a", str(place)], stdout=subprocess.DEVNULL)
    try:
        while agent.poll() is None and not place.exists():
            time.sleep(0.05)
        yield {"SSH_AUTH_SOCK": str(place)}
    finally:
        agent.kill()
        agent.wait()


class WebServer(http.server.ThreadingHTTPServer):
    """Lets in alice with her token."""

    TOKEN = "a token"

    def __init__(self, bare: pathlib.Path) -> None:
        super().__init__(("127.0.0.1", 0), WebRequest)
        self.folder = bare.parent
        self.address = f"http://127.0.0.1:{self.server_port}/{bare.name}"
        self.refused: list[str] = []
        threading.Thread(target=self.serve_forever, daemon=True).start()


class WebRequest(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server: WebServer

    def do_GET(self) -> None:
        sent = self.headers.get("Authorization")
        content = self.content()
        if sent != "Basic " + base64.b64encode(f"alice:{WebServer.TOKEN}".encode()).decode():
            if sent:
                self.server.refused.append(sent)
            return self.reply(401, {"WWW-Authenticate": 'Basic realm="Git"'}, b"")
        path, _, query = self.path.partition("?")
        variables = {
            "GIT_PROJECT_ROOT": str(self.server.folder), "GIT_HTTP_EXPORT_ALL": "1", "REMOTE_USER": "alice",
            "REQUEST_METHOD": self.command, "PATH_INFO": path, "QUERY_STRING": query,
            "CONTENT_TYPE": self.headers.get("Content-Type", ""), "CONTENT_LENGTH": str(len(content)),
        }
        done = subprocess.run(["git", "http-backend"], input=content, env=os.environ | variables, capture_output=True)
        head, _, body = done.stdout.partition(b"\r\n\r\n")
        headers = dict(line.split(": ", 1) for line in head.decode().split("\r\n") if line)
        status = int(headers.pop("Status", "200").split()[0])
        self.reply(status, headers, body)

    do_POST = do_GET

    def content(self) -> bytes:
        if self.headers.get("Transfer-Encoding") != "chunked":
            return self.rfile.read(int(self.headers.get("Content-Length") or 0))
        parts = []
        while size := int(self.rfile.readline(), 16):
            parts.append(self.rfile.read(size))
            self.rfile.readline()
        self.rfile.readline()
        return b"".join(parts)

    def reply(self, status: int, headers: dict[str, str], body: bytes) -> None:
        self.send_response(status)
        for name, value in {**headers, "Content-Length": str(len(body))}.items():
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_: object) -> None:
        pass


def new_repository(base: pathlib.Path) -> pathlib.Path:
    """Returns one for a server. It already has a commit."""
    bare, files = base / "profile.git", base / "files"
    run("git", "init", "-q", "--bare", "-b", "main", bare)
    files.mkdir()
    (files / "environments.yaml").write_text("{}\n")
    person = ["-c", "user.name=alice", "-c", "user.email=alice@example.com", "-c", "commit.gpgsign=false"]
    git = ["git", "--git-dir", bare, "--work-tree", files, *person]
    run(*git, "add", "environments.yaml", cwd=files)
    run(*git, "commit", "-q", "-m", "First", cwd=files)
    return bare


class Computer:
    """Where somebody uses SLV"""

    def __init__(self, home: pathlib.Path) -> None:
        self.keys = home / ".ssh"
        self.keys.mkdir(parents=True)
        self.known_hosts = self.keys / "known_hosts"
        self.env = {name: value for name, value in os.environ.items() if not name.upper().startswith("SLV_")}
        self.env |= {"HOME": str(home), "USERPROFILE": str(home), "SLV_APP_DATA_DIR": str(home / "app")}

    def slv(self, *args: str) -> tuple[int, str]:
        command = [str(SLV), *args]
        done = subprocess.run(command, env=self.env, stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
        return done.returncode, (done.stdout + done.stderr).decode()

    def connect(self, name: str, address: str, *options: str) -> tuple[int, str]:
        person = ["--committer-name", "alice", "--committer-email", "alice@example.com"]
        return self.slv("profile", "new", "git", "--name", name, "--repo", address, *person, *options)

    def use(self, name: str, bare: pathlib.Path) -> None:
        """Gets the profile, and changes it."""
        for step in (
            ["profile", "activate", "--name", name],
            ["env", "new", "service", "direct", "-n", f"by-{name}", "--ecc", "--add"],
            ["profile", "sync"],
        ):
            code, shown = self.slv(*step)
            assert code == 0, f"{name}: {step}: {code}: {shown}"
        subjects = run("git", "--git-dir", bare, "log", "--format=%s", "main")
        assert f"Add the environment by-{name}" in subjects, f"{name}: {subjects}"
        print(f"{name}: ok", flush=True)


def over_ssh(computer: Computer, base: pathlib.Path, bare: pathlib.Path) -> None:
    allowed = "".join(new_key(computer.keys / name, kind) for name, kind in KEYS.items())
    with SshServer(base, bare, allowed) as server:
        def connect(name: str) -> tuple[int, str]:
            return computer.connect(name, server.address, "--ssh-key", str(computer.keys / name))

        computer.known_hosts.write_text("")
        code, shown = connect("ed25519")
        assert code == 1 and "SSH doesn't know this server" in shown, f"an unknown server: {code}: {shown}"
        computer.known_hosts.write_text(server.known)
        new_key(computer.keys / "stranger", KEYS["ed25519"])
        code, shown = connect("stranger")
        assert code == 1 and "the server has refused the SSH key" in shown, f"a wrong key: {code}: {shown}"
        # Many servers lock somebody out after a few wrong keys.
        assert server.said().count("Failed publickey") == 1, "the wrong key went there again"
        for name in KEYS:
            code, shown = connect(name)
            assert code == 0 and f"Added the profile {name}" in shown, f"{name}: {code}: {shown}"
            computer.use(name, bare)
        with ssh_agent(base) as variables:
            computer.env |= variables
            code, shown = computer.connect("agent", server.address)
            assert code == 1 and "the SSH agent has no key that the server accepts" in shown, f"{code}: {shown}"
            run("ssh-add", computer.keys / "ed25519", env=os.environ | variables)
            code, shown = computer.connect("agent", server.address)
            assert code == 0 and "Added the profile agent" in shown, f"{code}: {shown}"
            computer.use("agent", bare)
            run("ssh-add", "-D", env=os.environ | variables)
        # Git makes its files read-only, and Windows doesn't like to delete those.
        code, shown = computer.slv("profile", "rm", "--name", "ed25519")
        assert code == 0 and "Removed the profile ed25519" in shown, f"{code}: {shown}"


def over_http(computer: Computer, _: pathlib.Path, bare: pathlib.Path) -> None:
    server = WebServer(bare)
    options = ["--allow-http", "--username", "alice", "--token"]
    code, shown = computer.connect("token", server.address, *options, "a wrong one")
    assert code == 1 and "the server has refused the user name or the token" in shown, f"{code}: {shown}"
    assert len(server.refused) == 1, server.refused
    code, shown = computer.connect("token", server.address)
    assert code == 1 and "the server asks for a user name and a token" in shown, f"{code}: {shown}"
    code, shown = computer.connect("token", server.address, *options, WebServer.TOKEN)
    assert code == 0 and "Added the profile token" in shown, f"{code}: {shown}"
    computer.use("token", bare)
    assert len(server.refused) == 1, server.refused


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8")
    failed = 0
    for test in (over_ssh, over_http):
        with tempfile.TemporaryDirectory(prefix="slv-", ignore_cleanup_errors=True) as folder:
            base = pathlib.Path(folder).resolve()
            try:
                # Many people have a name that is more than English letters, and so has their folder.
                test(Computer(base / "J\u00f6rg M\u00fcller"), base, new_repository(base))
            except Exception as error:  # noqa: BLE001
                failed += 1
                text = f"{test.__name__}: {type(error).__name__}: {error}"
                print(text, flush=True)
                if os.environ.get("CI") == "true":
                    # Not everybody can read the log, so the end of it is also on the page.
                    text = text[-3000:].replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
                    print(f"::error::{text}", flush=True)
    print("profiles on servers: ok" if not failed else f"profiles on servers: {failed} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
