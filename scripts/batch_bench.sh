#!/bin/bash
# Batch throughput (pages/min): page-parallel jobs vs in-page threads vs parallel processes.
#   scripts/batch_bench.sh <tox binary> <image list> [N...]
# For every N (default: 4 8) measures, over the whole list (one page per line; repeat lines for more work):
#   tox-threads   1 process,  sequential pages, N in-page threads (TESSEROXIDE_THREADS=N)
#   tox-jobs      1 process,  --jobs N (N pages at a time, 1 thread each), one shared model
#   tox-procs     N processes x 1 thread (xargs -P N, one process per page)
#   tess-procs    Tesseract N processes x 1 thread (OMP_THREAD_LIMIT=1), if TESS is set
# plus the single-thread baselines. env: PSM=3, LANG_=eng, REPS=3 (median), TESS=<tesseract binary>,
# PIN="taskset -c 16-31" (prefix for every command, e.g. CPU pinning), FMT=txt.
# Output (TSV): config, N, pages, median seconds, pages/min, peak RSS MB (largest single process).
set -uo pipefail
export LC_ALL=C
T=${1:?tox binary}
LIST=${2:?image list}
shift 2
NS=${*:-"4 8"}
PSM=${PSM:-3}
L=${LANG_:-eng}
REPS=${REPS:-3}
FMT=${FMT:-txt}
PIN=${PIN:-}
PAGES=$(grep -c . "$LIST")
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
if [ "$(uname)" = Darwin ]; then TIMEV="/usr/bin/time -l"; else TIMEV="/usr/bin/time -v"; fi

# peak RSS (MB) from a time -l / -v log (the largest value in the file)
rss() {
  if [ "$(uname)" = Darwin ]; then
    awk '/maximum resident set size/ {if ($1>m) m=$1} END {printf "%.0f", m/1048576}' "$1"
  else awk -F: '/Maximum resident set size/ {gsub(/ /,"",$2); if ($2+0>m) m=$2+0} END {printf "%.0f", m/1024}' "$1"; fi
}

now() { python3 -c 'import time; print(time.monotonic())'; }

# measure <label> <N> <command...>: median wall time of REPS runs
measure() {
  local label=$1 n=$2
  shift 2
  local ts=() t0 t1
  for _ in $(seq "$REPS"); do
    : >"$TMP/time.log"
    t0=$(now)
    "$@" 2>>"$TMP/time.log" >/dev/null
    t1=$(now)
    ts+=("$(python3 -c "print($t1-$t0)")")
  done
  local med
  med=$(printf '%s\n' "${ts[@]}" | sort -g | awk '{a[NR]=$1} END {print a[int((NR+1)/2)]}')
  printf '%s\t%s\t%s\t%.2f\t%.0f\t%s\n' "$label" "$n" "$PAGES" "$med" "$(python3 -c "print($PAGES*60/$med)")" "$(rss "$TMP/time.log")"
}

one_page() { # helper for xargs: one process per page
  $PIN $TIMEV "$T" "$1" stdout -l "$L" --psm "$PSM" "$FMT"
}
one_page_tess() {
  OMP_THREAD_LIMIT=1 $PIN $TIMEV "$TESS" "$1" stdout -l "$L" --psm "$PSM" "$FMT"
}
export -f one_page one_page_tess
export T TESS="${TESS:-}" L PSM FMT PIN TIMEV LIST

printf 'config\tN\tpages\tseconds\tpages/min\tpeak_rss_MB\n'
measure tox-1thread 1 env TESSEROXIDE_THREADS=1 $PIN $TIMEV "$T" "$LIST" stdout -l "$L" --psm "$PSM" --jobs 1 "$FMT"
for n in $NS; do
  measure tox-threads "$n" env TESSEROXIDE_THREADS="$n" $PIN $TIMEV "$T" "$LIST" stdout -l "$L" --psm "$PSM" --jobs 1 "$FMT"
  measure tox-jobs "$n" $PIN $TIMEV "$T" "$LIST" stdout -l "$L" --psm "$PSM" --jobs "$n" "$FMT"
  measure tox-procs "$n" env TESSEROXIDE_THREADS=1 N="$n" bash -c 'xargs -P "$N" -I{} bash -c '"'"'one_page "$1"'"'"' _ {} < "$LIST"'
  if [ -n "${TESS:-}" ]; then
    measure tess-procs "$n" env N="$n" bash -c 'xargs -P "$N" -I{} bash -c '"'"'one_page_tess "$1"'"'"' _ {} < "$LIST"'
  fi
done
if [ -n "${TESS:-}" ]; then
  measure tess-1proc 1 env OMP_THREAD_LIMIT=1 $PIN $TIMEV "$TESS" "$LIST" stdout -l "$L" --psm "$PSM" "$FMT"
fi
