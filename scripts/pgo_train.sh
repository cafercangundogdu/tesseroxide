#!/usr/bin/env bash
# PGO training workload: runs an (instrumented) tox binary over a representative mix of what the CLI does
# in real use. Data: scripts/pgo_data.sh <dir>.
#   scripts/pgo_train.sh <tox> <data dir>
# Mix (roughly the time split of real use): line recognition fast+best eng/tur (PSM 7 and 13, image lists),
# PSM 3 pages in every input format (PNG 1/8/24 bpp, JPEG gray/color, TIFF G4/LZW/multi-page, JPEG 2000)
# with every renderer (txt, hOCR, TSV, PDF, ALTO, PAGE, box), PSM 6/11, OSD (PSM 0 and 1), multi-language
# eng+tur, a best-model page and the page-parallel batch path (--jobs 2). Fails if any run fails.
set -euo pipefail
T=${1:?usage: pgo_train.sh <tox> <data dir>}
D=$(cd "${2:?data dir}" && pwd)
FAST=$D/tessdata/fast; BEST=$D/tessdata/best; P=$D/pages
OUT=$(mktemp -d); trap 'rm -rf "$OUT"' EXIT
REP=${PGO_REPEAT:-4}

ocr() { "$T" "$@" > /dev/null 2>> "$OUT/stderr.log"; }

# --- lines (image lists: one process, many lines; weight with REP copies)
: > "$OUT/eng.lst"; : > "$OUT/tur.lst"
for _ in $(seq "$REP"); do
  ls "$D"/lines/eng*.png "$D"/lines/hard*.png "$D"/lines/sc*.png >> "$OUT/eng.lst"
  ls "$D"/lines/tur*.png >> "$OUT/tur.lst"
done
for td in "$FAST" "$BEST"; do
  ocr "$OUT/eng.lst" stdout --tessdata-dir "$td" -l eng --psm 7
  ocr "$OUT/tur.lst" stdout --tessdata-dir "$td" -l tur --psm 7
  ocr "$OUT/eng.lst" stdout --tessdata-dir "$td" -l eng --psm 13
done
ocr "$OUT/eng.lst" stdout --tessdata-dir "$FAST" -l eng --psm 7 tsv
ocr "$OUT/tur.lst" stdout --tessdata-dir "$FAST" -l tur+eng --psm 7

# --- pages: every format, PSM 3, all renderers
for img in "$P"/*.png "$P"/*.jpg "$P"/*.tif "$P"/*.jp2; do
  case $img in *_rot90.png) continue;; esac
  ocr "$img" "$OUT/page" --tessdata-dir "$FAST" -l eng --psm 3 txt hocr tsv pdf alto page makebox
done
ocr "$P/eurotext_gray.png" stdout --tessdata-dir "$FAST" -l eng --psm 6
ocr "$P/phototest_300dpi.png" stdout --tessdata-dir "$FAST" -l eng --psm 11 tsv
ocr "$P/eurotext_300dpi.png" stdout --tessdata-dir "$FAST" -l eng+tur --psm 3
ocr "$P/phototest_gray.png" stdout --tessdata-dir "$BEST" -l eng --psm 3

# --- OSD (PSM 0 only, PSM 1 with recognition)
ocr "$P/phototest_rot90.png" stdout --tessdata-dir "$FAST" --psm 0
ocr "$P/eurotext_rot90.png" stdout --tessdata-dir "$FAST" -l eng --psm 1

# --- multi-page batch (page-parallel path) + image list of pages
ocr "$P/multi.tif" "$OUT/multi" --tessdata-dir "$FAST" -l eng --psm 3 --jobs 2 txt pdf
ls "$P"/phototest.png "$P"/eurotext.jpg "$P"/phototest_color.png > "$OUT/pages.lst"
ocr "$OUT/pages.lst" stdout --tessdata-dir "$FAST" -l eng --psm 3

echo "pgo_train: ok ($(wc -l < "$OUT/stderr.log") stderr lines)"
