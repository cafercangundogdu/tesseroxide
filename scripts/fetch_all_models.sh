#!/usr/bin/env bash
# Downloads ALL of the tessdata_fast and tessdata_best repositories (including script/; ~2.4 GB) — for language QA.
#
#   scripts/fetch_all_models.sh [target]      # default: $REF/qa/tessdata -> {fast,best}/
#
# Via tarball (without git history). Existing directories are skipped.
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
OUT="${1:-$REF/qa/tessdata}"
mkdir -p "$OUT"
cd "$OUT"
for k in best fast; do
  [ -d "$k" ] && {
    echo "$k exists, skipped"
    continue
  }
  curl -fsSL -o "$k.tar.gz" "https://codeload.github.com/tesseract-ocr/tessdata_$k/tar.gz/refs/heads/main"
  mkdir -p "$k" && tar xzf "$k.tar.gz" -C "$k" --strip-components 1 && rm "$k.tar.gz"
done
du -sh "$OUT"/*
