#!/bin/bash
# Compares the tesseroxide CLI with the Tesseract CLI using identical arguments.
#   scripts/cli_compare.sh <tesseroxide> <corpus directory (engNNN.png, turNNN.png)> [page image directory]
# 1. text (stdout) scenarios: "name: same/total", the first 3 differences are shown
# 2. output files (tsv/hocr/alto/page/pdf/box...) byte comparison; timestamps (PDF
#    /CreationDate, PAGE <Created>/<LastChange>) stripped out
# 3. formats: JPEG, TIFF (including multi-page; if tiffcp exists), PNM, BMP, GIF, WebP
# If no page image directory is given, the pytesseract test data (ref/pytess_src/.../tests/data) is searched for.
set -uo pipefail
T=${1:?tesseroxide binary}; DIR=${2:?corpus directory}
PAGES=${3:-$(cd "$(dirname "$0")/../../.." 2>/dev/null && pwd)/ref/pytess_src/pytesseract/tests/data}
TMP=$(mktemp -d); trap 'rm -rf "$TMP"' EXIT

run() {  # run <name> <dir> <glob> <args...>
  local name=$1 dir=$2 glob=$3; shift 3
  local same=0 n=0 shown=0
  for img in "$dir"/$glob; do
    [ -e "$img" ] || continue
    n=$((n+1))
    a=$("$T" "$img" stdout "$@" 2>/dev/null); b=$(tesseract "$img" stdout "$@" 2>/dev/null)
    if [ "$a" == "$b" ]; then same=$((same+1)); elif [ $shown -lt 3 ]; then
      shown=$((shown+1)); echo "   $(basename "$img"): [${a:0:200}] vs [${b:0:200}]"; fi
  done
  echo "$name: $same/$n"
}

norm() {  # strip timestamps
  LC_ALL=C sed -E -e 's#/CreationDate \(D:[^)]*\)##' -e 's#<(Created|LastChange)>[^<]*</(Created|LastChange)>##' "$1"
}

files() {  # files <name> <image> <config> <ext> <args...>
  local name=$1 img=$2 cfg=$3 ext=$4; shift 4
  "$T" "$img" "$TMP/r" "$@" "$cfg" >/dev/null 2>&1; tesseract "$img" "$TMP/t" "$@" "$cfg" >/dev/null 2>&1
  if [ ! -e "$TMP/r.$ext" ]; then echo "$name: tesseroxide produced no output"; return; fi
  if cmp -s <(norm "$TMP/r.$ext") <(norm "$TMP/t.$ext"); then echo "$name: SAME"; else
    echo "$name: DIFFERENT ($(diff <(norm "$TMP/r.$ext") <(norm "$TMP/t.$ext") | grep -c '^<') lines)"; fi
  rm -f "$TMP"/r.* "$TMP"/t.*
}

echo "== text (corpus lines)"
run "eng psm7 txt"            "$DIR" "eng*.png" -l eng --psm 7
run "tur psm7 txt"            "$DIR" "tur*.png" -l tur --psm 7
run "eng psm13 txt"           "$DIR" "eng*.png" -l eng --psm 13
run "eng psm6 txt"            "$DIR" "eng*.png" -l eng --psm 6
run "tur psm6 txt"            "$DIR" "tur*.png" -l tur --psm 6
run "eng psm8 txt"            "$DIR" "eng00*.png" -l eng --psm 8
run "eng+tur psm7 (tur set)"  "$DIR" "tur*.png" -l eng+tur --psm 7
run "tur+eng psm13 (eng set)" "$DIR" "eng*.png" -l tur+eng --psm 13
run "whitelist digits"        "$DIR" "eng*.png" -l eng --psm 7 -c tessedit_char_whitelist=0123456789
run "blacklist e"             "$DIR" "eng*.png" -l eng --psm 7 -c tessedit_char_blacklist=e
run "preserve spaces"         "$DIR" "eng*.png" -l eng --psm 7 -c preserve_interword_spaces=1
run "no invert"               "$DIR" "eng*.png" -l eng --psm 7 -c tessedit_do_invert=0
run "quiet config"            "$DIR" "eng*.png" -l eng --psm 7 quiet
run "tsv psm7 (stdout)"       "$DIR" "eng00*.png" -l eng --psm 7 tsv

if [ -d "$PAGES" ]; then
  echo "== text (page images, PSM 6; formats)"
  run "psm6 all formats"       "$PAGES" "test*.*" --psm 6
  run "psm6 eng jpg/tiff"      "$PAGES" "test.[jt]*" -l eng --psm 6
  if command -v tiffcp >/dev/null; then
    tiffcp "$PAGES/test.tiff" "$PAGES/test.tiff" "$TMP/multi.tiff" 2>/dev/null
    run "psm6 multi-page TIFF" "$TMP" "multi.tiff" --psm 6
  fi
  echo "== output files (bytes; timestamps excluded)"
  for img in "$PAGES/test.jpg" "$PAGES/test.tiff" "$DIR/eng001.png"; do
    b=$(basename "$img")
    for pair in "txt txt" "tsv tsv" "hocr hocr" "alto xml" "page page.xml" "pdf pdf" "makebox box" "lstmbox box" "wordstrbox box"; do
      set -- $pair
      files "$b psm6 $1" "$img" "$1" "$2" --psm 6
    done
  done
  files "eng001 psm7 tsv" "$DIR/eng001.png" tsv tsv --psm 7
  files "eng001 psm7 hocr" "$DIR/eng001.png" hocr hocr --psm 7
fi
