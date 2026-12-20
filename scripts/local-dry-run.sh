#!/usr/bin/env bash
# Local, non-publishing dry-run validation of release artifacts, packages,
# container image, install script and action-equivalent CLI flow.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REPO="$ROOT"
VERSION="${SLV_VERSION:-777.77.77}"
VERSION="${VERSION#v}"
DIST="$ROOT/target/dry-run-dist"
NOTES="$ROOT/target/dry-run-notes"
. "$ROOT/scripts/repo.sh"
REPOSITORY="$(slv_resolve_repository "$REPO")"
export GITHUB_REPOSITORY="${GITHUB_REPOSITORY:-$REPOSITORY}"
rm -rf "$DIST" "$NOTES" && mkdir -p "$DIST" "$NOTES"

zip_from() {
  local out="$1"; shift
  python3 - "$out" "$@" <<'PY'
import sys, zipfile
out = sys.argv[1]
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
    for spec in sys.argv[2:]:
        src, name = spec.split("::", 1)
        info = zipfile.ZipInfo.from_file(src, name)
        with open(src, "rb") as fh:
            zf.writestr(info, fh.read(), compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)
PY
}

# Package the host release binaries with the compatibility layout. Do not
# reuse stale target/dry-run-host archives from earlier builds.
T="$ROOT/target/aarch64-apple-darwin/release"
zip_from "$DIST/slv_darwin_arm64.zip" "$T/slv::slv" "$REPO/LICENSE::LICENSE" "$REPO/README.md::README.md"
stage="$ROOT/target/dry-run-stage-darwin-arm64"
rm -rf "$stage" && mkdir -p "$stage"
cp "$T/libslv_sharedlib.dylib" "$stage/slv.dylib"
cp "$ROOT/crates/slv-sharedlib/include/slv.h" "$stage/slv.h"
cp "$REPO/LICENSE" "$stage/LICENSE"
cp "$REPO/README.md" "$stage/README.md"
zip_from "$DIST/slv-shared-lib_darwin_arm64.zip" "$stage/slv.dylib::slv.dylib" "$stage/slv.h::slv.h" "$stage/LICENSE::LICENSE" "$stage/README.md::README.md"
rm -rf "$stage"

# Cross-built macOS amd64 binaries (when present).
if [ -f "$ROOT/target/x86_64-apple-darwin/release/slv" ]; then
  T="$ROOT/target/x86_64-apple-darwin/release"
  zip_from "$DIST/slv_darwin_amd64.zip" "$T/slv::slv" "$REPO/LICENSE::LICENSE" "$REPO/README.md::README.md"
  stage="$ROOT/target/dry-run-stage-darwin-amd64"
  rm -rf "$stage" && mkdir -p "$stage"
  cp "$T/libslv_sharedlib.dylib" "$stage/slv.dylib"
  cp "$ROOT/crates/slv-sharedlib/include/slv.h" "$stage/slv.h"
  cp "$REPO/LICENSE" "$stage/LICENSE"
  cp "$REPO/README.md" "$stage/README.md"
  zip_from "$DIST/slv-shared-lib_darwin_amd64.zip" "$stage/slv.dylib::slv.dylib" "$stage/slv.h::slv.h" "$stage/LICENSE::LICENSE" "$stage/README.md::README.md"
  rm -rf "$stage"
fi

# Cross-built app binaries.
for spec in \
  "linux amd64 x86_64-unknown-linux-musl slv slv" \
  "linux arm64 aarch64-unknown-linux-musl slv slv" \
  "linux arm armv7-unknown-linux-musleabihf slv slv" \
  "windows amd64 x86_64-pc-windows-gnullvm slv.exe slv.exe" \
  "windows arm64 aarch64-pc-windows-gnullvm slv.exe slv.exe"
do
  set -- $spec
  os=$1; arch=$2; triple=$3; src=$4; name=$5
  bin="$ROOT/target/$triple/release/$src"
  [ -f "$bin" ] || { echo "missing app binary: $bin" >&2; exit 1; }
  zip_from "$DIST/slv_${os}_${arch}.zip" "$bin::$name" "$REPO/LICENSE::LICENSE" "$REPO/README.md::README.md"
