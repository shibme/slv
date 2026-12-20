#!/usr/bin/env python3
"""Compute release or snapshot version strings."""
from __future__ import annotations
import argparse
import os
import re
import subprocess
from pathlib import Path

TAG_RE = re.compile(r"^v?(\d+)\.(\d+)\.(\d+)$")


def git_tags(repo: Path) -> list[str]:
    try:
        out = subprocess.check_output(
            ["git", "-C", str(repo), "tag", "--list"], text=True, stderr=subprocess.DEVNULL
        )
    except Exception:
        return []
    return [line.strip() for line in out.splitlines() if line.strip()]


def latest_version(repo: Path) -> tuple[int, int, int] | None:
    versions = []
    for tag in git_tags(repo):
        match = TAG_RE.match(tag)
        if match:
            versions.append(tuple(int(part) for part in match.groups()))
    return max(versions) if versions else None


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--snapshot", action="store_true", help="increment patch and append -dev")
    parser.add_argument("--repo", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    env_version = os.environ.get("SLV_VERSION", "").strip().removeprefix("v")
    version = latest_version(args.repo)
    if version is None:
        base = env_version or "777.77.77"
        if args.snapshot and env_version == "":
            print("777.77.78-dev")
        else:
            print(base)
        return 0
    if args.snapshot:
        major, minor, patch = version
        print(f"{major}.{minor}.{patch + 1}-dev")
    else:
        print(env_version or ".".join(str(v) for v in version))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
