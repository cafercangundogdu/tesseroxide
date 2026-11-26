#!/bin/bash
# Peak memory per scenario: tesseroxide vs Tesseract, same inputs and options.
#   scripts/membench.sh <tox binary> [tesseract binary]
# env: REF=<ref dir with layout/img, io/files, io/jp2/files, tessdata/{fast,best}> (default: ../ref next to the
#      repo), REPS=3 (median of REPS runs), JOBS=8, PIN="taskset -c 16-23" (prefix for every command),
#      ONLY=<regex> (run only the matching scenarios).
# Measured with /usr/bin/time -l (macOS) / -v (Linux); the OCR output itself is discarded.
# Output (TSV): scenario, peak RSS MB (tox, tesseract, ratio), on macOS also the peak memory footprint MB
# (`time -l` "peak memory footprint": RSS minus the pages the allocator has already given back with
# MADV_FREE — macOS keeps those resident until there is memory pressure, so RSS overstates long runs),
# wall seconds (tox, tesseract).
# Per-stage heap profile (tesseroxide only): build with `--features memprof` and run with TESSEROXIDE_MEMPROF=1
# (see src/memprof.rs).
set -uo pipefail
export LC_ALL=C
T=${1:?tox binary}
TESS=${2:-}
HERE=$(cd "$(dirname "$0")/.." && pwd)
REF=${REF:-$HERE/../ref}
REPS=${REPS:-3}
JOBS=${JOBS:-8}
PIN=${PIN:-}
ONLY=${ONLY:-.}
FAST=$REF/tessdata/fast
BEST=$REF/tessdata/best
IMG=$REF/layout/img
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
if [ "$(uname)" = Darwin ]; then TIMEV="/usr/bin/time -l"; else TIMEV="/usr/bin/time -v"; fi
# keep the defaults of both engines: no thread limits from the caller's environment
unset OMP_THREAD_LIMIT TESSEROXIDE_THREADS TESSEROXIDE_JOBS

# "<rss MB> <footprint MB or -> <wall s>" from a time -l / -v log
parse() {
  if [ "$(uname)" = Darwin ]; then
    awk '/maximum resident set size/ {r=$1} /peak memory footprint/ {f=$1} / real / {s=$1}
         END {printf "%.1f %.1f %s\n", r/1048576, f/1048576, s}' "$1"
  else
    awk -F': ' '/Maximum resident set size/ {r=$2} /Elapsed \(wall clock\)/ {n=split($2,a,":"); s=0; for(i=1;i<=n;i++) s=s*60+a[i]}
         END {printf "%.1f - %s\n", r/1024, s}' "$1"
  fi
}
median() { sort -g | awk '{a[NR]=$1} END {if (NR) print a[int((NR+1)/2)]; else print "-"}'; }

# run1 <binary> <args...>: prints "<rss MB> <footprint MB> <seconds>" (medians of REPS runs)
run1() {
  local bin=$1
  shift
  : >"$TMP/runs"
  for _ in $(seq "$REPS"); do
    env ${RUNENV:-} $PIN $TIMEV "$bin" "$@" >/dev/null 2>"$TMP/t.log" </dev/null
    parse "$TMP/t.log" >>"$TMP/runs"
  done
  echo "$(cut -d' ' -f1 "$TMP/runs" | median) $(cut -d' ' -f2 "$TMP/runs" | median) $(cut -d' ' -f3 "$TMP/runs" | median)"
}

ratio() { awk -v x="$1" -v y="$2" 'BEGIN {if (y+0>0) printf "%.2f", x/y; else print "-"}'; }

# row <name> <tox args...> -- <tesseract args...>
row() {
  local name=$1
  shift
  local targs=() sargs=()
  while [ $# -gt 0 ] && [ "$1" != -- ]; do
    targs+=("$1")
    shift
  done
  shift
  sargs=("$@")
  local a b
  a=$(run1 "$T" "${targs[@]}")
  b="- - -"
  if [ -n "$TESS" ] && [ ${#sargs[@]} -gt 0 ]; then b=$(run1 "$TESS" "${sargs[@]}"); fi
  set -- $a $b
  printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$name" "$1" "$4" "$(ratio "$1" "$4")" "$2" "$5" "$(ratio "$2" "$5")" "$3" "$6"
}

# scenario <name> <tessdata dir> <input> <args after the output base...>
scenario() {
  local name=$1 td=$2 in=$3
  shift 3
  [[ $name =~ $ONLY ]] || return 0
  [ -e "$in" ] || {
    printf '%s\tmissing input %s\n' "$name" "$in"
    return 0
  }
  row "$name" "$in" "$TMP/out" --tessdata-dir "$td" -l eng "$@" -- "$in" "$TMP/out" --tessdata-dir "$td" -l eng "$@"
}

ls "$IMG"/*.png >"$TMP/list38.txt"

printf 'scenario\ttox_rss\ttess_rss\tratio\ttox_fp\ttess_fp\tratio_fp\ttox_s\ttess_s\n'
for p in trainingtimes 8071_093.3B 8087_054.3B phototest; do
  scenario "psm3-fast-$p" "$FAST" "$IMG/$p.png" --psm 3 txt
done
scenario psm3-best-trainingtimes "$BEST" "$IMG/trainingtimes.png" --psm 3 txt
scenario psm3-fast-trainingtimes-pdf "$FAST" "$IMG/trainingtimes.png" --psm 3 pdf
RUNENV="TESSEROXIDE_THREADS=1 OMP_THREAD_LIMIT=1" scenario psm3-fast-trainingtimes-1thr "$FAST" "$IMG/trainingtimes.png" --psm 3 txt
for f in b2_a4_g4.tif b2_a4_lzw.tif b2_a4_q75.jpg b2_a4_rgb_q85_420.jpg; do
  scenario "psm3-fast-$f" "$FAST" "$REF/io/files/$f" --psm 3 txt
  scenario "psm3-fast-$f-pdf" "$FAST" "$REF/io/files/$f" --psm 3 pdf
done
scenario psm3-fast-st_big_01.jp2 "$FAST" "$REF/io/jp2/files/st_big_01.jp2" --psm 3 txt
# 38 pages in one process: tox --jobs N vs Tesseract sequential (Tesseract has no page parallelism),
# and both sequential
L38=("$TMP/list38.txt" "$TMP/out" --tessdata-dir "$FAST" -l eng --psm 3)
if [[ "list38-jobs$JOBS" =~ $ONLY ]]; then row "list38-jobs$JOBS" "${L38[@]}" --jobs "$JOBS" txt --; fi
if [[ "list38-seq" =~ $ONLY ]]; then row list38-seq "${L38[@]}" txt -- "${L38[@]}" txt; fi
