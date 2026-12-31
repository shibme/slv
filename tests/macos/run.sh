#!/usr/bin/env bash
# Uses SLV for Mac like a person in a terminal, on Linux: Darling (https://www.darlinghq.org) runs programs for
# macOS there. It has a keychain of its own, which the other tests have to keep away from.
#
#     CI=true tests/macos/run.sh slv_darwin_arm64.zip
#
# Only run this on a machine that is thrown away afterwards, like those of GitHub. It needs root, installs
# Darling, and changes what is mounted.
#
# Darling only has untested builds, one for most days, and deletes them after a week. So a problem is only one of
# SLV if the newest and the oldest build have it. If none of them works, nobody can tell, and this only warns.
set -euo pipefail

store="https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frkl6trjljgg/b/darlinghq/o"
darling=/opt/darling/bin/darling
security=/opt/darling/libexec/darling/usr/bin/security

if [ $# -ne 1 ] || [ ! -f "$1" ]; then
  echo "usage: $0 slv_darwin_<amd64|arm64>.zip" >&2
  exit 2
fi
if [ "${CI:-}" != true ]; then
  echo "$0 changes the machine that it runs on, so it only does that with CI=true" >&2
  exit 2
fi
tests="$(cd "$(dirname "$0")/.." && pwd)"
host="$(uname -m | sed 's/aarch64/arm64/')"
work="$(mktemp -d)"
unzip -q "$1" slv -d "$work"
chmod +x "$work/slv"
slv="$work/slv-in-darling"
printf '#!/bin/sh\nexec "%s" "%s" "$@"\n' "$tests/macos/in-darling.py" "$work/slv" >"$slv"
chmod +x "$slv"

# Programs in Darling find the files of this machine in this folder. Now everybody does, so a path means the
# same to both sides.
root=/Volumes/SystemRoot
sudo mkdir -p "$root"
mountpoint -q "$root" || sudo mount --bind / "$root"
export TMPDIR="$root/tmp"

install_darling() {
  local file from="$store/nightly%2F${build:8:8}%2F$build"
  [ ! -x "$darling" ] || "$darling" shutdown || true
  sudo rm -rf /opt/darling "$HOME/.darling"
  for file in SHA256SUMS macho.tar.xz "host-$host.tar.xz"; do
    curl -fsS --retry 3 -o "$work/$build-$file" "$from-$file" || return 1
  done
  (cd "$work" && sha256sum --check --ignore-missing "$build-SHA256SUMS") || return 1
  for file in macho "host-$host"; do
    sudo tar -xJf "$work/$build-$file.tar.xz" -C / || return 1
  done
  timeout 120 "$darling" shell sw_vers && [ -x "$security" ]
}

run_test() {
  python3 -B "$tests/$1" "$slv" 2>&1 | tee "$work/log"
}

use_slv() {
  "$slv" version &&
    run_test macos/keychain.py &&
    # The other tests expect that there is no keychain. Darling only notices that when it starts again.
    "$darling" shutdown && sudo rm "$security" && "$darling" shell true &&
    run_test terminal/cli.py &&
    run_test terminal/tui.py
}

# The checksums come last, so a build that has them is complete.
builds="$(curl -fsS --retry 3 "$store?prefix=nightly/&limit=1000" |
  grep -oE 'darling-[0-9]{8}-[0-9a-f]+-SHA256SUMS' | sed 's/-SHA256SUMS$//' | sort -u)" || builds=""
newest="$(tail -n 1 <<<"$builds")"
oldest="$(head -n 1 <<<"$builds")"
tried=""
for build in $(printf '%s\n' "$newest" "$oldest" | uniq); do
  echo "== $build"
  if ! install_darling; then
    echo "$build doesn't work"
  elif use_slv; then
    [ -z "$tried" ] || echo "::notice::SLV for Mac works with $build, but not with$tried"
    echo "SLV for Mac: ok"
    exit 0
  else
    tried="$tried $build"
  fi
done
if [ -z "$tried" ]; then
  echo "::warning::No build of Darling works at the moment, so nobody has tried SLV for Mac"
  exit 0
fi
# Not everybody can read the log, so the end of it is also on the page.
problem="$(tail -n 20 "$work/log")"
problem="${problem//%/%25}"
problem="${problem//$'\r'/%0D}"
echo "::error::SLV for Mac has a problem, at least with$tried:%0A${problem//$'\n'/%0A}"
exit 1
