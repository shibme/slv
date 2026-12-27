#!/usr/bin/env bash
# Checks the install scripts and the Homebrew cask. The downloads are small fakes, so nothing has to
# be built for it. The script for Windows needs Docker, and is left out without it.
set -Eeuo pipefail
trap 'echo "$0: line $LINENO should not have failed" >&2' ERR
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# Not in the folder of the system, because Docker often can't see that.
TMP="$ROOT/target/test-tmp/installers"
DIST="$TMP/dist"
trap 'rm -rf "$TMP"' EXIT
rm -rf "$TMP" && mkdir -p "$DIST" "$TMP/home"

# Every fake program tells which system it is for.
python3 - "$DIST" <<'PY'
import hashlib, sys, zipfile
from pathlib import Path

dist = Path(sys.argv[1])
checksums = ""
systems = ("darwin_amd64", "darwin_arm64", "linux_amd64", "linux_arm64", "linux_arm", "windows_amd64", "windows_arm64")
for system in systems:
    path = dist / f"slv_{system}.zip"
    with zipfile.ZipFile(path, "w") as file:
        name = "slv.exe" if "windows" in system else "slv"
        file.writestr(name, f"#!/bin/sh\necho for {system}\n")
    checksums += f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}\n"
(dist / "slv_checksums.txt").write_text(checksums)
PY

# The cask
CASK="$TMP/slv.rb"
SLV_REPOSITORY=owner/repo python3 "$ROOT/scripts/generate-cask.py" "$DIST" v1.2.3 "$CASK" >/dev/null
ruby -c "$CASK" >/dev/null
for text in 'version "1.2.3"' \
  'url "https://github.com/owner/repo/releases/download/v#{version}/slv_darwin_#{arch}.zip"' \
  'bash_completion "completions/slv.bash"' \
  'zsh_completion "completions/_slv"' \
  'fish_completion "completions/slv.fish"' \
  "$(sed -n 's/  slv_darwin_amd64.zip$//p' "$DIST/slv_checksums.txt")" \
  "$(sed -n 's/  slv_darwin_arm64.zip$//p' "$DIST/slv_checksums.txt")"; do
  grep -qF "$text" "$CASK" || { echo "the cask has no $text" >&2; exit 1; }
done
echo "Homebrew cask: ok"

# install.sh
case "$(uname -sm)" in
  "Darwin arm64") HOST=darwin_arm64 ;;
  "Darwin x86_64") HOST=darwin_amd64 ;;
  "Linux x86_64") HOST=linux_amd64 ;;
  "Linux aarch64") HOST=linux_arm64 ;;
  *) echo "this check doesn't know $(uname -sm)" >&2; exit 1 ;;
esac
# Takes the downloads from a folder.
install_from() {
  sed "s#https://github.com/\${slv_repo}/releases/latest/download#file://$1#" \
    "$ROOT/pages/scripts/install.sh" > "$TMP/install.sh"
  rm -rf "$TMP/install"
  HOME="$TMP/home" SLV_REPO=owner/repo SLV_INSTALL="$TMP/install" \
    sh "$TMP/install.sh" >/dev/null 2>"$TMP/messages"
}
install_from "$DIST"
[ "$("$TMP/install/bin/slv")" = "for $HOST" ]
if grep "checksum" "$TMP/messages"; then exit 1; fi

# Without checksums there is a warning, but what doesn't fit them is never installed.
mkdir "$TMP/other"
cp "$DIST/slv_$HOST.zip" "$TMP/other"
install_from "$TMP/other"
grep -q "Warning: the checksum" "$TMP/messages"
[ -x "$TMP/install/bin/slv" ]
cp "$DIST/slv_checksums.txt" "$TMP/other"
echo x >> "$TMP/other/slv_$HOST.zip"
if install_from "$TMP/other"; then
  echo "install.sh has installed a damaged download" >&2
  exit 1
fi
grep -q "checksum is wrong" "$TMP/messages"
[ -z "$(ls "$TMP/install/bin")" ]

# Which file install.sh takes for which system. It stops at the download, which fails.
mkdir "$TMP/bin"
cat > "$TMP/bin/curl" <<'SH'
#!/bin/sh
for arg in "$@"; do
  case "$arg" in
    http://*|https://*) printf '%s\n' "$arg" >> "$SLV_TEST_URL_LOG" ;;
  esac
