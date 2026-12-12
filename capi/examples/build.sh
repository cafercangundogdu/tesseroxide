#!/bin/bash
# Compiles capi_ocr.c and capi_osd.c twice from the IDENTICAL source: libtesseract and libtesseroxide_c.
#   capi/examples/build.sh [output_dir]      -> <dir>/capi_{ocr,osd}_tesseract, <dir>/capi_{ocr,osd}_tesseroxide
# Requires: C compiler, Leptonica headers + library (for pixRead; libtesseroxide_c does not link against it).
# libtesseract is the installed one (Homebrew/pkg-config) or, with TESS_SRC and TESS_BUILD set as for
# harness/build.sh, the static library of that source build.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
OUT=${1:-$ROOT/target/capi-example}
mkdir -p "$OUT"
CC=${CC:-cc}
(cd "$ROOT" && cargo build --release -q -p tesseroxide-capi)
LIB=${CARGO_TARGET_DIR:-$ROOT/target}/release

PKG_CFLAGS=$(pkg-config --cflags lept 2>/dev/null || echo "-I/usr/include/leptonica")
PKG_LIBS=$(pkg-config --libs lept 2>/dev/null || echo "-L/opt/homebrew/lib -lleptonica")

# 1) Tesseract
TESS=""
if [ -n "${TESS_BUILD:-}" ]; then
  TESS="-I${TESS_SRC:?}/include -I$TESS_BUILD/include $TESS_BUILD/libtesseract.a"
  # what the static library needs: the C++ runtime and the optional libraries it was configured with
  has() { grep -Eq "^#define $1 (1|ON|TRUE)" "$TESS_BUILD/config_auto.h"; }
  has HAVE_LIBARCHIVE && TESS="$TESS $(pkg-config --libs libarchive)"
  has HAVE_LIBCURL && TESS="$TESS $(pkg-config --libs libcurl)"
  case "$(uname -s)" in
  Darwin) TESS="$TESS -lc++ -framework Accelerate" ;;
  *) TESS="$TESS -lstdc++ -lpthread -lm" ;;
  esac
elif pkg-config --exists tesseract 2>/dev/null; then
  TESS=$(pkg-config --cflags --libs tesseract)
fi
if [ -n "$TESS" ]; then
  for p in capi_ocr capi_osd; do
    $CC -O2 -o "$OUT/${p}_tesseract" "$HERE/$p.c" $TESS $PKG_CFLAGS $PKG_LIBS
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
