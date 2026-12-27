#!/usr/bin/env bash
# Validates generated cask and install scripts against staged artifacts.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REPO="$ROOT"
DIST="${SLV_DIST_DIR:-$ROOT/target/dry-run-dist}"
NOTES="$ROOT/target/dry-run-notes"
CASK="$NOTES/homebrew/Casks/slv.rb"
. "$ROOT/scripts/repo.sh"
REPOSITORY="$(slv_resolve_repository "$REPO")"
export GITHUB_REPOSITORY="${GITHUB_REPOSITORY:-$REPOSITORY}"
[ -d "$DIST" ] || { echo "missing staged dist: $DIST" >&2; exit 1; }
[ -f "$CASK" ] || { echo "missing generated cask: $CASK" >&2; exit 1; }

ruby -c "$CASK" >/dev/null
echo "cask ruby syntax ok"
if command -v brew >/dev/null 2>&1; then
  HOMEBREW_NO_AUTO_UPDATE=1 brew style "$CASK" >/dev/null
  echo "cask brew style ok"
fi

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
  mkdir -p "$INSTALL_TMP/home"
  install_from() {
    sed "s#file://$DIST#file://$1#" "$INSTALL_TMP/install.sh" > "$INSTALL_TMP/install-from.sh"
    rm -rf "$INSTALL_TMP/install"
    HOME="$INSTALL_TMP/home" SLV_INSTALL="$INSTALL_TMP/install" \
      sh "$INSTALL_TMP/install-from.sh" >/dev/null 2>"$INSTALL_TMP/messages"
  }
  install_from "$DIST"
  "$INSTALL_TMP/install/bin/slv" version | grep -q "SLV Version"
  if grep "checksum" "$INSTALL_TMP/messages"; then exit 1; fi
  echo "install.sh staged smoke ok"

  # Without checksums there is a warning, but what doesn't fit them is never installed.
  mkdir "$INSTALL_TMP/dist"
  cp "$DIST"/slv_darwin_*.zip "$INSTALL_TMP/dist"
  install_from "$INSTALL_TMP/dist"
  grep -q "Warning: the checksum" "$INSTALL_TMP/messages"
  [ -x "$INSTALL_TMP/install/bin/slv" ]
  cp "$DIST/slv_checksums.txt" "$INSTALL_TMP/dist"
  for zip in "$INSTALL_TMP"/dist/slv_darwin_*.zip; do echo "x" >> "$zip"; done
  if install_from "$INSTALL_TMP/dist"; then
    echo "a damaged download was installed" >&2
    exit 1
  fi
  grep -q "checksum is wrong" "$INSTALL_TMP/messages"
  [ -z "$(ls "$INSTALL_TMP/install/bin")" ]
  echo "install.sh checksum checks ok"
fi

# Which file install.sh takes for which system. It stops at the download, which fails.
TARGET_TMP="$(mktemp -d)"
trap 'rm -rf "$TARGET_TMP" "${INSTALL_TMP:-}"' EXIT
mkdir -p "$TARGET_TMP/bin"
cat > "$TARGET_TMP/bin/curl" <<'SH'
#!/bin/sh
for arg in "$@"; do
  case "$arg" in
    http://*|https://*) printf '%s\n' "$arg" >> "$SLV_TEST_URL_LOG" ;;
  esac
done
exit 1
SH
printf '#!/bin/sh\nprintf "%%s\\n" "$SLV_TEST_UNAME"\n' > "$TARGET_TMP/bin/uname"
chmod +x "$TARGET_TMP/bin/curl" "$TARGET_TMP/bin/uname"
# The arguments are the expected file, the system for `uname`, and other variables.
check_target() {
  : > "$TARGET_TMP/urls.log"
  local expected="$1" system="$2"
  shift 2
  if env PATH="$TARGET_TMP/bin:$PATH" SLV_REPO=owner/repo SLV_INSTALL="$TARGET_TMP/install" \
    SLV_TEST_URL_LOG="$TARGET_TMP/urls.log" SLV_TEST_UNAME="$system" "$@" \
    sh "$REPO/pages/scripts/install.sh" >/dev/null 2>"$TARGET_TMP/messages"; then
    echo "install.sh has ignored a failed download" >&2
    exit 1
  fi
  local url="https://github.com/owner/repo/releases/latest/download/$expected"
  if [ "$(cat "$TARGET_TMP/urls.log")" != "${expected:+$url}" ]; then
    echo "install.sh: $system $*: $(cat "$TARGET_TMP/urls.log" "$TARGET_TMP/messages")" >&2
    exit 1
  fi
}
check_target slv_darwin_amd64.zip "Darwin x86_64"
check_target slv_darwin_arm64.zip "Darwin arm64"
check_target slv_linux_amd64.zip "Linux x86_64"
check_target slv_linux_arm64.zip "Linux aarch64"
check_target slv_linux_arm.zip "Linux armv7l"
check_target slv_windows_amd64.zip "MINGW64_NT-10.0 x86_64" OS=Windows_NT PROCESSOR_ARCHITECTURE=AMD64
check_target slv_windows_arm64.zip "MINGW64_NT-10.0 x86_64" OS=Windows_NT PROCESSOR_ARCHITECTURE=ARM64
check_target slv_windows_arm64.zip "MINGW32_NT-10.0 i686" OS=Windows_NT PROCESSOR_ARCHITECTURE=x86 PROCESSOR_ARCHITEW6432=ARM64
for system in "Linux armv6l" "Linux riscv64" "Linux i686" "FreeBSD amd64"; do
  check_target "" "$system"
  grep -q "there is no SLV for $system" "$TARGET_TMP/messages"
