#!/usr/bin/env bash
# tesseroxide vs Tesseract speed comparison (over the corpus).
#   - per-line latency p50/p90 (single thread; Tesseract: TessBaseAPI reused, PSM 7 and 13)
#   - throughput (lines/s): single thread and THREADS threads
#     tesseroxide: Engine::recognize_lines (thread pool), Tesseract: THREADS parallel processes (OMP_THREAD_LIMIT=1)
#
# Usage: scripts/bench.sh
# Env: REF (default <repo>/../ref), TD ($REF/tessdata/fast), BIN ($REF/bin), CORPUS ($REF/data/corpus)
#        LANGS ("eng tur"), REPS (repeats for latency, 3), THREADS (default: core count), PSMS ("7 13")
#        BENCH_TSV  if set, the table is also written as machine-readable TSV (CI artifact)
#        MIN_SPEEDUP if set (e.g. 2.0) the "many times faster than Tesseract" claim is checked:
#                   tesseroxide single-thread lines/s and p50 latency must be at least this many times
#                   better than Tesseract PSM 7; if below, the script exits with 1. 0 = check off (default).
set -euo pipefail
HERE=$(cd "$(dirname "$0")/.." && pwd)
default_ref() {
  local d=$HERE
  while [ "$d" != "/" ]; do
    [ -d "$d/../ref" ] && {
      (cd "$d/../ref" && pwd)
      return
    }
    d=$(dirname "$d")
  done
  echo "$HERE/../ref"
}
REF=${REF:-$(default_ref)}
TD=${TD:-$REF/tessdata/fast}
BIN=${BIN:-$REF/bin}
CORPUS=${CORPUS:-$REF/data/corpus}
LANGS=${LANGS:-eng tur}
REPS=${REPS:-3}
PSMS=${PSMS:-7 13}
NCPU=$(getconf _NPROCESSORS_ONLN 2>/dev/null || sysctl -n hw.ncpu)
THREADS=${THREADS:-$NCPU}
MIN_SPEEDUP=${MIN_SPEEDUP:-0}
BENCH_TSV=${BENCH_TSV:-}
SPEED_FAIL=0
export OMP_THREAD_LIMIT=1
now() { python3 -c 'import time; print(time.time())'; }

(cd "$HERE" && cargo build --release -q --features dev-tools --bin ocr 2>/dev/null)
OCR=$HERE/target/release/ocr
[ -x "$BIN/bench" ] || {
  echo "ERROR: $BIN/bench missing -> harness/build.sh"
  exit 1
}

# Machine-readable copy (CI artifact / GITHUB_STEP_SUMMARY)
if [ -n "$BENCH_TSV" ]; then printf "lang\tengine\tp50_ms\tp90_ms\t1t_lines_s\t%st_lines_s\n" "$THREADS" >"$BENCH_TSV"; fi
row() { if [ -n "$BENCH_TSV" ]; then printf "%s\t%s\t%s\t%s\t%s\t%s\n" "$1" "$2" "$3" "$4" "$5" "$6" >>"$BENCH_TSV"; fi; }
# An empty/missing measurement (short corpus, failed run) must not skew the ratio calculation
isnum() { case "$1" in '' | *[!0-9.]*) return 1 ;; *) return 0 ;; esac }

