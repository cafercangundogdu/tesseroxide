#!/usr/bin/env bash
# Smoke + Tesseract equality test for all language models (roadmap 1.5).
#
#   scripts/langqa.sh [lang...]         # all of them if no language is given (including script/)
#
# Steps:
#   1. images: harness/langgen.py (if missing) -> $QA/langimg/<lang>/NN.png (+ .gt)
#   2. for each (fast|best) × model, $JOBS in parallel:
#        tesseroxide:    examples/langqa (PSM 13 = tight_crop=false, PSM 7 = default crop)
#        Tesseract: $REF/bin/tessocr <tessdata> <lang> 13|7
#      -> $QA/langres/<kind>/<lang>.{rs,t13,t7}.tsv (+ .err)
#   3. harness/langreport.py -> $QA/lang_report.md (+ lang_summary.tsv)
#
# env: REF (default: ref/ next to the repo), QA ($REF/qa), JOBS (4), KINDS ("fast best"),
#      REGEN=1 (regenerate the images), PY (python with fontTools; $QA/venv/bin/python)
# Models: $QA/tessdata/{fast,best} (all of the tessdata_fast / tessdata_best repos; otherwise
# downloaded with scripts/fetch_all_models.sh).
# Test: TESSEROXIDE_QA=$QA cargo test --release --test langqa   (TESSEROXIDE_QA_FULL=1: all models are loaded)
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
JOBS="${JOBS:-4}"
KINDS="${KINDS:-fast best}"
PY="${PY:-$QA/venv/bin/python}"
[ -x "$PY" ] || PY=python3

[ -d "$QA/tessdata/fast" ] && [ -d "$QA/tessdata/best" ] || "$ROOT/scripts/fetch_all_models.sh" "$QA/tessdata"
cargo build --release --example langqa --manifest-path "$ROOT/Cargo.toml" >&2
RS="$ROOT/target/release/examples/langqa"
TESS="$REF/bin/tessocr"

# Images once per language (fast and best use the same images; existing ones are skipped, REGEN=1 forces).
# best first: fast only has extra frk.
for k in best fast; do
  [ -d "$QA/tessdata/$k" ] || continue
  nice -n 10 "$PY" "$ROOT/harness/langgen.py" "$QA/tessdata/$k" "$QA/langimg" $([ "${REGEN:-0}" = 1 ] && [ $k = best ] && echo --force) \
    2>&1 | grep -v 'post.stringData' >&2 || true
done

run_one() { # kind lang
  local kind="$1" lang="$2"
  local td="$QA/tessdata/$kind" d="$QA/langimg/${lang//\//_}" o="$QA/langres$TAG/$kind/${lang//\//_}"
  [ -f "$td/$lang.traineddata" ] && [ -d "$d" ] || return 0
  mkdir -p "$(dirname "$o")"
  local imgs=("$d"/*.png)
  if [ -n "${RSCLI:-}" ]; then
    # Tesseract-compatible CLI (embedded config, multiple languages etc. are applied): same TSV format, time = process time
    {
      echo "#load	ok	0	cli"
      for i in "${imgs[@]}"; do for p in 13 7; do
        t="$(nice -n 10 "$RSCLI" "$i" - -l "$lang" --tessdata-dir "$td" --psm $p 2>>"$o.rs.err" | tr '\n\t' '  ')" &&
          st=ok || st="err:exit"
        printf '%s\t%s\t%s\t0\t%s\n' "$i" "$p" "$st" "$t"
      done; done
    } >"$o.rs.tsv"
  else
    nice -n 10 "$RS" "$td/$lang.traineddata" "${imgs[@]}" >"$o.rs.tsv" 2>"$o.rs.err" || echo "#exit $?" >>"$o.rs.tsv"
  fi
  # tessocr stderr: "n=.. p50=..ms p90=..ms ort=..ms" (excluding Init, per-line SetImage+GetUTF8Text)
  for p in 13 7; do
    local prev="$QA/langres/$kind/${lang//\//_}.t$p"
    if [ -n "$TAG" ] && [ -f "$prev.tsv" ]; then # Tesseract results are mode-independent: reuse
      cp "$prev.tsv" "$o.t$p.tsv"
      cp "$prev.err" "$o.t$p.err"
      continue
    fi
    nice -n 10 "$TESS" "$td" "$lang" "$p" 1 "${imgs[@]}" >"$o.t$p.tsv" 2>"$o.t$p.err" || echo "#exit $?" >>"$o.t$p.tsv"
  done
  echo "$kind $lang" >&2
}
export -f run_one
TAG="${TAG-$([ -n "${RSCLI:-}" ] && echo -cli || true)}"
export QA RS TESS RSCLI TAG

list_langs() {
  if [ $# -gt 0 ]; then
    printf '%s\n' "$@"
    return
  fi
  for f in "$QA"/tessdata/*/*.traineddata "$QA"/tessdata/*/script/*.traineddata; do
    [ -f "$f" ] || continue
    l="${f#"$QA"/tessdata/*/}"
    l="${l%.traineddata}"
    case "$l" in osd | equ) continue ;; esac
    echo "$l"
  done | sort -u
}
list_langs "$@" >"$QA/.langs"
for k in $KINDS; do while read -r l; do echo "$k $l"; done <"$QA/.langs"; done |
  xargs -P "$JOBS" -L 1 bash -c 'run_one "$0" "$1"'

TAG="$TAG" "$PY" "$ROOT/harness/langreport.py" "$QA" >"$QA/lang_summary$TAG.txt"
cat "$QA/lang_summary$TAG.txt"
