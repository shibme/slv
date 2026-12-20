#!/usr/bin/env python3
"""Generates the Homebrew cask from staged macOS zips and checksums."""
import hashlib
import os
import re
import subprocess
import sys
from pathlib import Path

def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()

def resolve_repository():
    repository = os.environ.get("SLV_REPOSITORY") or os.environ.get("GITHUB_REPOSITORY")
    if repository:
        return repository.strip().removesuffix(".git")
    root = Path(__file__).resolve().parents[1]
    try:
        remote = subprocess.check_output(
            ["git", "-C", str(root), "config", "--get", "remote.origin.url"],
            text=True,
            stderr=subprocess.DEVNULL,
        ).strip()
    except Exception:
        remote = ""
    match = re.search(r"github\.com[:/]([^/]+/[^/]+?)(?:\.git)?$", remote)
    if match:
        return match.group(1)
    raise SystemExit("unable to determine GitHub repository; set SLV_REPOSITORY or GITHUB_REPOSITORY")

def main():
    if len(sys.argv) < 3:
        raise SystemExit("usage: generate-cask.py <dist-dir> <version> [output-path]")
    dist, version = sys.argv[1], sys.argv[2]
    if version.startswith("v"):
        version = version[1:]
    repository = resolve_repository()
    out = sys.argv[3] if len(sys.argv) > 3 else os.path.join(dist, "homebrew", "Casks", "slv.rb")
    arm = os.path.join(dist, "slv_darwin_arm64.zip")
    intel = os.path.join(dist, "slv_darwin_amd64.zip")
    if not (os.path.exists(arm) and os.path.exists(intel)):
        raise SystemExit("macOS zips missing; build darwin amd64 and arm64 first")
    os.makedirs(os.path.dirname(out), exist_ok=True)
    contents = f'''cask "slv" do
  arch arm: "arm64", intel: "amd64"

  version "{version}"
  sha256 arm:   "{sha256(arm)}",
         intel: "{sha256(intel)}"

  url "https://github.com/{repository}/releases/download/v#{{version}}/slv_darwin_#{{arch}}.zip"
  name "SLV"
  desc "Securely store, share, and access secrets alongside your codebase"
  homepage "https://slv.sh/"

  livecheck do
    url :url
    strategy :github_latest
  end

  binary "slv"
  bash_completion "completions/slv.bash"
  zsh_completion "completions/_slv"
  fish_completion "completions/slv.fish"

  preflight_steps do
    on_macos do
      run "/usr/bin/xattr", args: ["-dr", "com.apple.quarantine", "slv"], chdir: "."
    end
  end
end
'''
    with open(out, "w") as fh:
        fh.write(contents)
    print(f"wrote {out}")

if __name__ == "__main__":
    main()
