#!/usr/bin/env bash
# Builds Leptonica and Tesseract from source with the DEFAULT flags (cmake Release), the way a
# distribution/user would. The Docker image and the CI reference jobs share this script.
#
# Usage: docker/build_tesseract.sh <root_dir>
#   <root>/tesseract    Tesseract source (TESS_SRC)
#   <root>/tess-build   cmake build directory: libtesseract.a, config_auto.h (TESS_BUILD)
#   $LEPT_PREFIX       Leptonica installation (default <root>/lept; /usr/local in Docker)
# Environment: LEPT_VERSION (1.87.0) TESS_VERSION (5.5.4) JOBS (4) LEPT_PREFIX
#        LEPT_CMAKE_EXTRA / TESS_CMAKE_EXTRA (extra cmake arguments; e.g. -G "MSYS Makefiles" on Windows)
# The build flags (fp-contract, -march) are DELIBERATELY left untouched: tesseroxide mimics these defaults.
set -euo pipefail
ROOT=${1:?usage: build_tesseract.sh <root_dir>}
mkdir -p "$ROOT"
ROOT=$(cd "$ROOT" && pwd)
LEPT_VERSION=${LEPT_VERSION:-1.87.0}
TESS_VERSION=${TESS_VERSION:-5.5.4}
JOBS=${JOBS:-4}
LEPT_PREFIX=${LEPT_PREFIX:-$ROOT/lept}
cd "$ROOT"

# OpenJPEG (optional: if OPJ_VERSION is set; Leptonica's JPEG 2000 reader). Built the way a Linux
# distribution packages it: Debian/Ubuntu debhelper invokes cmake with CMAKE_BUILD_TYPE=None and the
# dpkg-buildflags CFLAGS (-g -O2 + hardening). OpenJPEG's `-ffast-math` is added only in the Release
# configuration and only with GCC -> it is ABSENT from the distribution package; GCC's default
# -ffp-contract=fast applies. (Homebrew: AppleClang + Release; CMAKE_COMPILER_IS_GNUCC false there too.)
if [ -n "${OPJ_VERSION:-}" ] && ! ls "$LEPT_PREFIX"/lib*/pkgconfig/libopenjp2.pc >/dev/null 2>&1; then
  echo "### OpenJPEG $OPJ_VERSION -> $LEPT_PREFIX (distribution flags)"
  [ -d "openjpeg-$OPJ_VERSION" ] || curl -fsSL --retry 3 \
    "https://github.com/uclouvain/openjpeg/archive/refs/tags/v$OPJ_VERSION.tar.gz" | tar -xz
  OPJ_CFLAGS=$(dpkg-buildflags --get CFLAGS 2>/dev/null || echo "-g -O2")
  opj() {
    rm -rf opj-build
    cmake -S "openjpeg-$OPJ_VERSION" -B opj-build -DCMAKE_BUILD_TYPE=None -DCMAKE_C_FLAGS="$1" \
      -DBUILD_CODEC=OFF -DBUILD_SHARED_LIBS=ON -DCMAKE_INSTALL_PREFIX="$LEPT_PREFIX" >/dev/null
    cmake --build opj-build -j "$JOBS"
  }
  # Ubuntu uses -flto=auto; under Rosetta, when GCC's lto1 crashes, it is built without LTO (the
  # expression-level contraction rule is identical; only cross-module inlining is lost).
  echo "OpenJPEG CFLAGS: $OPJ_CFLAGS"
  opj "$OPJ_CFLAGS" || {
    OPJ_CFLAGS=$(echo "$OPJ_CFLAGS" | sed -E 's/-flto=[a-z0-9]+|-ffat-lto-objects//g')
    echo "rebuild without LTO: $OPJ_CFLAGS"
    opj "$OPJ_CFLAGS"
  }
  cmake --install opj-build
  rm -rf opj-build
fi

lept_pc() { ls "$LEPT_PREFIX"/lib*/pkgconfig/lept.pc 2>/dev/null | head -1; }
if [ -z "$(lept_pc)" ]; then
  echo "### Leptonica $LEPT_VERSION -> $LEPT_PREFIX"
  [ -d "leptonica-$LEPT_VERSION" ] || curl -fsSL --retry 3 \
    "https://github.com/DanBloomberg/leptonica/releases/download/$LEPT_VERSION/leptonica-$LEPT_VERSION.tar.gz" | tar -xz
  # shellcheck disable=SC2086
  cmake -S "leptonica-$LEPT_VERSION" -B lept-build -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON \
    -DSW_BUILD=OFF -DCMAKE_INSTALL_PREFIX="$LEPT_PREFIX" -DCMAKE_PREFIX_PATH="$LEPT_PREFIX" ${LEPT_CMAKE_EXTRA:-}
  cmake --build lept-build -j "$JOBS"
  cmake --install lept-build
  rm -rf lept-build
fi
PC_DIR=$(dirname "$(lept_pc)")
export PKG_CONFIG_PATH="$PC_DIR${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"

echo "### Tesseract $TESS_VERSION -> $ROOT/tess-build"
[ -d tesseract/src/lstm ] || git clone -q --depth 1 --branch "$TESS_VERSION" https://github.com/tesseract-ocr/tesseract.git tesseract
# same options as macOS ref/build: training tools, graphics and OpenMP off (does not affect numerics)
# shellcheck disable=SC2086
cmake -S tesseract -B tess-build -DCMAKE_BUILD_TYPE=Release -DBUILD_TRAINING_TOOLS=OFF -DGRAPHICS_DISABLED=ON \
  -DOPENMP_BUILD=OFF -DENABLE_CCACHE=OFF -DCMAKE_EXPORT_COMPILE_COMMANDS=ON -DCMAKE_PREFIX_PATH="$LEPT_PREFIX" \
  ${TESS_CMAKE_EXTRA:-} >tess-build.cmake.log 2>&1 || {
  tail -40 tess-build.cmake.log
  exit 1
}
grep -E "HAVE_(AVX|AVX2|AVX512F|FMA|SSE4_1|NEON)|MARCH_NATIVE|FAST_FLOAT|compiler identification" tess-build.cmake.log || true
cmake --build tess-build -j "$JOBS" --target libtesseract tesseract >tess-build.make.log 2>&1 || {
  tail -40 tess-build.make.log
  exit 1
}
# On WIN32 the library is named tesseract<major><minor> (CMakeLists.txt OUTPUT_NAME, e.g. libtesseract55.a with
# MinGW, in 5.5.3 as in 5.5.4); the harness and ref_suite.sh link "$TESS_BUILD/libtesseract.a" -> copy it there.
if [ ! -f tess-build/libtesseract.a ]; then
  lib=$(find tess-build -maxdepth 2 -name 'libtesseract*.a' ! -name '*.dll.a' | head -1)
  [ -n "$lib" ] || {
    echo "no static libtesseract*.a in tess-build:"
    find tess-build -maxdepth 2 -name '*tesseract*' | head
    tail -20 tess-build.make.log
    exit 1
  }
  cp "$lib" tess-build/libtesseract.a
  echo "$lib -> tess-build/libtesseract.a"
fi
ls -l tess-build/libtesseract.a
echo "PKG_CONFIG_PATH=$PKG_CONFIG_PATH"