done
echo "install.sh target selection checks ok"

# install.ps1: PowerShell parser + Linux pwsh behavioral emulation using staged windows zip.
if command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; then
  PS_TMP="$ROOT/target/validate-install-ps"
  rm -rf "$PS_TMP" && mkdir -p "$PS_TMP/bin" "$PS_TMP/work/home" "$PS_TMP/work/install"
  docker run --rm --platform linux/amd64 -v "$REPO":/repo mcr.microsoft.com/powershell:latest \
    pwsh -NoProfile -Command '$tokens=$null; $errors=$null; [System.Management.Automation.Language.Parser]::ParseFile("/repo/pages/scripts/install.ps1",[ref]$tokens,[ref]$errors) | Out-Null; if ($errors.Count -gt 0) { $errors | ForEach-Object { Write-Error $_.Message }; exit 1 } else { Write-Output "install.ps1 syntax ok" }'
  # Linux behavioral emulation: replace only URL, path separators, and tar.exe with Expand-Archive.
  python3 - "$REPO/pages/scripts/install.ps1" "$PS_TMP/work/install.ps1" "$REPOSITORY" <<'PYPS1'
import sys
from pathlib import Path
source, dest, repository = sys.argv[1:]
text = Path(source).read_text().replace("__SLV_REPOSITORY__", repository)
text = text.replace("https://github.com/${SlvRepo}/releases/latest/download", "file:///dist")
Path(dest).write_text(text)
PYPS1
  sed -i.bak 's#\\#/#g; s#tar.exe xf \$SLVZip -C \$BinDir#Expand-Archive -LiteralPath $SLVZip -DestinationPath $BinDir -Force; $LASTEXITCODE = 0#' "$PS_TMP/work/install.ps1"
  rm -f "$PS_TMP/work/install.ps1.bak"
  cat > "$PS_TMP/bin/curl.exe" <<'SH'
#!/bin/sh
# shim: curl.exe ... -Lo <dest> <file://url>
while [ "$1" != "-Lo" ]; do shift; done
cp "${3#file://}" "$2"
SH
  chmod +x "$PS_TMP/bin/curl.exe"
  mkdir "$PS_TMP/dist"
  cp "$DIST"/slv_windows_*.zip "$DIST/slv_checksums.txt" "$PS_TMP/dist"
  # The arguments are given to docker.
  install_ps1() {
    rm -rf "$PS_TMP/work/install" && mkdir "$PS_TMP/work/install"
    docker run --rm --platform linux/amd64 \
      -v "$PS_TMP":/ps -v "$PS_TMP/dist":/dist:ro -w /ps/work \
      -e PATH=/ps/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
      -e HOME=/ps/work/home -e SLV_INSTALL=/ps/work/install "$@" \
      mcr.microsoft.com/powershell:latest \
      pwsh -NoProfile -File /ps/work/install.ps1 > "$PS_TMP/messages" 2>&1
  }
  for arch in AMD64:x86-64 ARM64:Aarch64; do
    install_ps1 -e "PROCESSOR_ARCHITECTURE=${arch%%:*}"
    file "$PS_TMP/work/install/bin/slv.exe" | grep -q "PE32+ executable.*${arch#*:}"
    if grep "checksum" "$PS_TMP/messages"; then exit 1; fi
  done
  echo "install.ps1 syntax + emulated extraction smoke ok"
  if install_ps1 -e PROCESSOR_ARCHITECTURE=x86; then exit 1; fi
  grep -q "There is no SLV for x86" "$PS_TMP/messages"
  rm "$PS_TMP/dist/slv_checksums.txt"
  install_ps1
  grep -q "could not be verified" "$PS_TMP/messages"
  cp "$DIST/slv_checksums.txt" "$PS_TMP/dist"
  echo x >> "$PS_TMP/dist/slv_windows_amd64.zip"
  if install_ps1; then
    echo "install.ps1 has installed a damaged download" >&2
    exit 1
  fi
  grep -q "checksum is wrong" "$PS_TMP/messages"
  # On this side of a shared folder, a deletion can take a moment to show up.
  [ -z "$(docker run --rm --platform linux/amd64 -v "$PS_TMP":/ps \
    mcr.microsoft.com/powershell:latest ls /ps/work/install/bin)" ]
  echo "install.ps1 checksum and processor checks ok"
  # A version works with or without its "v", and a failed download must not end in success.
  printf '#!/bin/sh\nwhile [ "$1" != "-Lo" ]; do shift; done\necho "$3" >> /ps/urls.log\nexit 22\n' > "$PS_TMP/bin/curl.exe"
  docker run --rm --platform linux/amd64 -v "$PS_TMP":/ps \
    -e PATH=/ps/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
    -e HOME=/ps/work/home -e SLV_INSTALL=/ps/work/install \
    mcr.microsoft.com/powershell:latest \
    pwsh -NoProfile -Command 'foreach ($v in "v1.2.3", "1.2.3") {
      try { Get-Content -Raw /ps/work/install.ps1 | Invoke-Expression }
      catch { if ("$_" -like "Could not download *") { continue } }
      exit 1
    }
    exit 0'
  [ "$(cat "$PS_TMP/urls.log")" = "$(printf 'https://github.com/%s/releases/download/v1.2.3/slv_windows_amd64.zip\n' "$REPOSITORY" "$REPOSITORY")" ]
  echo "install.ps1 version and failed download checks ok"
  rm -rf "$PS_TMP"
fi