done

# Cross-built shared libraries.
for spec in \
  "linux amd64 x86_64-unknown-linux-gnu libslv_sharedlib.so slv.so" \
  "linux arm64 aarch64-unknown-linux-gnu libslv_sharedlib.so slv.so" \
  "linux arm armv7-unknown-linux-gnueabihf libslv_sharedlib.so slv.so" \
  "windows amd64 x86_64-pc-windows-gnullvm slv_sharedlib.dll slv.dll" \
  "windows arm64 aarch64-pc-windows-gnullvm slv_sharedlib.dll slv.dll"
do
  set -- $spec
  os=$1; arch=$2; triple=$3; src=$4; name=$5
  lib="$ROOT/target/$triple/release/$src"
  [ -f "$lib" ] || { echo "missing shared library: $lib" >&2; exit 1; }
  stage="$ROOT/target/dry-run-stage-${os}-${arch}"
  rm -rf "$stage" && mkdir -p "$stage"
  cp "$lib" "$stage/$name"
  cp "$ROOT/crates/slv-sharedlib/include/slv.h" "$stage/slv.h"
  cp "$REPO/LICENSE" "$stage/LICENSE"
  cp "$REPO/README.md" "$stage/README.md"
  zip_from "$DIST/slv-shared-lib_${os}_${arch}.zip" "$stage/$name::$name" "$stage/slv.h::slv.h" "$stage/LICENSE::LICENSE" "$stage/README.md::README.md"
  rm -rf "$stage"
done

# Bundle shell completions in CLI archives for the Homebrew cask.
python3 "$ROOT/scripts/add-completions.py" "$DIST" "$ROOT/target/aarch64-apple-darwin/release/slv"

# nfpm packages from Linux binaries.
if command -v nfpm >/dev/null 2>&1; then
  NF="$ROOT/target/dry-run-nfpm-config"
  rm -rf "$NF" && mkdir -p "$NF"
  for spec in \
    "amd64 x86_64-unknown-linux-musl amd64 slv_linux_amd64" \
    "arm64 aarch64-unknown-linux-musl arm64 slv_linux_arm64" \
    "arm armv7-unknown-linux-musleabihf arm6 slv_linux_armv6"
  do
    set -- $spec
    arch=$1; triple=$2; nfpm_arch=$3; target_base=$4
    cfg="$NF/nfpm-$arch.yaml"
    cat > "$cfg" <<YAML
name: slv
arch: ${nfpm_arch}
platform: linux
version: ${VERSION}
version_schema: semver
release: "1"
section: utils
priority: optional
maintainer: Shibly Meeran <shibme@shib.me>
description: SLV (Secure Local Vault) - Securely store, share, and access secrets alongside your codebase with modern encryption techniques.
vendor: SLV
homepage: https://slv.sh
license: MIT
contents:
  - src: ${ROOT}/target/${triple}/release/slv
    dst: /usr/bin/slv
    file_info:
      mode: 0755
YAML
    for packager in apk deb rpm; do
      nfpm package --config "$cfg" --packager "$packager" --target "$DIST/${target_base}.${packager}" >/dev/null
    done
  done
  python3 "$ROOT/scripts/verify-nfpm.py" "$DIST" "$VERSION"
else
  echo "nfpm not installed; skipping Linux package generation" >&2
fi

# Changelog.
python3 "$ROOT/scripts/generate-changelog.py" --repo "$REPO" --to-ref HEAD --output "$NOTES/CHANGELOG.md"

# Cask generation/syntax check.
if [ -f "$DIST/slv_darwin_amd64.zip" ] && [ -f "$DIST/slv_darwin_arm64.zip" ]; then
  CASK_SRC="$DIST"
