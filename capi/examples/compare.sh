#!/bin/bash
# Compares the same C program's libtesseract and libtesseroxide_c builds over a set of images.
#   capi/examples/compare.sh LANG PSM IMAGE...     (build.sh first)
# Counts text equality for both modes (Pix* = SetImage2, --raw = SetImage).
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
BIN=${BIN:-$ROOT/target/capi-example}
LANG_=$1; PSM=$2; shift 2
TMP=$(mktemp -d)
for mode in "" "--raw"; do
  "$BIN/capi_ocr_tesseract" $mode --psm "$PSM" "$LANG_" "$@" > "$TMP/t.txt" 2>/dev/null
  "$BIN/capi_ocr_tesseroxide" $mode --psm "$PSM" "$LANG_" "$@" > "$TMP/r.txt" 2>/dev/null
  n=$(wc -l < "$TMP/t.txt" | tr -d ' ')
  same=$(paste -d '\n' "$TMP/t.txt" "$TMP/r.txt" | awk 'NR%2{a=$0;next} a==$0{s++} END{print s+0}')
  echo "mode=${mode:-pix} psm=$PSM lang=$LANG_: $same/$n same text"
  diff "$TMP/t.txt" "$TMP/r.txt" | head -10
done
rm -rf "$TMP"
