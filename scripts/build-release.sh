#!/usr/bin/env bash
# Builds Rust release artifacts matching the legacy release asset contract.
#
# Usage:
#   scripts/build-release.sh
#   SLV_TARGETS="linux:amd64:x86_64-unknown-linux-musl,linux:arm64:aarch64-unknown-linux-musl" \
#     scripts/build-release.sh
#
# Environment:
#   SLV_VERSION      Version injected into the binaries (default: 777.77.77)
#   SLV_COMMIT_DATE  Commit date metadata (default: current UTC date)
#   SLV_FULL_COMMIT  Full commit SHA metadata (default: git HEAD or empty)
#   SLV_RELEASE_URL  Release URL metadata (default: derived from version)
#   SLV_TARGETS      Comma-separated os:arch:cargo-triple entries. Defaults to host.
#   SLV_DIST_DIR     Output directory (default: target/release-dist)
#   SLV_SKIP_APP     Set to 1 to skip app binaries.
#   SLV_SKIP_SHARED  Set to 1 to skip shared libraries.
#   SLV_NFPM         Set to 1 to build apk/deb/rpm when `nfpm` is available.
#   SLV_CARGO_BUILDER Cargo subcommand to use instead of `build` (e.g. `zigbuild`).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

if [ -z "${SLV_VERSION:-}" ] && [ "${SLV_SNAPSHOT:-0}" = "1" ]; then
  VERSION="$(python3 "$ROOT/scripts/version.py" --snapshot)"
else
  VERSION="${SLV_VERSION:-777.77.77}"
fi
VERSION="${VERSION#v}"
SLV_VERSION="$VERSION"
COMMIT_DATE="${SLV_COMMIT_DATE:-$(date -u +%Y-%m-%dT%H:%M:%SZ)}"
FULL_COMMIT="${SLV_FULL_COMMIT:-$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || true)}"
resolve_repository() {
  if [ -n "${SLV_REPOSITORY:-}" ]; then
    printf '%s' "$SLV_REPOSITORY"
    return
  fi
  if [ -n "${GITHUB_REPOSITORY:-}" ]; then
    printf '%s' "$GITHUB_REPOSITORY"
    return
  fi
  local remote
  remote="$(git -C "$ROOT" config --get remote.origin.url 2>/dev/null || true)"
  case "$remote" in
    git@github.com:*) remote="${remote#git@github.com:}"; remote="${remote%.git}" ;;
    https://github.com/*) remote="${remote#https://github.com/}"; remote="${remote%.git}" ;;
    ssh://git@github.com/*) remote="${remote#ssh://git@github.com/}"; remote="${remote%.git}" ;;
    *) remote="" ;;
  esac
  printf '%s' "$remote"
}
REPOSITORY="$(resolve_repository)"
if [ -n "${SLV_RELEASE_URL:-}" ]; then
  RELEASE_URL="$SLV_RELEASE_URL"
elif [ -n "$REPOSITORY" ]; then
  RELEASE_URL="https://github.com/${REPOSITORY}/releases/tag/v${VERSION}"
else
  RELEASE_URL=""
fi
DIST_DIR="${SLV_DIST_DIR:-$ROOT/target/release-dist}"
CARGO_BUILDER="${SLV_CARGO_BUILDER:-build}"

export SLV_VERSION COMMIT_DATE FULL_COMMIT RELEASE_URL
export SLV_COMMIT_DATE="$COMMIT_DATE"
export SLV_FULL_COMMIT="$FULL_COMMIT"
export SLV_RELEASE_URL="$RELEASE_URL"

export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$ROOT=/slv"
export CARGO_PROFILE_RELEASE_STRIP="${CARGO_PROFILE_RELEASE_STRIP:-symbols}"

if [ -z "${SLV_TARGETS:-}" ]; then
  host="$(rustc -vV | sed -n 's/^host: //p')"
  case "$host" in
    aarch64-apple-darwin) os=darwin; arch=arm64 ;;
    x86_64-apple-darwin) os=darwin; arch=amd64 ;;
    x86_64-unknown-linux-gnu|x86_64-unknown-linux-musl) os=linux; arch=amd64 ;;
    aarch64-unknown-linux-gnu|aarch64-unknown-linux-musl) os=linux; arch=arm64 ;;
    armv7-unknown-linux-gnueabihf|armv7-unknown-linux-musleabihf) os=linux; arch=arm ;;
    x86_64-pc-windows-gnu|x86_64-pc-windows-msvc) os=windows; arch=amd64 ;;
    aarch64-pc-windows-gnu|aarch64-pc-windows-gnullvm|aarch64-pc-windows-msvc) os=windows; arch=arm64 ;;
    *) echo "Unsupported host triple: $host" >&2; exit 1 ;;
  esac
  SLV_TARGETS="${os}:${arch}:${host}"
fi

rm -rf "$DIST_DIR"
mkdir -p "$DIST_DIR"

