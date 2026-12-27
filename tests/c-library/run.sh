#!/bin/sh
# Builds the C library and a C program that stores and reads a secret with it.
# Run it from the root of the repository: tests/c-library/run.sh
set -eu
ROOT="$(pwd)"
cargo build -p slv-app -p slv-sharedlib >/dev/null
BIN="$ROOT/target/debug/slv"
WORK="$ROOT/target/test-tmp/c-library"
rm -rf "$WORK" && mkdir -p "$WORK/home" "$WORK/app" "$WORK/work"
export HOME="$WORK/home" SLV_APP_DATA_DIR="$WORK/app"
cd "$WORK/work"
out=$("$BIN" env new service direct --name c-library)
pk=$(printf '%s\n' "$out" | sed -n 's/^Public Key:[[:space:]]*//p')
sk=$(printf '%s\n' "$out" | sed -n 's/^Secret Key:[[:space:]]*//p')
"$BIN" vault new -v lib.slv.yaml --env-pubkey "$pk" >/dev/null
export SLV_ENV_SECRET_KEY="$sk"
"${CC:-cc}" -I"$ROOT/crates/slv-sharedlib/include" "$ROOT/tests/c-library/consumer.c" \
  -L"$ROOT/target/debug" -lslv_sharedlib -Wl,-rpath,"$ROOT/target/debug" -o "$WORK/consumer"
"$WORK/consumer" "$WORK/work/lib.slv.yaml"
echo "C library: ok"
