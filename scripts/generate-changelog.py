#!/usr/bin/env python3
"""Write the text for the page of a release: what somebody has written about it, and all commits."""
from __future__ import annotations
import argparse
import pathlib
import re
import subprocess
import sys

EXCLUDE = [re.compile(r"^docs:"), re.compile(r"^test:")]


def git_output(repo: str, *args: str) -> str:
    return subprocess.check_output(["git", "-C", repo, *args], text=True).strip()


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo", default=".")
    parser.add_argument("--from-ref", default=None)
    parser.add_argument("--to-ref", default="HEAD")
    parser.add_argument("--notes", type=pathlib.Path, help="comes before the list of commits, if this file exists")
    parser.add_argument("--output", default="-")
    args = parser.parse_args()
    from_ref = args.from_ref
    if from_ref is None:
        try:
            tags = git_output(args.repo, "tag", "--sort=-v:refname").splitlines()
            from_ref = f"{tags[0]}.." if tags else ""
        except subprocess.CalledProcessError:
            from_ref = ""
    revspec = f"{from_ref}{args.to_ref}" if from_ref else args.to_ref
    log = git_output(args.repo, "log", "--pretty=format:%h%x09%s", revspec)
    lines = ["# Changelog", ""]
    if args.notes and args.notes.is_file():
        lines = [args.notes.read_text(encoding="utf-8").strip(), "", "## All changes", ""]
    for line in reversed(log.splitlines()):
        if "\t" not in line:
            continue
        sha, subject = line.split("\t", 1)
        if any(pattern.search(subject) for pattern in EXCLUDE):
            continue
        lines.append(f"* {sha} {subject}")
    lines.append("")
    text = "\n".join(lines)
    if args.output == "-":
        sys.stdout.write(text)
    else:
        with open(args.output, "w", encoding="utf-8") as fh:
            fh.write(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
