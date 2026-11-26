#!/usr/bin/env bash
# Narrows the GCC ↔ clang floating-point contraction difference down to the SOURCE FILE (runs in a docker container).
# Idea: libtesseract.a is compiled with GCC; the candidate .cpp files compiled with clang (-ffp-contract=on, the same
# rule as macOS) are linked into the ref/layout/dump tool BEFORE the archive. Which set of files, when compiled with
# clang, makes the dump identical to tesseroxide (= macOS Tesseract) is found by binary search.
#
# Usage: docker/fpbisect.sh <mode> <psm> <image> [candidate .cpp list (relative to TESS_SRC)]
# Env: TESSDATA/TD (tessdata), PAGEDUMP, OUT (working directory; default /tmp/fpbisect)
set -uo pipefail
MODE=$1
PSM=$2
IMG=$3
shift 3
TESS_SRC=${TESS_SRC:-/opt/tesseract}
TESS_BUILD=${TESS_BUILD:-/opt/tess-build}
W=${OUT:-/tmp/fpbisect}
mkdir -p "$W/obj"
command -v clang++ >/dev/null || { apt-get update -qq >/dev/null && apt-get install -y -qq clang >/dev/null; }
CANDS=("$@")
[ ${#CANDS[@]} -gt 0 ] || mapfile -t CANDS < <(cd "$TESS_SRC" && ls src/textord/*.cpp src/ccstruct/*.cpp src/ccmain/*.cpp src/ccutil/*.cpp)
# compile commands (compile_commands.json) g++ -> clang++
for s in "${CANDS[@]}"; do
  o="$W/obj/$(echo "$s" | tr / _).o"
  [ -s "$o" ] && continue
  cmd=$(
    python3 - "$s" <<'PY'
import json, sys
for e in json.load(open('/opt/tess-build/compile_commands.json')):
    if e['file'].endswith(sys.argv[1]):
        print(e['command']); break
PY
  )
  [ -n "$cmd" ] || continue
  cmd=$(echo "$cmd" | sed -E "s#^[^ ]*(g\+\+|c\+\+)#clang++#; s# -o [^ ]+# -o $o#; s#-include [^ ]*cmake_pch.hxx##g; s#-Winvalid-pch##g")
  (cd "$TESS_BUILD" && eval "$cmd" 2>/dev/null) || rm -f "$o"
done
mapfile -t OBJS < <(ls "$W"/obj/*.o)
echo "clang objects: ${#OBJS[@]}"
INC=(-I"$TESS_BUILD" -I"$TESS_BUILD/include" -I"$TESS_SRC/include" -I"$TESS_SRC/include/tesseract")
for d in api arch ccmain ccstruct ccutil classify cutil dict lstm textord viewer wordrec; do INC+=(-I"$TESS_SRC/src/$d"); done
DEPS=""
for pc in lept libarchive libcurl libtiff-4; do DEPS="$DEPS $(pkg-config --libs $pc 2>/dev/null || true)"; done
[ -s "$W/dump.o" ] || g++ -std=c++20 -O2 -DHAVE_CONFIG_H -DNDEBUG -w "${INC[@]}" $(pkg-config --cflags lept) -c /ref/layout/dump.cpp -o "$W/dump.o"
PSM=$PSM "${PAGEDUMP:-/cargo-target/release/examples/pagedump}" "$MODE" "$IMG" >"$W/want.txt" 2>/dev/null
try() { # try <objects...>: is the dump identical to tesseroxide? (0 = identical)
  # shellcheck disable=SC2086
  g++ "$W/dump.o" "$@" "$TESS_BUILD/libtesseract.a" $DEPS -lpthread -lm -o "$W/dump_try" 2>"$W/link.err" || {
    echo "  link error"
    tail -3 "$W/link.err"
    return 2
  }
  "$W/dump_try" "$MODE" "$IMG" "$PSM" >"$W/got.txt" 2>/dev/null
  cmp -s "$W/got.txt" "$W/want.txt"
}
try
echo "GCC only: $([ $? = 0 ] && echo SAME || echo DIFFERENT)"
try "${OBJS[@]}"
r=$?
echo "all candidates clang: $([ $r = 0 ] && echo SAME || echo DIFFERENT)"
[ $r = 0 ] || {
  echo "candidates are not equal with clang either"
  exit 1
}
# smallest sufficient set (binary search; starts with the single-file assumption, grows the set if needed)
set_=("${OBJS[@]}")
while [ ${#set_[@]} -gt 1 ]; do
  half=$((${#set_[@]} / 2))
  a=("${set_[@]:0:half}")
  b=("${set_[@]:half}")
  if try "${a[@]}"; then set_=("${a[@]}"); elif try "${b[@]}"; then set_=("${b[@]}"); else
    echo "difference spread over multiple files: ${#set_[@]} files"
    break
  fi
done
echo "RESULT: ${set_[*]##*/}"
