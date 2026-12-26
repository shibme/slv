#!/usr/bin/env bash
# Validates staged Rust release artifacts in SLV_DIST_DIR (default: target/release-dist).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST_DIR="${SLV_DIST_DIR:-$ROOT/target/release-dist}"
[ -d "$DIST_DIR" ] || { echo "Missing dist dir: $DIST_DIR" >&2; exit 1; }

python3 - "$DIST_DIR" <<'PY'
import os, sys, zipfile
dist = sys.argv[1]
zips = sorted(f for f in os.listdir(dist) if f.endswith(".zip"))
if not zips:
    raise SystemExit("no zip artifacts found")
app_zips = [z for z in zips if z.startswith("slv_") and not z.startswith("slv-shared-lib_")]
shared_zips = [z for z in zips if z.startswith("slv-shared-lib_")]
completion_entries = ["completions/_slv", "completions/slv.bash", "completions/slv.fish"]
expect_completions = os.environ.get("SLV_EXPECT_COMPLETIONS") == "1"
for name in app_zips:
    with zipfile.ZipFile(os.path.join(dist, name)) as zf:
        names = sorted(zf.namelist())
        expected = ["LICENSE", "README.md", "slv.exe"] if "windows" in name else ["LICENSE", "README.md", "slv"]
        if expect_completions:
            expected = sorted(expected + completion_entries)
        if names != expected:
            raise SystemExit(f"{name}: unexpected contents {names}")
        if expect_completions:
            for entry in completion_entries:
                if zf.getinfo(entry).file_size == 0:
                    raise SystemExit(f"{name}: empty completion file {entry}")
                if b"slv" not in zf.read(entry).lower():
                    raise SystemExit(f"{name}: completion file {entry} does not reference slv")
for name in shared_zips:
    with zipfile.ZipFile(os.path.join(dist, name)) as zf:
        names = sorted(zf.namelist())
        for required in ("LICENSE", "README.md", "slv.h"):
            if required not in names:
                raise SystemExit(f"{name}: missing {required}")
        libs = [n for n in names if n not in ("LICENSE", "README.md", "slv.h")]
        if len(libs) != 1:
            raise SystemExit(f"{name}: unexpected shared library files {libs}")
        expected_lib = "slv.so" if "linux" in name else "slv.dylib" if "darwin" in name else "slv.dll"
        if libs[0] != expected_lib:
            raise SystemExit(f"{name}: expected {expected_lib}, got {libs[0]}")
        data = zf.read("slv.h").decode("utf-8", "replace")
        for sym in ("SLVGetSecret", "SLVGetAllSecrets", "SLVPutSecret"):
            if sym not in data:
                raise SystemExit(f"{name}: slv.h missing declaration for {sym}")
checksum_file = os.path.join(dist, "slv_checksums.txt")
if os.path.exists(checksum_file):
    import hashlib
    listed = {}
    for line in open(checksum_file):
        digest, name = line.rstrip("\n").split("  ", 1)
        listed[name] = digest
    for name in zips:
        if name not in listed:
            raise SystemExit(f"checksum missing for {name}")
        digest = hashlib.sha256(open(os.path.join(dist, name), "rb").read()).hexdigest()
        if listed[name] != digest:
            raise SystemExit(f"checksum mismatch for {name}")
print(f"artifact layout ok: {len(app_zips)} app zips, {len(shared_zips)} shared-lib zips")
PY

if compgen -G "$DIST_DIR/slv*_darwin_*.zip" >/dev/null; then
  python3 "$ROOT/scripts/verify-macho.py" "$DIST_DIR"
fi

# Run the host platform binary from its staged zip, when present.
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) host=darwin_arm64; exe=slv ;;
  Darwin-x86_64) host=darwin_amd64; exe=slv ;;
  Linux-x86_64) host=linux_amd64; exe=slv ;;
  Linux-aarch64) host=linux_arm64; exe=slv ;;
  MINGW*|MSYS*|CYGWIN*) host=windows_amd64; exe=slv.exe ;;
  *) host=""; exe=slv ;;
esac
if [ -n "$host" ] && [ -f "$DIST_DIR/slv_${host}.zip" ]; then
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  python3 - "$DIST_DIR/slv_${host}.zip" "$tmp" <<'PY'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as zf:
    zf.extractall(sys.argv[2])
PY
  chmod +x "$tmp/$exe"
  version_out="$("$tmp/$exe" version)"
  printf '%s\n' "$version_out" | grep -q "SLV Version" || {
    echo "version output missing SLV Version" >&2
    exit 1
  }
  echo "host binary smoke ok: $host"
fi