echo "machine: $(uname -m) $(uname -s), $NCPU cores | models: $TD | corpus: $CORPUS | REPS=$REPS THREADS=$THREADS"
printf "%-4s %-26s %10s %10s %14s %14s\n" lang engine p50_ms p90_ms "1t_lines/s" "${THREADS}t_lines/s"
for L in $LANGS; do
  set -- "$CORPUS"/$L*.png
  N=$#
  # --- tesseroxide
  # The latency measurement must use the line-by-line path: if `ocr` sees THREADS>0 it switches to batched mode and does not print p50.
  # THREADS=0 is forced here so an externally exported THREADS cannot break the measurement.
  lat=$(REPS=$REPS THREADS=0 "$OCR" "$TD/$L.traineddata" "$@" 2>&1 >/dev/null | tail -1)
  p50=$(echo "$lat" | sed -n 's/.*p50=\([0-9.]*\)ms.*/\1/p')
  p90=$(echo "$lat" | sed -n 's/.*p90=\([0-9.]*\)ms.*/\1/p')
  t1=$(THREADS=1 REPS=$REPS "$OCR" "$TD/$L.traineddata" "$@" 2>&1 >/dev/null | sed -n 's/.*-> \([0-9.]*\) lines\/s.*/\1/p')
  tn=$(THREADS=$THREADS REPS=$REPS "$OCR" "$TD/$L.traineddata" "$@" 2>&1 >/dev/null | sed -n 's/.*-> \([0-9.]*\) lines\/s.*/\1/p')
  printf "%-4s %-26s %10s %10s %14s %14s\n" "$L" "tesseroxide (tight crop)" "$p50" "$p90" "$t1" "$tn"
  row "$L" "tesseroxide" "$p50" "$p90" "$t1" "$tn"
  r_p50=$p50
  r_t1=$t1
  # --- Tesseract
  for psm in $PSMS; do
    out=$("$BIN/bench" "$TD" "$L" "$psm" "$REPS" "$@" 2>/dev/null | tail -1)
    p50=$(echo "$out" | sed -n 's/.*p50=\([0-9.]*\)ms.*/\1/p')
    p90=$(echo "$out" | sed -n 's/.*p90=\([0-9.]*\)ms.*/\1/p')
    # throughput: single process and THREADS parallel processes; each process runs the corpus REPS times.
    # Model load (init) time per process is subtracted from wall-clock time.
    T=$(mktemp -d)
    s=$(now)
    "$BIN/bench" "$TD" "$L" "$psm" "$REPS" "$@" >"$T/0" 2>/dev/null
    e=$(now)
    init=$(sed -n 's/^init=\([0-9.]*\)ms.*/\1/p' "$T/0")
    t1=$(python3 -c "print(f'{$N*$REPS/($e-$s-$init/1000):.0f}')")
    s=$(now)
    for i in $(seq "$THREADS"); do "$BIN/bench" "$TD" "$L" "$psm" "$REPS" "$@" >"$T/$i" 2>/dev/null & done
    wait
    e=$(now)
    init=$(cat "$T"/[1-9]* | sed -n 's/^init=\([0-9.]*\)ms.*/\1/p' | sort -n | tail -1)
    tn=$(python3 -c "print(f'{$THREADS*$N*$REPS/($e-$s-$init/1000):.0f}')")
    rm -rf "$T"
    printf "%-4s %-26s %10s %10s %14s %14s\n" "$L" "Tesseract PSM $psm" "$p50" "$p90" "$t1" "$tn"
    row "$L" "Tesseract PSM $psm" "$p50" "$p90" "$t1" "$tn"
    if [ "$psm" = 7 ]; then
      t7_p50=$p50
      t7_t1=$t1
    fi
  done
  lat=""
  thr=""
  if isnum "${r_p50:-}" && isnum "${t7_p50:-}" && [ "$r_p50" != 0 ]; then
    lat=$(python3 -c "print(f'{$t7_p50/$r_p50:.1f}')")
  fi
  if isnum "${r_t1:-}" && isnum "${t7_t1:-}" && [ "$t7_t1" != 0 ]; then
    thr=$(python3 -c "print(f'{$r_t1/$t7_t1:.1f}')")
  fi
  if [ -n "$lat" ] || [ -n "$thr" ]; then
    echo "speedup $L: p50 ${lat:-?}×, single thread ${thr:-?}× (tesseroxide / Tesseract PSM 7)"
  else
    echo "warning: speedup ratio could not be computed for $L (p50 or lines/s measurement missing)"
  fi
  if [ "$MIN_SPEEDUP" != 0 ]; then
    bad=0
    if [ -n "$lat" ]; then
      cmp=$(python3 -c "print(1 if $t7_p50 < $MIN_SPEEDUP*$r_p50 else 0)")
      if [ "$cmp" = 1 ]; then bad=1; fi
    fi
    if [ -n "$thr" ]; then
      cmp=$(python3 -c "print(1 if $r_t1 < $MIN_SPEEDUP*$t7_t1 else 0)")
      if [ "$cmp" = 1 ]; then bad=1; fi
    fi
    if [ "$bad" = 1 ]; then
      echo "SPEED CLAIM NOT MET ($L): tesseroxide p50 ${r_p50}ms / ${r_t1} lines-s | Tesseract PSM 7 p50 ${t7_p50}ms / ${t7_t1} lines-s (required ≥ ${MIN_SPEEDUP}×)" >&2
      SPEED_FAIL=1
    fi
  fi
done
echo "Note: Tesseract multi-thread = parallel processes (one TessBaseAPI per thread), model load time subtracted."
[ "$SPEED_FAIL" = 0 ] || {
  echo "speed claim check failed (MIN_SPEEDUP=$MIN_SPEEDUP)" >&2
  exit 1
}
exit 0
