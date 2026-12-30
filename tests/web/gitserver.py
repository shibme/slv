"""A Git server on this computer, for a profile that SLV can write to."""
from __future__ import annotations

import http.server
import os
import pathlib
import subprocess
import threading


def git(*arguments: str, cwd: pathlib.Path, who: str = "Alice") -> str:
    email = f"{who.split()[0].lower()}@example.com"
    settings = ["-c", f"user.name={who}", "-c", f"user.email={email}", "-c", "commit.gpgsign=false"]
    return subprocess.run(["git", *settings, *arguments], cwd=cwd, check=True, capture_output=True, text=True).stdout.strip()


def make_repository(folder: pathlib.Path, name: str = "team.git") -> pathlib.Path:
    """An empty profile needs a repository with a first commit."""
    bare = folder / name
    git("init", "--quiet", "--bare", "--initial-branch=main", str(bare), cwd=folder)
    git("config", "http.receivepack", "true", cwd=bare)
    work = folder / f"{name}-start"
    git("init", "--quiet", "--initial-branch=main", str(work), cwd=folder)
    (work / "README.md").write_text("# The environments of our team\n")
    git("add", ".", cwd=work)
    git("commit", "--quiet", "-m", "Begin", cwd=work)
    git("push", "--quiet", str(bare), "main", cwd=work)
    return bare


def serve(folder: pathlib.Path) -> http.server.ThreadingHTTPServer:
    """Hands out all repositories in a folder, and takes changes to them."""

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def content(self) -> bytes:
            if self.headers.get("Transfer-Encoding") != "chunked":
                return self.rfile.read(int(self.headers.get("Content-Length") or 0))
            parts = []
            while size := int(self.rfile.readline().split(b";")[0], 16):
                parts.append(self.rfile.read(size))
                self.rfile.readline()
            self.rfile.readline()
            return b"".join(parts)

        def answer(self) -> None:
            path, _, query = self.path.partition("?")
            content = self.content()
            env = {
                **os.environ,
                "GIT_PROJECT_ROOT": str(folder),
                "GIT_HTTP_EXPORT_ALL": "1",
                "REQUEST_METHOD": self.command,
                "PATH_INFO": path,
                "QUERY_STRING": query,
                "CONTENT_TYPE": self.headers.get("Content-Type") or "",
                "CONTENT_LENGTH": str(len(content)),
                "HTTP_CONTENT_ENCODING": self.headers.get("Content-Encoding") or "",
                "REMOTE_ADDR": "127.0.0.1",
                "REMOTE_USER": "alice",
            }
            result = subprocess.run(["git", "http-backend"], env=env, input=content, capture_output=True)
            head, _, body = result.stdout.partition(b"\r\n\r\n")
            headers = [line.decode().split(": ", 1) for line in head.split(b"\r\n") if line]
            status = next((value for name, value in headers if name == "Status"), "200 OK")
            self.send_response(int(status.split()[0]))
            for name, value in headers:
                if name != "Status":
                    self.send_header(name, value)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        do_GET = do_POST = answer

        def log_message(self, *_: object) -> None:
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server
