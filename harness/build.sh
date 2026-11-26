#!/usr/bin/env bash
# Builds the reference C++ tools (dump2, beam, bench, tessocr) against the Tesseract internal API.
#
# Usage: harness/build.sh [output_dir]
# Environment variables (all optional):
#   TESS_SRC   Tesseract 5.5.x source tree            (default: <repo>/../ref/tesseract)
#   TESS_BUILD cmake build directory (libtesseract.a, config_auto.h, include/tesseract/version.h)
#                                                      (default: <repo>/../ref/build)
#   BIN        output dir (1st argument also works)   (default: <repo>/../ref/bin)
#   CXX        compiler                                (default: clang++, otherwise g++)
#   EXTRA_LIBS extra linker flags
#
# Note: libtesseract.a is static, so its dependencies (leptonica, libarchive, libcurl, tiff...)
# are linked explicitly. Leptonica is found via pkg-config (Homebrew: /opt/homebrew, Linux: /usr).
# Reference dumps must come from *this* Tesseract build; bench/tessocr also link against the same
# static library instead of the system libtesseract.dylib.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/.." && pwd)
# Default REF: the first ../ref/ found next to the repository or one of its parent directories.
default_ref() {
  local d=$REPO
  while [ "$d" != "/" ]; do
    [ -d "$d/../ref/tesseract" ] && {
      (cd "$d/../ref" && pwd)
      return
    }
    d=$(dirname "$d")
  done
  echo "$REPO/../ref"
}
REF=${REF:-$(default_ref)}
TESS_SRC=${TESS_SRC:-$REF/tesseract}
TESS_BUILD=${TESS_BUILD:-$REF/build}
BIN=${1:-${BIN:-$REF/bin}}
CXX=${CXX:-$(command -v clang++ || command -v g++)}
mkdir -p "$BIN"

[ -f "$TESS_BUILD/libtesseract.a" ] || {
  echo "ERROR: $TESS_BUILD/libtesseract.a missing (set TESS_BUILD)"
  exit 1
}
[ -d "$TESS_SRC/src/lstm" ] || {
  echo "ERROR: $TESS_SRC/src/lstm missing (set TESS_SRC)"
  exit 1
}

INC=(-I"$TESS_BUILD" -I"$TESS_BUILD/include" -I"$TESS_SRC/include")
for d in api arch ccmain ccstruct ccutil classify cutil dict lstm textord viewer wordrec; do
  INC+=(-I"$TESS_SRC/src/$d")
done

# Leptonica
if pkg-config --exists lept 2>/dev/null; then
  LEPT_CFLAGS=$(pkg-config --cflags lept)
  LEPT_LIBS=$(pkg-config --libs lept)
else
  P=$([ -d /opt/homebrew ] && echo /opt/homebrew || echo /usr/local)
  LEPT_CFLAGS="-I$P/include/leptonica"
  LEPT_LIBS="-L$P/lib -lleptonica"
fi
# The parent dir is also added for the <leptonica/allheaders.h> form.
LEPT_PARENT=$(echo "$LEPT_CFLAGS" | tr ' ' '\n' | sed -n 's|^-I\(.*\)/leptonica/*$|-I\1|p' | head -1)

# External dependencies of libtesseract.a: selected from config_auto.h.
DEPS=()
has() { grep -Eq "^#define $1 (1|ON|TRUE)" "$TESS_BUILD/config_auto.h" 2>/dev/null; }
has HAVE_LIBARCHIVE && DEPS+=($(pkg-config --libs libarchive 2>/dev/null || echo -larchive))
has HAVE_LIBCURL && DEPS+=($(pkg-config --libs libcurl 2>/dev/null || echo -lcurl))
has HAVE_TIFFIO_H && DEPS+=($(pkg-config --libs libtiff-4 2>/dev/null || echo -ltiff))
case "$(uname -s)" in
Darwin) grep -q "HAVE_FRAMEWORK_ACCELERATE" "$TESS_BUILD/config_auto.h" && DEPS+=(-framework Accelerate) || true ;;
# Windows: libtesseract links Ws2_32 privately (CMakeLists.txt), so a static consumer must add it
MINGW* | MSYS* | CYGWIN*) DEPS+=(-lws2_32 -lpthread -lm) ;;
*) DEPS+=(-lpthread -lm) ;;
esac
# For a libtesseract built with OpenMP
grep -q "^OPENMP_BUILD:BOOL=ON" "$TESS_BUILD/CMakeCache.txt" 2>/dev/null && DEPS+=(-fopenmp)

CXXFLAGS=(-std=c++20 -O2 -DHAVE_CONFIG_H -DNDEBUG -Wno-deprecated-declarations)
echo "CXX=$CXX  BIN=$BIN"
echo "TESS_SRC=$TESS_SRC  TESS_BUILD=$TESS_BUILD"
for t in dump2 beam bench tessocr; do
  echo "  compiling: $t"
  # shellcheck disable=SC2086
  "$CXX" "${CXXFLAGS[@]}" "${INC[@]}" $LEPT_CFLAGS $LEPT_PARENT "$HERE/$t.cpp" \
    "$TESS_BUILD/libtesseract.a" $LEPT_LIBS ${DEPS[@]+"${DEPS[@]}"} ${EXTRA_LIBS:-} -o "$BIN/$t"
done
echo "done: $(ls "$BIN" | tr '\n' ' ')"
