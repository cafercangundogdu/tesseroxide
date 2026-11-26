#!/usr/bin/env bash
# Downloads publicly available datasets for the real-data benchmark (roadmap 6.1).
#
#   scripts/fetch_realdata.sh [target_dir]     # default: $REF/qa/realdata
#
#   funsd/      FUNSD (scanned forms; word/line boxes + text), ~16 MB; publicly available
#               (non-commercial research licence), https://guillaumejaume.github.io/FUNSD/
#   tess-test/  tesseract-ocr/test repository (testing/*.tif|png + .txt/.box accuracy data)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
find_ref() {
  local d="$ROOT"
  while [ "$d" != "/" ]; do
    [ -d "$d/ref/bin" ] && {
      echo "$d/ref"
      return
    }
    d="$(dirname "$d")"
  done
}
REF="${REF:-$(find_ref)}"
OUT="${1:-$REF/qa/realdata}"
mkdir -p "$OUT"
cd "$OUT"
if [ ! -d funsd/dataset ]; then
  curl -fsSL -o funsd.zip https://guillaumejaume.github.io/FUNSD/dataset.zip
  mkdir -p funsd && unzip -q -o funsd.zip -d funsd && rm funsd.zip
fi
if [ ! -d tess-test ]; then
  curl -fsSL -o tt.tar.gz https://codeload.github.com/tesseract-ocr/test/tar.gz/refs/heads/main
  mkdir -p tess-test && tar xzf tt.tar.gz -C tess-test --strip-components 1 && rm tt.tar.gz
fi
du -sh "$OUT"/*
