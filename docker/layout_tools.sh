#!/usr/bin/env bash
# Compiles the ref/layout intermediate-stage dump tools (dump, lf, tf, ifp, para, sw) against this
# platform's libtesseract.a: to narrow down page layout differences stage by stage (same tools as
# ref/layout/cmp*.sh).
# Usage: docker/layout_tools.sh <output_dir> [source.cpp ...]     (environment: REF TESS_SRC TESS_BUILD CXX)
set -euo pipefail
O=${1:?output directory}; shift
REF=${REF:-/ref}; TESS_SRC=${TESS_SRC:-/opt/tesseract}; TESS_BUILD=${TESS_BUILD:-/opt/tess-build}
mkdir -p "$O"
INC=(-I"$TESS_BUILD" -I"$TESS_BUILD/include" -I"$TESS_SRC/include" -I"$TESS_SRC/include/tesseract")
for d in api arch ccmain ccstruct ccutil classify cutil dict lstm textord viewer wordrec; do INC+=(-I"$TESS_SRC/src/$d"); done
DEPS=""; for pc in lept libarchive libcurl libtiff-4; do DEPS="$DEPS $(pkg-config --libs $pc 2>/dev/null || true)"; done
for f in "${@:-dump.cpp lf.cpp tf.cpp ifp.cpp para.cpp sw.cpp}"; do
  for g in $f; do
    n=$(basename "$g" .cpp)
    # shellcheck disable=SC2046,SC2086
    ${CXX:-g++} -std=c++20 -O2 -DHAVE_CONFIG_H -DNDEBUG -Wno-deprecated-declarations "${INC[@]}" $(pkg-config --cflags lept) \
      "$REF/layout/$g" "$TESS_BUILD/libtesseract.a" $DEPS -lpthread -lm -o "$O/$n" && echo "ok $n"
  done
done
