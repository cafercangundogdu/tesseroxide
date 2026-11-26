#!/bin/bash
# Batch mode equivalence: the page-parallel CLI (`--jobs N`) must write byte-identical output files,
# stdout, stderr and exit codes to the sequential run (`--jobs 1`, Tesseract behaviour).
#   scripts/batch_compare.sh <tox binary> <input>...      (inputs: multi-page TIFFs, image lists)
# env: JOBS="2 8" (job counts compared against 1), PSMS="3 6 11", LANG_=eng,
#      TESS=tesseract  -> additionally compare the sequential tox output with Tesseract (slow).
# Timestamps (PDF /CreationDate, PAGE <Created>/<LastChange>) are stripped before comparing.
set -uo pipefail
T=${1:?tox binary}
shift
JOBS=${JOBS:-"2 8"}
PSMS=${PSMS:-"3 6 11"}
L=${LANG_:-eng}
CONFIGS="txt tsv hocr alto page pdf makebox lstmbox wordstrbox"
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
norm() { LC_ALL=C sed -E -e 's#/CreationDate \(D:[^)]*\)##' -e 's#<(Created|LastChange)>[^<]*</(Created|LastChange)>##' "$1"; }
fail=0
n=0

# run <dir> <cmd...>: output files into <dir>/o.*, stdout/stderr/exit code next to them
run() {
  local d=$1
  shift
  mkdir -p "$d"
  "$@" >"$d/stdout" 2>"$d/stderr"
  echo $? >"$d/exit"
}

same_dir() { # same_dir <a> <b> <label>
  local a=$1 b=$2 label=$3 ok=1 f
  for f in "$a"/*; do
    local g
    g="$b/$(basename "$f")"
    if [ ! -e "$g" ] || ! cmp -s <(norm "$f") <(norm "$g"); then
      ok=0
      echo "  DIFF $label: $(basename "$f")"
      diff <(norm "$f") <(norm "$g") 2>/dev/null | head -4 | sed 's/^/      /'
    fi
  done
  [ "$(ls "$a" | wc -l)" = "$(ls "$b" | wc -l)" ] || {
    ok=0
    echo "  DIFF $label: file sets differ"
  }
  n=$((n + 1))
  [ $ok = 1 ] || fail=$((fail + 1))
  return $((1 - ok))
}

for in in "$@"; do
  for psm in $PSMS; do
    base="$TMP/$(basename "$in")-$psm"
    run "$base-j1" "$T" "$in" "$base-j1/o" -l "$L" --psm "$psm" --jobs 1 $CONFIGS
    run "$base-s1" "$T" "$in" stdout -l "$L" --psm "$psm" --jobs 1 tsv
    for j in $JOBS; do
      run "$base-j$j" "$T" "$in" "$base-j$j/o" -l "$L" --psm "$psm" --jobs "$j" $CONFIGS
      run "$base-s$j" "$T" "$in" stdout -l "$L" --psm "$psm" --jobs "$j" tsv
      same_dir "$base-j1" "$base-j$j" "$(basename "$in") psm$psm files jobs=$j" &&
        same_dir "$base-s1" "$base-s$j" "$(basename "$in") psm$psm stdout jobs=$j" &&
        echo "$(basename "$in") psm$psm jobs=$j: SAME ($(cat "$base-j1/exit"), $(wc -l <"$base-j1/stderr") stderr lines)"
    done
    if [ -n "${TESS:-}" ]; then
      run "$base-t" "$TESS" "$in" "$base-t/o" -l "$L" --psm "$psm" $CONFIGS
      same_dir "$base-t" "$base-j1" "$(basename "$in") psm$psm vs Tesseract" && echo "$(basename "$in") psm$psm tox == Tesseract"
    fi
  done
done
echo "batch_compare: $((n - fail))/$n identical"
[ $fail = 0 ]
