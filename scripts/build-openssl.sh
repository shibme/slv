#!/usr/bin/env bash
# Builds OpenSSL for SLV for Windows on ARM, which needs it for SSH. The crate
# openssl-src does that for all other targets, but it doesn't know this one. So
# this takes the sources from that crate, which Cargo has checked, and the same
# settings. Prints the variables with which Cargo finds the result, one
# NAME=value per line.
#
# CC_aarch64_pc_windows_gnullvm and AR_aarch64_pc_windows_gnullvm have to be set.
#
# Usage:
#   scripts/build-openssl.sh <install-dir>
set -euo pipefail

if [ $# -ne 1 ]; then
  echo "usage: $0 <install-dir>" >&2
  exit 1
fi
target="aarch64-pc-windows-gnullvm"
cc="${CC_aarch64_pc_windows_gnullvm:?}"
ar="${AR_aarch64_pc_windows_gnullvm:?}"
mkdir -p "$1"
dir="$(cd "$1" && pwd)"

cd "$(dirname "$0")/.."
crate="$(cargo metadata --locked --format-version 1 --filter-platform "$target" | python3 -c '
import json, os, sys
packages = json.load(sys.stdin)["packages"]
print(next(os.path.dirname(p["manifest_path"]) for p in packages if p["name"] == "openssl-src"))')"
# With the version in its name, nobody gets an old one from a cache.
dir="$dir/$(basename "$crate")"

if [ ! -f "$dir/lib/libcrypto.a" ]; then
  build="$(mktemp -d)"
  trap 'rm -rf "$build"' EXIT
  cp -R "$crate/openssl/." "$build"
  cd "$build"
  # OpenSSL reads settings from the second folder. Everybody could make a folder such as C:\usr, but not this one.
  # shellcheck disable=SC2016
  CC="$cc" AR="$ar" RANLIB="${ar%ar}ranlib" perl ./Configure mingwarm64 -ffunction-sections -fdata-sections \
    --prefix=/usr/local '--openssldir=SYS$MANAGER:[OPENSSL]' --libdir=lib no-shared no-module no-tests \
    no-comp no-zlib no-zlib-dynamic no-ssl3 no-md2 no-rc5 no-weak-ssl-ciphers no-camellia no-idea no-seed no-capieng >&2
  make -j"$(getconf _NPROCESSORS_ONLN)" build_libs >&2
  make DESTDIR="$build/out" install_dev >&2
  rm -rf "$dir"
  mv "$build/out/usr/local" "$dir"
fi

cat <<EOF
AARCH64_PC_WINDOWS_GNULLVM_OPENSSL_DIR=$dir
AARCH64_PC_WINDOWS_GNULLVM_OPENSSL_STATIC=1
AARCH64_PC_WINDOWS_GNULLVM_OPENSSL_NO_VENDOR=1
EOF
