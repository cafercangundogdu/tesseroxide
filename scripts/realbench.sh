#!/usr/bin/env bash
# Real-data benchmark (roadmap 6.1): tesseroxide ↔ Tesseract, line crops from real scanned documents.
#
#   scripts/realbench.sh [line|page] [set...]     # default: line funsd_test tess
#
# Sets ($RD/crops/<set>, generated if missing):
#   funsd_test   FUNSD test (50 forms; line boxes and GT from the dataset)            -> CER computed
#   funsd_train  FUNSD train (149 forms)                                              -> CER computed
#   tess         tesseract-ocr/test/testing pages; line boxes from Tesseract --psm 3, no GT
# Per set:
#   tesseroxide:    examples/realbench line (default Options = PSM 7 crop, single thread)
#   Tesseract: $REF/bin/tessocr <tessdata> <lang> 7 (TessBaseAPI, identical crops, PSM 7)
#   -> identical-text ratio, CER (tesseroxide / Tesseract), ms per line. Differences: <set>/diff.tsv
# page mode: TODO — once recognize_page lands (examples/realbench.rs `page`), pages.tsv is ready.
#
# env: REF, QA ($REF/qa), RD ($QA/realdata), TD (tessdata dir; default $REF/tessdata/fast, if lang missing
#      Homebrew tessdata), PY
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
QA="${QA:-$REF/qa}"
RD="${RD:-$QA/realdata}"
TD="${TD:-$QA/tessdata/fast}"
PY="${PY:-python3}"
MODE="${1:-line}"
shift || true
sets=("$@")
[ ${#sets[@]} -gt 0 ] || sets=(funsd_test tess)

[ -d "$RD/funsd" ] && [ -d "$RD/tess-test" ] || "$ROOT/scripts/fetch_realdata.sh" "$RD"
cargo build --release --example realbench --manifest-path "$ROOT/Cargo.toml" >&2
RB="$ROOT/target/release/examples/realbench"

for s in "${sets[@]}"; do
  c="$RD/crops/$s"
  if [ ! -f "$c/manifest.tsv" ]; then
    case "$s" in
    funsd_test) "$PY" "$ROOT/scripts/realdata_crops.py" funsd "$RD/funsd/dataset" "$c" --split testing_data ;;
    funsd_train) "$PY" "$ROOT/scripts/realdata_crops.py" funsd "$RD/funsd/dataset" "$c" --split training_data ;;
    tess) "$PY" "$ROOT/scripts/realdata_crops.py" tess "$RD/tess-test/testing" "$c" ;;
    *)
      echo "unknown set: $s" >&2
      exit 2
      ;;
    esac
  fi
  echo "== $s ($MODE)"
  if [ "$MODE" = page ]; then
    "$RB" page "$TD" "$c" || echo "(page mode not implemented yet)"
    continue
  fi
  : >"$c/tesseract.tsv"
  : >"$c/tesseract.err"
  for lang in $(cut -f2 "$c/manifest.tsv" | sort -u); do
    awk -F'\t' -v l="$lang" -v d="$c" '$2==l {print d"/"$1}' "$c/manifest.tsv" |
      xargs nice -n 10 "$REF/bin/tessocr" "$TD" "$lang" 7 1 >>"$c/tesseract.tsv" 2>>"$c/tesseract.err"
  done
  echo "Tesseract: $(grep -h 'ort=' "$c/tesseract.err" | tr '\n' ' ')"
  nice -n 10 "$RB" line "$TD" "$c" "$c/tesseract.tsv"
done
