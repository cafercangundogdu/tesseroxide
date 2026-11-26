#!/usr/bin/env bash
# A/B speed of two tox builds (e.g. PGO vs plain release), single thread, interleaved runs.
#   scripts/pgo_bench.sh <tox A> <tox B> <line list> <page list> [reps]
# line list: one line image per row (run as one process, --psm 7, fast model from TESSDATA_PREFIX or
# LANG_/TD env); page list: page images (--psm 3). Every rep runs A and B back to back (order alternating),
# reports the median wall time of each and B/A - 1 (negative = B faster). env: TD (--tessdata-dir), LANG_=eng.
set -uo pipefail
export LC_ALL=C
A=${1:?tox A}
B=${2:?tox B}
LINES=${3:?line list}
PAGES=${4:?page list}
REPS=${5:-7}
L=${LANG_:-eng}
TDARG=()
[ -n "${TD:-}" ] && TDARG=(--tessdata-dir "$TD")
now() { python3 -c 'import time; print(time.monotonic())'; }
run() { # run <bin> <list> <psm> -> seconds
  local t0 t1
  t0=$(now)
  TESSEROXIDE_THREADS=1 "$1" "$2" stdout "${TDARG[@]}" -l "$L" --psm "$3" >/dev/null 2>&1
  t1=$(now)
  python3 -c "print($t1-$t0)"
}
med() { sort -g | awk '{a[NR]=$1} END {print a[int((NR+1)/2)]}'; }
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
for kind in lines pages; do
  if [ $kind = lines ]; then
    list=$LINES
    psm=7
  else
    list=$PAGES
    psm=3
  fi
  : >$TMP/a
  : >$TMP/b
  for r in $(seq "$REPS"); do
    if [ $((r % 2)) = 1 ]; then
      run "$A" "$list" $psm >>$TMP/a
      run "$B" "$list" $psm >>$TMP/b
    else
      run "$B" "$list" $psm >>$TMP/b
      run "$A" "$list" $psm >>$TMP/a
    fi
  done
  a=$(med <$TMP/a)
  b=$(med <$TMP/b)
  n=$(grep -c . "$list")
  python3 -c "a,b,n=$a,$b,$n; print(f'$kind ({n} images, psm $psm): A {a:.3f} s ({n/a:.1f}/s)  B {b:.3f} s ({n/b:.1f}/s)  B/A-1 = {100*(b/a-1):+.1f}%')"
  rm -f $TMP/a $TMP/b
done