else
  CASK_FIXTURE="$ROOT/target/dry-run-cask-fixture"
  rm -rf "$CASK_FIXTURE" && mkdir -p "$CASK_FIXTURE"
  cp "$DIST/slv_darwin_arm64.zip" "$CASK_FIXTURE/"
  cp "$DIST/slv_darwin_arm64.zip" "$CASK_FIXTURE/slv_darwin_amd64.zip"
  CASK_SRC="$CASK_FIXTURE"
fi
python3 "$ROOT/scripts/generate-cask.py" "$CASK_SRC" "$VERSION" "$NOTES/homebrew/Casks/slv.rb" >/dev/null
ruby -c "$NOTES/homebrew/Casks/slv.rb" >/dev/null
if command -v brew >/dev/null 2>&1; then
  HOMEBREW_NO_AUTO_UPDATE=1 brew style "$NOTES/homebrew/Casks/slv.rb" >/dev/null
fi
grep -q 'bash_completion "completions/slv.bash"' "$NOTES/homebrew/Casks/slv.rb"
grep -q 'zsh_completion "completions/_slv"' "$NOTES/homebrew/Casks/slv.rb"
grep -q 'fish_completion "completions/slv.fish"' "$NOTES/homebrew/Casks/slv.rb"
python3 - "$CASK_SRC" "$NOTES/homebrew/Casks/slv.rb" <<'PYCASKSHA'
import hashlib, sys
from pathlib import Path
src, cask = Path(sys.argv[1]), Path(sys.argv[2]).read_text()
for arch in ("arm64", "amd64"):
    digest = hashlib.sha256((src / f"slv_darwin_{arch}.zip").read_bytes()).hexdigest()
    assert digest in cask, f"cask missing sha256 for {arch}"
assert 'version "' in cask
assert 'bash_completion "completions/slv.bash"' in cask
assert 'zsh_completion "completions/_slv"' in cask
assert 'fish_completion "completions/slv.fish"' in cask
assert "generate_completions_from_executable" not in cask
PYCASKSHA

# Checksums for all staged artifacts.
python3 - "$DIST" <<'PY'
import hashlib, os, sys
dist = sys.argv[1]
lines = []
for name in sorted(os.listdir(dist)):
    path = os.path.join(dist, name)
    if not os.path.isfile(path) or name == "slv_checksums.txt":
        continue
    digest = hashlib.sha256(open(path, "rb").read()).hexdigest()
    lines.append(f"{digest}  {name}\n")
with open(os.path.join(dist, "slv_checksums.txt"), "w") as fh:
    fh.writelines(lines)
PY

SLV_EXPECT_COMPLETIONS=1 SLV_DIST_DIR="$DIST" "$ROOT/scripts/test-artifacts.sh"

# Staged install.sh check using a local file:// URL replacement in a temp copy.
if [ "$(uname -s)" = "Darwin" ]; then
  INSTALL_TMP="$(mktemp -d)"
  trap 'rm -rf "$INSTALL_TMP"' EXIT
  python3 - "$REPO/pages/scripts/install.sh" "$INSTALL_TMP/install.sh" "$REPOSITORY" "$DIST" <<'PYINSTALL'
import sys
from pathlib import Path
source, dest, repository, dist = sys.argv[1:]
text = Path(source).read_text().replace("__SLV_REPOSITORY__", repository)
text = text.replace("https://github.com/${slv_repo}/releases/latest/download", f"file://{dist}")
Path(dest).write_text(text)
PYINSTALL
  mkdir -p "$INSTALL_TMP/home" "$INSTALL_TMP/install"
  HOME="$INSTALL_TMP/home" SLV_INSTALL="$INSTALL_TMP/install" sh "$INSTALL_TMP/install.sh" >/dev/null
  "$INSTALL_TMP/install/bin/slv" version | grep -q "SLV Version"
  echo "install.sh staged smoke ok"
fi

