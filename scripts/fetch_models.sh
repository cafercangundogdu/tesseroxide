#!/usr/bin/env bash
# Downloads the tessdata_fast (int8) and tessdata_best (float) eng/tur models.
# Usage: scripts/fetch_models.sh [dest_dir]   (default: ../ref/tessdata)
#   -> <dest>/fast/{eng,tur}.traineddata, <dest>/best/{eng,tur}.traineddata
# env: LANGS="eng tur"  (languages to download)
set -euo pipefail
HERE=$(cd "$(dirname "$0")/.." && pwd)
DEST=${1:-$HERE/../ref/tessdata}
LANGS=${LANGS:-eng tur}
BASE=https://raw.githubusercontent.com/tesseract-ocr
for m in fast best; do
  mkdir -p "$DEST/$m"
  for L in $LANGS; do
    f="$DEST/$m/$L.traineddata"
    if [ -s "$f" ]; then
      echo "present: $f"
      continue
    fi
    echo "downloading: tessdata_$m/$L.traineddata"
    curl -fsSL --retry 3 -o "$f.tmp" "$BASE/tessdata_$m/main/$L.traineddata"
    mv "$f.tmp" "$f"
  done
done
ls -l "$DEST"/fast "$DEST"/best
# Are the system (Homebrew / distro) models identical to tessdata_fast?
for SYS in /opt/homebrew/share/tessdata /usr/local/share/tessdata /usr/share/tesseract-ocr/5/tessdata /usr/share/tessdata; do
  [ -d "$SYS" ] || continue
  for L in $LANGS; do
    [ -e "$SYS/$L.traineddata" ] || continue
    if cmp -s "$SYS/$L.traineddata" "$DEST/fast/$L.traineddata"; then
      r="SAME as tessdata_fast"
    elif cmp -s "$SYS/$L.traineddata" "$DEST/best/$L.traineddata"; then
      r="SAME as tessdata_best"
    else r="DIFFERENT (neither fast nor best)"; fi
    echo "$SYS/$L.traineddata: $r"
  done
done
