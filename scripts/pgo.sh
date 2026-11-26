#!/usr/bin/env bash
# Profile-guided optimization (PGO) release build of the CLI (tesseroxide, tox) and the C library.
#
#   scripts/pgo.sh [--data DIR] [--target TRIPLE] [--no-capi] [--verify]
#
# 1. training data      scripts/pgo_data.sh DIR (models + page images; cached in DIR, default target/pgo-data)
# 2. instrumented build  RUSTFLAGS=-Cprofile-generate, separate target dir (target/pgo-gen)
# 3. training run        scripts/pgo_train.sh (lines fast/best eng/tur, PSM 3 pages in every format and
#                        renderer, OSD, eng+tur, batch) -> *.profraw
# 4. merge               llvm-profdata from rustup's llvm-tools (same LLVM as rustc):
#                        `rustup component add llvm-tools`
# 5. optimized build     RUSTFLAGS=-Cprofile-use, `--target TRIPLE` (so the flags do not reach build scripts)
#                        -> target/TRIPLE/release/{tesseroxide,tox,libtesseroxide_c.*}
# 6. --verify            also builds the plain release binary and checks that both produce byte-identical
#                        output on the training data + scripts/cli_compare-style runs (PGO only changes code
#                        layout/inlining decisions, never the arithmetic; this proves it for the build at hand).
#
# Environment: PYTHON (Pillow for pgo_data.sh), PGO_REPEAT (line list repetitions, default 4), RUSTFLAGS
# (kept, the PGO flags are appended), CARGO.
# PGO does not change results: the floating point/integer kernels are the same code, and SIMD paths are
# selected at run time as before. Measured gain (README "Server deployment"): lines +3..5%, pages +1..3%.
set -euo pipefail
HERE=$(cd "$(dirname "$0")/.." && pwd)
CARGO=${CARGO:-cargo}
HOST=$(rustc -vV | sed -n 's/^host: //p')
TARGET=$HOST
DATA=$HERE/target/pgo-data
CAPI=1
VERIFY=0
while [ $# -gt 0 ]; do
  case $1 in
  --data)
    DATA=$2
    shift
    ;;
  --target)
    TARGET=$2
    shift
    ;;
  --no-capi) CAPI=0 ;;
  --verify) VERIFY=1 ;;
  *)
    echo "unknown argument: $1" >&2
    exit 2
    ;;
  esac
  shift
done
PROF=$HERE/target/pgo-profiles
GEN_DIR=$HERE/target/pgo-gen
mkdir -p "$DATA"
DATA=$(cd "$DATA" && pwd)

PROFDATA=$(rustc --print sysroot)/lib/rustlib/$HOST/bin/llvm-profdata
[ -x "$PROFDATA" ] || PROFDATA=$(command -v llvm-profdata || true)
if [ -z "$PROFDATA" ] || [ ! -x "$PROFDATA" ]; then
  echo "llvm-profdata not found: rustup component add llvm-tools" >&2
  exit 1
fi

echo "### 1/5 training data -> $DATA"
bash "$HERE/scripts/pgo_data.sh" "$DATA"

echo "### 2/5 instrumented build ($TARGET)"
rm -rf "$PROF"
mkdir -p "$PROF"
RUSTFLAGS="${RUSTFLAGS:-} -Cprofile-generate=$PROF" \
  "$CARGO" build --release --locked --target "$TARGET" --target-dir "$GEN_DIR" -p tesseroxide --bin tox
GEN_BIN=$GEN_DIR/$TARGET/release/tox

echo "### 3/5 training"
LLVM_PROFILE_FILE="$PROF/tox-%p-%m.profraw" bash "$HERE/scripts/pgo_train.sh" "$GEN_BIN" "$DATA"

echo "### 4/5 merge ($PROFDATA)"
"$PROFDATA" merge -o "$PROF/merged.profdata" "$PROF"/*.profraw
ls -l "$PROF/merged.profdata"

echo "### 5/5 optimized build"
# (functions of the C library crate without samples only cause "profile mismatch" warnings, no errors)
USE="-Cprofile-use=$PROF/merged.profdata"
RUSTFLAGS="${RUSTFLAGS:-} $USE" "$CARGO" build --release --locked --target "$TARGET" -p tesseroxide --bins
# (separately: `--bins` would apply to the library-only C API package too and skip it)
if [ "$CAPI" = 1 ]; then
  RUSTFLAGS="${RUSTFLAGS:-} $USE" "$CARGO" build --release --locked --target "$TARGET" -p tesseroxide-capi --lib
fi
OUT=$HERE/target/$TARGET/release
ls -l "$OUT"/tesseroxide "$OUT"/tox "$OUT"/libtesseroxide_c.* 2>/dev/null || true

if [ "$VERIFY" = 1 ]; then
  echo "### verify: PGO vs plain release (byte-identical outputs)"
  "$CARGO" build --release --locked -p tesseroxide --bin tox
  bash "$HERE/scripts/pgo_verify.sh" "$OUT/tox" "$HERE/target/release/tox" "$DATA"
fi
