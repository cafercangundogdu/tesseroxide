#!/usr/bin/env bash
# Two tox builds (e.g. PGO and plain release) must produce byte-identical results.
#   scripts/pgo_verify.sh <tox A> <tox B> <pgo data dir> [extra image...]
# Runs both binaries over the PGO training data (lines fast/best eng/tur PSM 7/13 with TSV confidences,
# every page in PSM 3/6/11 with txt/tsv/hocr/alto/page/pdf/box outputs, OSD, eng+tur, multi-page batch)
# and any extra images (PSM 3, all renderers), and compares stdout, stderr, exit code and every output file
# (PDF /CreationDate and PAGE timestamps stripped).
set -uo pipefail
export LC_ALL=C
A=${1:?tox A}
B=${2:?tox B}
D=$(cd "${3:?data dir}" && pwd)
shift 3
FAST=$D/tessdata/fast
BEST=$D/tessdata/best
P=$D/pages
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
norm() { LC_ALL=C sed -E -e 's#/CreationDate \(D:[^)]*\)##' -e 's#<(Created|LastChange)>[^<]*</(Created|LastChange)>##' "$1"; }
n=0
bad=0

# case <name> <args...> (input first; "@out" is replaced with the output base)
case_() {
  local name=$1
  shift
  local side bin
  for side in a b; do
    [ $side = a ] && bin=$A || bin=$B
    mkdir -p "$TMP/$side/$name"
    local args=() x
    for x in "$@"; do [ "$x" = @out ] && args+=("$TMP/$side/$name/o") || args+=("$x"); done
    "$bin" "${args[@]}" >"$TMP/$side/$name/stdout" 2>"$TMP/$side/$name/stderr"
    echo $? >"$TMP/$side/$name/exit"
  done
  n=$((n + 1))
  local f ok=1
  for f in "$TMP/a/$name"/*; do
    local g
    g=$TMP/b/$name/$(basename "$f")
    # stderr may contain the output path (a/ vs b/)
    if [ ! -e "$g" ] || ! cmp -s <(norm "$f" | sed "s#$TMP/a/#X/#g") <(norm "$g" | sed "s#$TMP/b/#X/#g"); then
      ok=0
      echo "DIFF $name: $(basename "$f")"
    fi
  done
  [ $ok = 1 ] || bad=$((bad + 1))
}

ls "$D"/lines/*.png >"$TMP/lines.lst"
for kind in fast best; do
  td=$D/tessdata/$kind
  case_ "lines-$kind-eng7" "$TMP/lines.lst" stdout --tessdata-dir "$td" -l eng --psm 7 tsv
  case_ "lines-$kind-tur7" "$TMP/lines.lst" stdout --tessdata-dir "$td" -l tur --psm 7 tsv
  case_ "lines-$kind-eng13" "$TMP/lines.lst" stdout --tessdata-dir "$td" -l eng --psm 13 tsv
done
for img in "$P"/*.png "$P"/*.jpg "$P"/*.tif "$P"/*.jp2 "$@"; do
  b=$(basename "$img")
  case_ "p3-$b" "$img" @out --tessdata-dir "$FAST" -l eng --psm 3 txt tsv hocr alto page pdf makebox lstmbox wordstrbox
  case_ "p6-$b" "$img" stdout --tessdata-dir "$FAST" -l eng --psm 6 tsv
  case_ "p11-$b" "$img" stdout --tessdata-dir "$FAST" -l eng --psm 11 tsv
done
case_ best-page "$P/eurotext_gray.png" stdout --tessdata-dir "$BEST" -l eng --psm 3 tsv
case_ engtur "$P/eurotext_300dpi.png" stdout --tessdata-dir "$FAST" -l eng+tur --psm 3 tsv
case_ osd0 "$P/phototest_rot90.png" stdout --tessdata-dir "$FAST" --psm 0
case_ osd1 "$P/eurotext_rot90.png" stdout --tessdata-dir "$FAST" -l eng --psm 1 tsv
case_ batch "$P/multi.tif" @out --tessdata-dir "$FAST" -l eng --psm 3 --jobs 3 txt hocr pdf
echo "pgo_verify: $((n - bad))/$n identical"
[ $bad = 0 ]
