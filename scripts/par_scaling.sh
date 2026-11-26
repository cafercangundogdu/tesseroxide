#!/bin/bash
# Parallel scaling measurement (interleaved runs, medians): page batches, in-page threads, placement.
#   scripts/par_scaling.sh <tox binary> <image list> [N...]          (default N: 1 2 4 8 16)
# For every N, one run each per repetition (all configurations interleaved, so load drifts hit all alike):
#   jobs      1 process, --jobs N (N pages at a time, one shared model)
#   procs     N processes x 1 thread (xargs -P N, one process per page; model loaded per page)
#   threads   1 process, pages one after another, N in-page threads (TESSEROXIDE_THREADS=N)
#   tess      Tesseract N processes x 1 thread (if TESS is set)
#   jobs-base / threads-base   the same with another tox binary (if BASE is set, e.g. the previous release)
# env: REPS=5, PSM=3, LANG_=eng, FMT=txt, TESS=<tesseract>, BASE=<tox>, MODES="jobs procs threads [tess]",
#      VARIANTS="label=ENV=V;ENV2=V2 ..." extra runs of `jobs`/`threads` with environment variables, e.g.
#        VARIANTS="pin=TESSEROXIDE_PIN=none thp=TESSEROXIDE_THP=on numa=TESSEROXIDE_NUMA=1"
#      PIN="taskset -c 0-7" (prefix for every command).
# Output: raw TSV (label N rep seconds pages/min peak_rss_MB minflt sys_s) on stdout, then a median table on
# stderr. The md5 of the sorted output text is checked to be the same for every jobs / threads run (procs
# and tess print each page as its own document, so their text differs in the page separators).
#
# Hybrid Intel (i9) checklist for the placement default (CLI `pmask_main`, see src/platform.rs):
#   VARIANTS="nopin=TESSEROXIDE_PIN=none" MODES=threads scripts/par_scaling.sh target/release/tox list.txt 1 8
#   -> compare threads/8 vs threads-nopin/8 (expected: default ~8 % faster), and jobs/N on all cores:
#   MODES=jobs scripts/par_scaling.sh target/release/tox list.txt 8 16 24 32
set -uo pipefail
export LC_ALL=C
T=${1:?tox binary}
LIST=${2:?image list}
shift 2
NS=${*:-"1 2 4 8 16"}
REPS=${REPS:-5}
PSM=${PSM:-3}
L=${LANG_:-eng}
FMT=${FMT:-txt}
PIN=${PIN:-}
MODES=${MODES:-"jobs procs threads${TESS:+ tess}"}
VARIANTS=${VARIANTS:-}
PAGES=$(grep -c . "$LIST")
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
if [ "$(uname)" = Darwin ]; then
  TV() { /usr/bin/time -l -a -o "$TMP/tv.log" "$@"; }
  stats() { awk '/maximum resident set size/ {if ($1>m) m=$1} / page reclaims/ {f+=$1} / real / {s+=$5} END {printf "%.0f\t%d\t%.2f", m/1048576, f, s}' "$TMP/tv.log"; }
  md5s() { sort | md5 -q | cut -c1-8; }
else
  TV() { /usr/bin/time -f "RSS %M %R %S" -a -o "$TMP/tv.log" "$@"; }
  stats() { awk '/^RSS/ {if ($2>m) m=$2; f+=$3; s+=$4} END {printf "%.0f\t%d\t%.2f", m/1024, f, s}' "$TMP/tv.log"; }
  md5s() { sort | md5sum | cut -c1-8; }
fi
now() { python3 -c 'import time; print(time.monotonic())'; }
one() { TV env TESSEROXIDE_THREADS=1 $PIN "$T" "$1" stdout -l "$L" --psm "$PSM" "$FMT"; }
one_tess() { TV env OMP_THREAD_LIMIT=1 $PIN "$TESS" "$1" stdout -l "$L" --psm "$PSM" "$FMT"; }
export -f one one_tess TV
export T TESS="${TESS:-}" L PSM FMT PIN TMP
BASE=${BASE:-}

# configurations: label|mode|env
CONFS=()
for m in $MODES; do
  CONFS+=("$m|$m|")
  [ -n "$BASE" ] && [[ $m == jobs || $m == threads ]] && CONFS+=("$m-base|$m|TOXBIN=$BASE")
done
for v in $VARIANTS; do
  for m in jobs threads; do [[ " $MODES " == *" $m "* ]] && CONFS+=("$m-${v%%=*}|$m|${v#*=}"); done
done

{
  printf 'label\tN\trep\tsec\tpages_min\tpeak_rss_MB\tminflt\tsys\tmd5\n'
  for r in $(seq "$REPS"); do
    for n in $NS; do
      for c in "${CONFS[@]}"; do
        IFS='|' read -r label mode envs <<<"$c"
        E=()
        [ -n "$envs" ] && IFS=';' read -ra E <<<"$envs"
        : >"$TMP/tv.log"
        t0=$(now)
        case $mode in
        jobs) env "${E[@]}" bash -c 'TV $PIN "${TOXBIN:-$T}" "$1" stdout -l "$L" --psm "$PSM" --jobs "$2" "$FMT"' _ "$LIST" "$n" ;;
        threads) env "${E[@]}" TESSEROXIDE_THREADS="$n" bash -c 'TV $PIN "${TOXBIN:-$T}" "$1" stdout -l "$L" --psm "$PSM" "$FMT"' _ "$LIST" ;;
        procs) bash -c 'xargs -P "$1" -I{} bash -c "one \"\$1\"" _ {} < "$2"' _ "$n" "$LIST" ;;
        tess) bash -c 'xargs -P "$1" -I{} bash -c "one_tess \"\$1\"" _ {} < "$2"' _ "$n" "$LIST" ;;
        esac >"$TMP/out.txt" 2>/dev/null
        t1=$(now)
        s=$(python3 -c "print($t1-$t0)")
        printf '%s\t%s\t%s\t%.3f\t%.0f\t%s\t%s\n' "$label" "$n" "$r" "$s" "$(python3 -c "print($PAGES*60/$s)")" "$(stats)" "$(md5s <"$TMP/out.txt")"
      done
    done
  done
} | tee "$TMP/raw.tsv"

python3 - "$TMP/raw.tsv" >&2 <<'PY'
import csv, statistics as st, sys
rows = list(csv.DictReader(open(sys.argv[1]), delimiter='\t'))
labels, ns = [], []
for r in rows:
    labels += [r['label']] if r['label'] not in labels else []
    ns += [r['N']] if r['N'] not in ns else []
md5 = {r['md5'] for r in rows if r['label'].startswith(('jobs', 'threads'))}
print(f"pages/min (median), peak RSS MB; output md5 {'identical' if len(md5) == 1 else 'DIFFERENT: ' + str(md5)}")
print('N'.ljust(6) + ''.join(l.rjust(18) for l in labels))
for n in ns:
    line = n.ljust(6)
    for l in labels:
        rs = [r for r in rows if r['label'] == l and r['N'] == n]
        line += (f"{st.median(float(r['pages_min']) for r in rs):8.0f} {st.median(float(r['peak_rss_MB']) for r in rs):6.0f}MB".rjust(18) if rs else ''.rjust(18))
    print(line)
PY
