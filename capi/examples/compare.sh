#!/bin/bash
# Compares the same C program's libtesseract and libtesseroxide_c builds over a set of images.
#   capi/examples/compare.sh LANG PSM IMAGE...     (build.sh first)
# Counts the images with identical text, words, boxes and confidences (`capi_ocr --words`) for both modes
# (Pix* = SetImage2, --raw = SetImage). `osd 0` compares orientation and script detection (`capi_osd`) instead.
# Exit status 0 only if both programs succeeded and every image gave identical output.
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
BIN=${BIN:-$ROOT/target/capi-example}
[ $# -ge 3 ] || {
  echo "usage: $0 LANG PSM IMAGE..." >&2
  exit 2
}
LANG_=$1
PSM=$2
shift 2
N=$#
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
FAIL=0

compare() { # compare <label> <program> <args...>
  local label=$1 prog=$2 lib same
  shift 2
  for lib in tesseract tesseroxide; do
    "$BIN/${prog}_$lib" "$@" >"$TMP/$lib.txt" 2>"$TMP/$lib.err" || {
      echo "ERROR: ${prog}_$lib exited with status $?"
      tail -5 "$TMP/$lib.err"
      FAIL=1
    }
    # one line per image: the (indented) word lines are appended to the line with the text
    awk '/^  / { printf " |%s", $0; next } { printf "%s%s", (NR > 1 ? "\n" : ""), $0 } END { if (NR) print "" }' \
      "$TMP/$lib.txt" >"$TMP/$lib.img"
  done
  same=$(paste -d '\n' "$TMP/tesseract.img" "$TMP/tesseroxide.img" | awk 'NR%2{a=$0;next} a==$0{s++} END{print s+0}')
  echo "$label: $same/$N identical"
  [ "$same" = "$N" ] || {
    diff "$TMP/tesseract.txt" "$TMP/tesseroxide.txt" | head -10
    FAIL=1
  }
}

if [ "$PSM" = 0 ]; then
  compare "osd" capi_osd "${TESSDATA_PREFIX:-}" "$@"
else
  compare "mode=pix psm=$PSM lang=$LANG_" capi_ocr --words --psm "$PSM" "$LANG_" "$@"
  compare "mode=raw psm=$PSM lang=$LANG_" capi_ocr --raw --words --psm "$PSM" "$LANG_" "$@"
fi
exit $FAIL
