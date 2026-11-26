#!/usr/bin/env bash
# PSM 7 crop boxes: Tesseract (built on this platform) vs tesseroxide (`ocr`, BOX=1, tight crop).
# Tesseract side: a copy of linerec.cpp that records the box after GetRectImage + docker/cropbox.cpp,
# linked BEFORE libtesseract.a (linerec.o from the archive is never pulled in).
#
# Usage: docker/cropbox.sh <image...>
# Env: TESS_SRC TESS_BUILD (same as ref_suite.sh), BIN (location of the cropbox tool), TD (tessdata root),
#        R (tesseroxide release directory), LANG_ (eng), PSM (7), OUT (result directory)
# Output: $OUT/crop_tess.txt, $OUT/crop_rust.txt; last line "crop boxes identical: a/n".
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
: "${TESS_SRC:?}" "${TESS_BUILD:?}" "${BIN:?}" "${TD:?}" "${R:?}" "${OUT:?}"
L=${LANG_:-eng}
PSM=${PSM:-7}
mkdir -p "$BIN" "$OUT"
if [ ! -x "$BIN/cropbox" ] || [ "$HERE/cropbox.cpp" -nt "$BIN/cropbox" ]; then
  W=$(mktemp -d)
  pat='ImageData *im_data = GetRectImage(word_box, block, kImagePadding, &word_box);'
  grep -qF "$pat" "$TESS_SRC/src/ccmain/linerec.cpp" || {
    echo "ERROR: no GetRectImage line in linerec.cpp"
    exit 1
  }
  perl -pe 's|(\Q'"$pat"'\E)|$1\n  if (im_data) { extern std::vector<int> g_tesseroxide_crops; g_tesseroxide_crops.insert(g_tesseroxide_crops.end(), {word_box.left(), word_box.bottom(), word_box.right(), word_box.top()}); }|' \
    "$TESS_SRC/src/ccmain/linerec.cpp" >"$W/linerec_crop.cpp"
  INC=(-I"$TESS_BUILD" -I"$TESS_BUILD/include" -I"$TESS_SRC/include" -I"$TESS_SRC/src/ccmain")
  for d in api arch ccstruct ccutil classify cutil dict lstm textord viewer wordrec; do INC+=(-I"$TESS_SRC/src/$d"); done
  LEPT_CFLAGS=$(pkg-config --cflags lept)
  LEPT_PARENT=$(echo "$LEPT_CFLAGS" | tr ' ' '\n' | sed -n 's|^-I\(.*\)/leptonica/*$|-I\1|p' | head -1)
  DEPS=""
  for pc in lept:-lleptonica libarchive:-larchive libcurl:-lcurl libtiff-4:-ltiff; do
    DEPS="$DEPS $(pkg-config --libs "${pc%%:*}" 2>/dev/null || echo "${pc#*:}")"
  done
  EXTRA=""
  [ "$(uname -s)" = Darwin ] && EXTRA="-framework Accelerate -L/opt/homebrew/opt/libarchive/lib"
  # shellcheck disable=SC2086
  ${CXX:-c++} -std=c++20 -O2 -DHAVE_CONFIG_H -DNDEBUG -Wno-deprecated-declarations -include vector "${INC[@]}" \
    $LEPT_CFLAGS $LEPT_PARENT "$HERE/cropbox.cpp" "$W/linerec_crop.cpp" "$TESS_BUILD/libtesseract.a" \
    $DEPS $EXTRA -lpthread -lm -o "$BIN/cropbox"
  rm -rf "$W"
fi
"$BIN/cropbox" "$TD/fast" "$L" "$PSM" "$@" >"$OUT/crop_tess.txt" 2>/dev/null
BOX=1 REPS=1 "$R/ocr" "$TD/fast/$L.traineddata" "$@" 2>/dev/null | awk -F'\t' '{print $1 "\t" $3}' >"$OUT/crop_rust.txt"
paste "$OUT/crop_tess.txt" "$OUT/crop_rust.txt" | awk -F'\t' '{ if ($2 == $4) s++; else print "   DIFF " $1 ": tesseract=" $2 " tesseroxide=" $4 } END { print "crop boxes identical: " s+0 "/" NR }'