# Action-equivalent CLI flow on host-compatible darwin artifacts.
for darwin_arch in arm64 amd64; do
  [ -f "$DIST/slv_darwin_${darwin_arch}.zip" ] || continue
  SMOKE="$ROOT/target/dry-run-smoke-${darwin_arch}"
  rm -rf "$SMOKE" && mkdir -p "$SMOKE/home" "$SMOKE/app" "$SMOKE/work"
  python3 - "$DIST/slv_darwin_${darwin_arch}.zip" "$SMOKE/work" <<'PYSMOKE'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as zf:
    zf.extractall(sys.argv[2])
PYSMOKE
  chmod +x "$SMOKE/work/slv"
  (
    cd "$SMOKE/work"
    export HOME="$SMOKE/home" SLV_APP_DATA_DIR="$SMOKE/app" NO_COLOR=1 TERM=dumb
    ./slv version | grep -q "SLV Version"
    out=$(./slv env new service direct --name shadow)
    pk=$(printf '%s\n' "$out" | sed -n 's/^Public Key:[[:space:]]*//p')
    sk=$(printf '%s\n' "$out" | sed -n 's/^Secret Key:[[:space:]]*//p')
    ./slv vault new -v shadow.slv.yaml --env-pubkey "$pk" >/dev/null
    SLV_ENV_SECRET_KEY="$sk" ./slv vault put -v shadow.slv.yaml --name db_pass --value supersecret >/dev/null
    SLV_ENV_SECRET_KEY="$sk" ./slv vault get -v shadow.slv.yaml -n db_pass | grep -q supersecret
    rm -f ./slv
  )
  echo "host action-shadow smoke ok: darwin ${darwin_arch}"
done

# Container smoke using the repository Dockerfile and staged Linux binaries.
if command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; then
  CTX="$ROOT/target/dry-run-docker"
  rm -rf "$CTX" && mkdir -p "$CTX/dist/slv_linux_amd64" "$CTX/dist/slv_linux_arm64"
  cp "$REPO/Dockerfile" "$CTX/Dockerfile"
  python3 - "$DIST" "$CTX" <<'PY'
import sys, zipfile
from pathlib import Path
dist = Path(sys.argv[1]); ctx = Path(sys.argv[2])
for arch in ("amd64", "arm64"):
    with zipfile.ZipFile(dist / f"slv_linux_{arch}.zip") as zf:
        zf.extract("slv", ctx / f"dist/slv_linux_{arch}")
PY
  chmod +x "$CTX/dist/slv_linux_amd64/slv" "$CTX/dist/slv_linux_arm64/slv"
  docker build --platform linux/amd64 -t slv-local-dryrun:amd64 "$CTX" >/dev/null
  docker build --platform linux/arm64 -t slv-local-dryrun:arm64 "$CTX" >/dev/null
  docker run --rm --platform linux/amd64 slv-local-dryrun:amd64 version | grep -q "SLV Version"
  docker run --rm --platform linux/arm64 slv-local-dryrun:arm64 version | grep -q "SLV Version"
  echo "container image smoke ok (linux/amd64, linux/arm64)"
else
  echo "docker unavailable; skipping container smoke" >&2
fi

# Basic performance baseline (binary size + startup time) for host artifacts.
if [ -f "$ROOT/scripts/benchmark.py" ]; then
  BENCH_ARGS=()
  [ -f "$ROOT/target/aarch64-apple-darwin/release/slv" ] && BENCH_ARGS+=("darwin_arm64=$ROOT/target/aarch64-apple-darwin/release/slv")
  [ -f "$ROOT/target/x86_64-apple-darwin/release/slv" ] && BENCH_ARGS+=("darwin_amd64=$ROOT/target/x86_64-apple-darwin/release/slv")
  if [ "${#BENCH_ARGS[@]}" -gt 0 ]; then
    python3 "$ROOT/scripts/benchmark.py" --output "$NOTES/benchmark.txt" "${BENCH_ARGS[@]}" >/dev/null
  fi
fi

echo "local dry-run validation ok: $(ls "$DIST"/*.zip "$DIST"/*.apk "$DIST"/*.deb "$DIST"/*.rpm | wc -l | tr -d ' ') artifacts"
