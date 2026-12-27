#!/usr/bin/env python3
"""Adds the completion scripts to the zip files of a release. The Homebrew cask installs them."""
import os
import re
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

COMPLETIONS = {
    "completions/slv.bash": ("bash",),
    "completions/_slv": ("zsh",),
    "completions/slv.fish": ("fish",),
}
APP_ZIP_RE = re.compile(r"^slv_(?:linux|darwin|windows)_(?:amd64|arm64|arm)\.zip$")


def resolve_binary(dist: Path, explicit: str | None) -> Path:
    if explicit:
        binary = Path(explicit)
        if not binary.is_file():
            raise SystemExit(f"missing SLV binary: {binary}")
        return binary
    linux_zip = dist / "slv_linux_amd64.zip"
    if not linux_zip.is_file():
        raise SystemExit(f"missing Linux amd64 archive: {linux_zip}")
    tmp = Path(tempfile.mkdtemp(prefix="slv-completions-"))
    with zipfile.ZipFile(linux_zip) as zf:
        zf.extract("slv", tmp)
    binary = tmp / "slv"
    binary.chmod(0o755)
    return binary


def generate_completions(binary: Path) -> dict[str, bytes]:
    generated = {}
    for name, args in COMPLETIONS.items():
        result = subprocess.run(
            [str(binary), "completion", *args],
            check=False,
            capture_output=True,
        )
        if result.returncode != 0:
            stderr = result.stderr.decode("utf-8", "replace").strip()
            raise SystemExit(f"failed to generate {name}: {stderr or 'exit code ' + str(result.returncode)}")
        if not result.stdout.strip():
            raise SystemExit(f"generated empty completion output for {name}")
        generated[name] = result.stdout
    return generated


def inject(archive: Path, completions: dict[str, bytes]) -> None:
    tmp = archive.with_suffix(archive.suffix + ".new")
    with zipfile.ZipFile(archive, "r") as zin, zipfile.ZipFile(tmp, "w", zipfile.ZIP_DEFLATED) as zout:
        for item in zin.infolist():
            if item.filename in completions:
                continue
            zout.writestr(item, zin.read(item.filename))
        for name, data in sorted(completions.items()):
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            zout.writestr(info, data)
    os.replace(tmp, archive)


def main() -> None:
    if len(sys.argv) not in (2, 3):
        raise SystemExit("usage: add-completions.py <dist-dir> [slv-binary]")
    dist = Path(sys.argv[1])
    if not dist.is_dir():
        raise SystemExit(f"missing dist directory: {dist}")
    binary = resolve_binary(dist, sys.argv[2] if len(sys.argv) == 3 else None)
    completions = generate_completions(binary)
    archives = sorted(path for path in dist.iterdir() if path.is_file() and APP_ZIP_RE.match(path.name))
    if not archives:
        raise SystemExit(f"no app archives found in {dist}")
    for archive in archives:
        inject(archive, completions)
    print(f"added shell completions to {len(archives)} app archives")


if __name__ == "__main__":
    main()