zip_add() {
  local zip_path="$1"; shift
  python3 - "$zip_path" "$@" <<'PY'
import os, sys, zipfile
zip_path = sys.argv[1]
with zipfile.ZipFile(zip_path, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
    for spec in sys.argv[2:]:
        src, name = spec.split("::", 1)
        info = zipfile.ZipInfo.from_file(src, name)
        with open(src, "rb") as fh:
            zf.writestr(info, fh.read(), compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)
PY
}

# GitHub points the README's ../../ links at the repository showing it. Copies in
# downloads need full links.
write_readme() {
  sed "s|](\.\./\.\./|](https://github.com/${REPOSITORY:-amagioss/slv}/|g" "$ROOT/README.md" > "$1"
}

build_app() {
  local os="$1" arch="$2" triple="$3"
  local target_dir="target/${triple}/release"
  cargo "$CARGO_BUILDER" --locked --release --target "$triple" -p slv-app
  local exe="slv"
  local arcname="slv"
  if [ "$os" = "windows" ]; then exe="slv.exe"; arcname="slv.exe"; fi
  local src="$target_dir/$exe"
  [ -f "$src" ] || { echo "Missing app binary: $src" >&2; exit 1; }
  local out="$DIST_DIR/slv_${os}_${arch}.zip"
  write_readme "$target_dir/README.md"
  zip_add "$out" "$src::$arcname" "$ROOT/LICENSE::LICENSE" "$target_dir/README.md::README.md"
  echo "built $out"
}

build_shared() {
  local os="$1" arch="$2" triple="$3"
  local target_dir="target/${triple}/release"
  if [ "$os" = "darwin" ]; then
    # Programs that link the library look for it by this name. The default is its
    # path on the build machine, which stops them from starting anywhere else.
    cargo rustc --locked --release --target "$triple" -p slv-sharedlib --lib -- \
      -Clink-arg=-Wl,-install_name,@rpath/slv.dylib
  else
    cargo "$CARGO_BUILDER" --locked --release --target "$triple" -p slv-sharedlib
  fi
  local lib=""
  case "$os" in
    darwin) lib="$target_dir/libslv_sharedlib.dylib" ;;
    linux) lib="$target_dir/libslv_sharedlib.so" ;;
    windows) lib="$target_dir/slv_sharedlib.dll" ;;
  esac
  [ -f "$lib" ] || { echo "Missing shared library: $lib" >&2; exit 1; }
  local stage="$DIST_DIR/stage-shared-${os}-${arch}"
  rm -rf "$stage" && mkdir -p "$stage"
  local lib_name="slv.so"
  case "$os" in
    darwin) lib_name="slv.dylib" ;;
    windows) lib_name="slv.dll" ;;
  esac
  cp "$lib" "$stage/$lib_name"
  cp "$ROOT/crates/slv-sharedlib/include/slv.h" "$stage/slv.h"
  cp "$ROOT/LICENSE" "$stage/LICENSE"
  write_readme "$stage/README.md"
  local out="$DIST_DIR/slv-shared-lib_${os}_${arch}.zip"
  local entries=()
  for f in "$stage"/*; do entries+=("$f::$(basename "$f")"); done
  zip_add "$out" "${entries[@]}"
  rm -rf "$stage"
  echo "built $out"
}

build_nfpm() {
  local os="$1" arch="$2"
  [ "$os" = "linux" ] || return 0
  command -v nfpm >/dev/null 2>&1 || { echo "nfpm not found; skipping Linux packages" >&2; return 0; }
  local app_zip="$DIST_DIR/slv_${os}_${arch}.zip"
  [ -f "$app_zip" ] || return 0
  local stage="$DIST_DIR/stage-nfpm-${os}-${arch}"
  rm -rf "$stage" && mkdir -p "$stage"
  python3 - "$app_zip" "$stage" <<'PY'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as zf:
    zf.extractall(sys.argv[2])
PY
  chmod +x "$stage/slv"
  local nfpm_conf="$stage/nfpm.yaml"
  local nfpm_arch="$arch"
  if [ "$arch" = "arm" ] || [ "$arch" = "armv7" ]; then nfpm_arch="arm6"; fi
  cat > "$nfpm_conf" <<YAML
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
  - src: ${stage}/slv
    dst: /usr/bin/slv
    file_info:
      mode: 0755
YAML
  local package_arch="$arch"
  local package_suffix=""
  if [ "$arch" = "arm" ]; then
    package_arch="arm"
    package_suffix="v6"
  elif [ "$arch" = "armv7" ]; then
    package_arch="arm"
    package_suffix="v7"
  fi
  local target_base="slv_${os}_${package_arch}${package_suffix}"
  for packager in apk deb rpm; do
    nfpm package --config "$nfpm_conf" --packager "$packager" --target "$DIST_DIR/${target_base}.${packager}"
  done
  rm -rf "$stage"
  echo "built Linux packages for ${os}/${arch}"
}

IFS=',' read -ra TARGET_SPECS <<< "$SLV_TARGETS"
for spec in "${TARGET_SPECS[@]}"; do
  IFS=':' read -r os arch triple <<< "$spec"
  if [ -z "$os" ] || [ -z "$arch" ] || [ -z "$triple" ]; then
    echo "Invalid target spec: $spec" >&2
    exit 1
  fi
  if [ "${SLV_SKIP_APP:-0}" != "1" ]; then build_app "$os" "$arch" "$triple"; fi
  if [ "${SLV_SKIP_SHARED:-0}" != "1" ]; then build_shared "$os" "$arch" "$triple"; fi
  if [ "${SLV_NFPM:-0}" = "1" ]; then build_nfpm "$os" "$arch"; fi
done

if [ "${SLV_CASK:-0}" = "1" ] && [ -f "$DIST_DIR/slv_darwin_amd64.zip" ] && [ -f "$DIST_DIR/slv_darwin_arm64.zip" ]; then
  python3 "$ROOT/scripts/generate-cask.py" "$DIST_DIR" "$VERSION"
fi

# Checksums (sorted by filename, two-space separator matching the legacy assets).
python3 - "$DIST_DIR" <<'PY'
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
echo "wrote $DIST_DIR/slv_checksums.txt"
