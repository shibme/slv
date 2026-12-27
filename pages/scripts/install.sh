#!/bin/sh

set -e

slv_repo="${SLV_REPO:-__SLV_REPOSITORY__}"
case "$slv_repo" in
	*__SLV_*)
		echo "Error: SLV_REPO is not configured" 1>&2
		exit 1
		;;
esac

if ! command -v unzip >/dev/null && ! command -v 7z >/dev/null; then
	echo "Error: either unzip or 7z is required to install SLV" 1>&2
	exit 1
fi

if [ "$OS" = "Windows_NT" ]; then
	system="Windows ${PROCESSOR_ARCHITEW6432:-$PROCESSOR_ARCHITECTURE}"
else
	system="$(uname -sm)"
fi
case $system in
"Darwin x86_64") target="darwin_amd64" ;;
"Darwin arm64") target="darwin_arm64" ;;
"Linux x86_64"|"Linux amd64") target="linux_amd64" ;;
"Linux aarch64"|"Linux arm64") target="linux_arm64" ;;
"Linux armv7l"|"Linux armv8l") target="linux_arm" ;;
"Windows ARM64") target="windows_arm64" ;;
"Windows AMD64"|"Windows ") target="windows_amd64" ;;
*)
	echo "Error: there is no SLV for $system" 1>&2
	exit 1
	;;
esac

if [ $# -eq 0 ]; then
	slv_release="https://github.com/${slv_repo}/releases/latest/download"
else
	slv_release="https://github.com/${slv_repo}/releases/download/${1}"
fi

# Prints the SHA-256 of a file, or nothing if there is no program that knows it.
sha256_of() {
	if command -v sha256sum >/dev/null; then
		sha256sum "$1" | cut -d ' ' -f 1
	elif command -v shasum >/dev/null; then
		shasum -a 256 "$1" | cut -d ' ' -f 1
	elif command -v openssl >/dev/null; then
		openssl dgst -sha256 "$1" | sed 's/.* //'
	fi
}

slv_install="${SLV_INSTALL:-$HOME/.slv}"
bin_dir="$slv_install/bin"
exe="$bin_dir/slv"

if [ ! -d "$bin_dir" ]; then
	mkdir -p "$bin_dir"
fi

curl --fail --location --progress-bar --output "$exe.zip" "$slv_release/slv_${target}.zip"
checksums="$(curl --fail --location --silent "$slv_release/slv_checksums.txt" || true)"
expected="$(echo "$checksums" | sed -n "s/^\([0-9a-f]\{64\}\)  slv_${target}\.zip\$/\1/p")"
actual="$(sha256_of "$exe.zip")"
if [ -z "$expected" ] || [ -z "$actual" ]; then
	echo "Warning: the checksum of the download could not be verified" 1>&2
elif [ "$expected" != "$actual" ]; then
	rm "$exe.zip"
	echo "Error: the download is damaged, because its checksum is wrong. Please try again" 1>&2
	exit 1
fi
if command -v unzip >/dev/null; then
	unzip -d "$bin_dir" -o "$exe.zip"
else
	7z x -o"$bin_dir" -y "$exe.zip"
fi
chmod +x "$exe"
rm "$exe.zip"

echo "SLV was installed successfully to $exe"
if command -v slv >/dev/null; then
	echo "Run 'slv --help' to get started"
else
	case $SHELL in
	/bin/zsh) shell_profile=".zshrc" ;;
	*) shell_profile=".bashrc" ;;
	esac
	echo "Manually add the directory to your \$HOME/$shell_profile (or similar)"
	echo "  export SLV_INSTALL=\"$slv_install\""
	echo "  export PATH=\"\$SLV_INSTALL/bin:\$PATH\""
	echo "Run '$exe --help' to get started"
fi
echo
