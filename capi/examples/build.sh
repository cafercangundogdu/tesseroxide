#!/bin/bash
# Compiles capi_ocr.c twice from the IDENTICAL source: libtesseract (Homebrew/pkg-config) and libtesseroxide_c.
#   capi/examples/build.sh [output_dir]      -> <dir>/capi_ocr_tesseract, <dir>/capi_ocr_tesseroxide
# Requires: C compiler, Leptonica headers + library (for pixRead; libtesseroxide_c does not link against it).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
OUT=${1:-$ROOT/target/capi-example}
mkdir -p "$OUT"
CC=${CC:-cc}
(cd "$ROOT" && cargo build --release -q -p tesseroxide-capi)
LIB="$ROOT/target/release"

PKG_CFLAGS=$(pkg-config --cflags lept 2>/dev/null || echo "-I/usr/include/leptonica")
PKG_LIBS=$(pkg-config --libs lept 2>/dev/null || echo "-L/opt/homebrew/lib -lleptonica")

# 1) Tesseract
if pkg-config --exists tesseract 2>/dev/null; then
  for p in capi_ocr capi_osd; do
    $CC -O2 -o "$OUT/${p}_tesseract" "$HERE/$p.c" $(pkg-config --cflags --libs tesseract) $PKG_CFLAGS $PKG_LIBS
  done
else
  echo "warning: pkg-config tesseract not found; building only the tesseroxide variant" >&2
fi
# 2) tesseroxide: capi/include comes first, so <tesseract/capi.h> resolves to ours
for p in capi_ocr capi_osd; do
  $CC -O2 -o "$OUT/${p}_tesseroxide" "$HERE/$p.c" -I"$ROOT/capi/include" $PKG_CFLAGS \
    -L"$LIB" -ltesseroxide_c $PKG_LIBS -Wl,-rpath,"$LIB"
done
echo "$OUT"