done
exit 1
SH
printf '#!/bin/sh\nprintf "%%s\\n" "$SLV_TEST_UNAME"\n' > "$TMP/bin/uname"
chmod +x "$TMP/bin/curl" "$TMP/bin/uname"
# The arguments are the expected file, the system for `uname`, and other variables.
check_target() {
  : > "$TMP/urls"
  local expected="$1" system="$2"
  shift 2
  if env PATH="$TMP/bin:$PATH" SLV_REPO=owner/repo SLV_INSTALL="$TMP/install" \
    SLV_TEST_URL_LOG="$TMP/urls" SLV_TEST_UNAME="$system" "$@" \
    sh "$ROOT/pages/scripts/install.sh" >/dev/null 2>"$TMP/messages"; then
    echo "install.sh has ignored a failed download" >&2
    exit 1
  fi
  local url="https://github.com/owner/repo/releases/latest/download/$expected"
  if [ "$(cat "$TMP/urls")" != "${expected:+$url}" ]; then
    echo "install.sh: $system $*: $(cat "$TMP/urls" "$TMP/messages")" >&2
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
  grep -q "there is no SLV for $system" "$TMP/messages"
done
echo "install.sh: ok"

# install.ps1, in PowerShell for Linux. For that, only the paths and `tar.exe` have to be different.
if ! command -v docker >/dev/null 2>&1 || ! docker info >/dev/null 2>&1; then
  echo "install.ps1: left out, because Docker is not running" >&2
  exit 0
fi
IMAGE=mcr.microsoft.com/powershell:latest
rm "$TMP/bin/curl" "$TMP/bin/uname"
mkdir "$TMP/files"
sed 's#https://github.com/${SlvRepo}/releases/latest/download#file:///files#; s#\\#/#g; s#tar.exe xf \$SLVZip -C \$BinDir#Expand-Archive -LiteralPath $SLVZip -DestinationPath $BinDir -Force; $LASTEXITCODE = 0#' \
  "$ROOT/pages/scripts/install.ps1" > "$TMP/install.ps1"
grep -q "Expand-Archive" "$TMP/install.ps1"
# Always with the arguments `-Lo <file> <address>` at the end
cat > "$TMP/bin/curl.exe" <<'SH'
#!/bin/sh
while [ "$1" != "-Lo" ]; do shift; done
cp "${3#file://}" "$2"
SH
chmod +x "$TMP/bin/curl.exe"
# The arguments up to `--` are for Docker, the others are the command.
powershell() {
  local options=()
  while [ "$1" != "--" ]; do options+=("$1"); shift; done
  shift
  rm -rf "$TMP/install" && mkdir "$TMP/install"
  docker run --rm --platform linux/amd64 --user "$(id -u):$(id -g)" -w /ps \
    -v "$TMP":/ps -v "$TMP/files":/files:ro -v "$ROOT/pages":/pages:ro \
    -e PATH=/ps/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
    -e HOME=/ps/home -e SLV_REPO=owner/repo -e SLV_INSTALL=/ps/install \
    ${options[@]+"${options[@]}"} "$IMAGE" "$@" > "$TMP/messages" 2>&1
}
powershell -- pwsh -NoProfile -Command '$errors = $null
  [System.Management.Automation.Language.Parser]::ParseFile("/pages/scripts/install.ps1", [ref]$null, [ref]$errors) | Out-Null
  $errors | ForEach-Object { $_.Message }
  exit $errors.Count' || { cat "$TMP/messages" >&2; exit 1; }
install_ps1() { powershell "$@" -- pwsh -NoProfile -File /ps/install.ps1; }
cp "$DIST"/slv_windows_*.zip "$DIST/slv_checksums.txt" "$TMP/files"
for processor in AMD64:amd64 ARM64:arm64; do
  install_ps1 -e "PROCESSOR_ARCHITECTURE=${processor%%:*}" || { cat "$TMP/messages" >&2; exit 1; }
  grep -q "for windows_${processor#*:}" "$TMP/install/bin/slv.exe"
  if grep "checksum" "$TMP/messages"; then exit 1; fi
done
if install_ps1 -e PROCESSOR_ARCHITECTURE=x86; then exit 1; fi
grep -q "There is no SLV for x86" "$TMP/messages"
rm "$TMP/files/slv_checksums.txt"
install_ps1
grep -q "could not be verified" "$TMP/messages"
cp "$DIST/slv_checksums.txt" "$TMP/files"
echo x >> "$TMP/files/slv_windows_amd64.zip"
# The container looks itself. On this side of a shared folder, a deletion can take a moment.
powershell -- sh -c 'if pwsh -NoProfile -File /ps/install.ps1; then exit 1; fi; [ -z "$(ls /ps/install/bin)" ]' ||
  { echo "install.ps1 has installed a damaged download" >&2; exit 1; }
grep -q "checksum is wrong" "$TMP/messages"

# A version works with or without its "v", and a failed download must not end in success.
printf '#!/bin/sh\nwhile [ "$1" != "-Lo" ]; do shift; done\necho "$3" >> /ps/urls\nexit 22\n' > "$TMP/bin/curl.exe"
: > "$TMP/urls"
powershell -- pwsh -NoProfile -Command 'foreach ($v in "v1.2.3", "1.2.3") {
    try { Get-Content -Raw /ps/install.ps1 | Invoke-Expression }
    catch { if ("$_" -like "Could not download *") { continue } }
    exit 1
  }
  exit 0'
url=https://github.com/owner/repo/releases/download/v1.2.3/slv_windows_amd64.zip
[ "$(cat "$TMP/urls")" = "$(printf '%s\n' "$url" "$url")" ]
echo "install.ps1: ok"
