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
  mkdir -p "$INSTALL_TMP/home" "$INSTALL_TMP/install"
  HOME="$INSTALL_TMP/home" SLV_INSTALL="$INSTALL_TMP/install" sh "$INSTALL_TMP/install.sh" >/dev/null
  "$INSTALL_TMP/install/bin/slv" version | grep -q "SLV Version"
  echo "install.sh staged smoke ok"
fi

# Target-selection checks for install.sh (Windows and 32-bit ARM asset names).
TARGET_TMP="$(mktemp -d)"
trap 'rm -rf "$TARGET_TMP"' EXIT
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
chmod +x "$TARGET_TMP/bin/curl"
cat > "$TARGET_TMP/bin/uname" <<'SH'
#!/bin/sh
printf '%s\n' "Linux armv7l"
SH
chmod +x "$TARGET_TMP/bin/uname"
PATH="$TARGET_TMP/bin:$PATH" SLV_REPO=owner/repo SLV_INSTALL="$TARGET_TMP/install" \
  SLV_TEST_URL_LOG="$TARGET_TMP/urls.log" sh "$REPO/pages/scripts/install.sh" >/dev/null 2>&1 || true
grep -q 'slv_linux_arm\.zip$' "$TARGET_TMP/urls.log"
PATH="$TARGET_TMP/bin:$PATH" OS=Windows_NT SLV_REPO=owner/repo SLV_INSTALL="$TARGET_TMP/install" \
  SLV_TEST_URL_LOG="$TARGET_TMP/urls.log" sh "$REPO/pages/scripts/install.sh" >/dev/null 2>&1 || true
grep -q 'slv_windows_amd64\.zip$' "$TARGET_TMP/urls.log"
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
  sed -i.bak 's#\\#/#g; s#tar.exe xf \$SLVZip -C \$BinDir#Expand-Archive -LiteralPath $SLVZip -DestinationPath $BinDir -Force#' "$PS_TMP/work/install.ps1"
  rm -f "$PS_TMP/work/install.ps1.bak"
  cat > "$PS_TMP/bin/curl.exe" <<'SH'
#!/bin/sh
# shim: curl.exe --fail -Lo <dest> <file://url>
cp "${4#file://}" "$3"
SH
  chmod +x "$PS_TMP/bin/curl.exe"
  docker run --rm --platform linux/amd64 \
    -v "$PS_TMP":/ps -v "$DIST":/dist:ro -w /ps/work \
    -e PATH=/ps/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
    -e HOME=/ps/work/home -e SLV_INSTALL=/ps/work/install \
    mcr.microsoft.com/powershell:latest \
    pwsh -NoProfile -File /ps/work/install.ps1 >/dev/null
  [ -s "$PS_TMP/work/install/bin/slv.exe" ]
  file "$PS_TMP/work/install/bin/slv.exe" | grep -q "PE32+ executable"
  echo "install.ps1 syntax + emulated extraction smoke ok"
  # A version works with or without its "v", and a failed download must not end in success.
  printf '#!/bin/sh\necho "$4" >> /ps/urls.log\nexit 22\n' > "$PS_TMP/bin/curl.exe"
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
