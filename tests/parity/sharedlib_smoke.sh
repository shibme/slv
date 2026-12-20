#!/bin/sh
# Builds the Rust cdylib and compiles/runs a C consumer against the header.
# Usage (from repository root): tests/parity/sharedlib_smoke.sh
set -eu
ROOT="$(pwd)"
cargo build -p slv-sharedlib >/dev/null
WORK="$ROOT/target/parity/sharedlib-smoke"
rm -rf "$WORK" && mkdir -p "$WORK/home" "$WORK/app" "$WORK/work"
export HOME="$WORK/home" SLV_APP_DATA_DIR="$WORK/app"
BIN="$ROOT/target/debug/slv"
cd "$WORK/work"
out=$("$BIN" env new service direct --name lib-smoke)
pk=$(printf '%s\n' "$out" | sed -n 's/^Public Key:[[:space:]]*//p')
sk=$(printf '%s\n' "$out" | sed -n 's/^Secret Key:[[:space:]]*//p')
"$BIN" vault new -v lib.slv.yaml --env-pubkey "$pk" >/dev/null
export SLV_ENV_SECRET_KEY="$sk"
LIB_DIR="$ROOT/target/debug"
case "$(uname -s)" in
  Darwin) EXT=dylib; LINK="-L$LIB_DIR -lslv_sharedlib -Wl,-rpath,$LIB_DIR" ;;
  *) EXT=so; LINK="-L$LIB_DIR -lslv_sharedlib -Wl,-rpath,$LIB_DIR" ;;
esac
if [ -n "${CC:-}" ]; then :; fi
cc -I"$ROOT/crates/slv-sharedlib/include" "$ROOT/tests/parity/sharedlib_consumer.c" $LINK -o "$WORK/consumer"
"$WORK/consumer" "$WORK/work/lib.slv.yaml"
echo "sharedlib C consumer smoke: ok"
