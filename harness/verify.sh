#!/usr/bin/env bash
# All bit-exactness tests: Tesseract reference dumps (dump2/beam/tessocr) are produced and compared against Rust.
#
# Usage: harness/verify.sh            (macOS + Linux, bash 3.2+)
# Environment variables (defaults are relative to the ref/ directory next to the repo root):
#   REF     reference root directory                  (default: the first ../ref next to <repo> or a parent)
#   TD      model root: $TD/{fast,best}/{eng,tur}.traineddata      (default: $REF/tessdata)
#   BIN     C++ reference tools (harness/build.sh output)          (default: $REF/bin)
#   DATA    test images (gen.py + gen_tests.py output)             (default: $REF/data)
#   OUT     dump/result directory                                  (default: $REF/dumps)
#   R       Rust binary directory                                  (default: <repo>/target/release)
#   MODELS  "fast best"   LANGS "eng tur"   SETS "line hard sc"
#   SKIP_REF=1  do not regenerate dumps (existing $OUT is used)
#   SKIP_CORPUS=1  skip step 5 (corpus text)
# Output: details on screen + $OUT/summary.tsv (step, model, lang, set, result line).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/.." && pwd)
default_ref() {
  local d=$REPO
  while [ "$d" != "/" ]; do
    [ -d "$d/../ref" ] && {
      (cd "$d/../ref" && pwd)
      return
    }
    d=$(dirname "$d")
  done
  echo "$REPO/../ref"
}
REF=${REF:-$(default_ref)}
TD=${TD:-$REF/tessdata}
BIN=${BIN:-$REF/bin}
DATA=${DATA:-$REF/data}
OUT=${OUT:-$REF/dumps}
R=${R:-$REPO/target/release}
MODELS=${MODELS:-fast best}
LANGS=${LANGS:-eng tur}
SETS=${SETS:-line hard sc}
export OMP_THREAD_LIMIT=1

for t in dump2 beam tessocr; do [ -x "$BIN/$t" ] || {
  echo "ERROR: $BIN/$t missing -> harness/build.sh"
  exit 1
}; done
[ -d "$DATA" ] || {
  echo "ERROR: $DATA missing -> harness/gen.py + gen_tests.py"
  exit 1
}
if [ "${SKIP_BUILD:-0}" != 1 ]; then
  (cd "$REPO" && cargo build --release -q --features dev-tools --bins)
fi
mkdir -p "$OUT"
SUM="$OUT/summary.tsv"
printf "step\tmodel\tlang\tset\tresult\n" >"$SUM"
rec() {
  printf "%s\t%s\t%s\t%s\t%s\n" "$1" "$2" "$3" "$4" "$5" >>"$SUM"
  echo "  $2/$3/$4: $5"
}

# Image list (sorted; the NN index in the dumps is this order)
imgs() { ls "$DATA"/$1[0-9]*.png 2>/dev/null | sort; }

if [ "${SKIP_REF:-0}" != 1 ]; then
  echo "### 0) Generating reference dumps -> $OUT"
  for m in $MODELS; do for L in $LANGS; do for S in $SETS; do
    D="$OUT/$m/$L/$S"
    mkdir -p "$D"
    rm -f "$D"/*
    imgs "$S" >"$D/list.txt"
    # shellcheck disable=SC2046
    REPS=1 "$BIN/dump2" "$TD/$m/$L.traineddata" "$D/f" $(cat "$D/list.txt") >"$D/dump2.log"
    REPS=1 "$BIN/beam" "$TD/$m/$L.traineddata" "$L" "$D/b" $(cat "$D/list.txt") >"$D/beam.log"
    REPS=1 INV=0.7 "$BIN/beam" "$TD/$m/$L.traineddata" "$L" "$D/e" $(cat "$D/list.txt") >"$D/beam_inv.log"
    echo "  $m/$L/$S: $(wc -l <"$D/list.txt" | tr -d ' ') images"
  done; done; done
fi

echo "### 1) Network forward (int8 fast: bit-exact, float best: tolerance)"
for m in $MODELS; do for L in $LANGS; do for S in $SETS; do
  D="$OUT/$m/$L/$S"
  # shellcheck disable=SC2046
  r=$(REPS=1 "$R/compare" "$TD/$m/$L.traineddata" $(ls "$D"/f*.in | sed 's/\.in$//') 2>&1 | tee "$D/compare.txt" | tail -1)
  rec forward "$m" "$L" "$S" "$(echo "$r" | sed 's/.*\(all_bit_exact=.*\)/\1/') ($(grep -c 'bit-exact=true' "$D/compare.txt")/$(wc -l <"$D/list.txt" | tr -d ' ') lines)"
done; done; done

echo "### 2) Preprocessing (PreScale+pixScale+FromPix)"
for m in $MODELS; do for L in $LANGS; do for S in $SETS; do
  D="$OUT/$m/$L/$S"
  args=()
  i=0
  while read -r f; do
    args+=("$f" "$(printf "%s/f%02d" "$D" $i)")
    i=$((i + 1))
  done <"$D/list.txt"
  r=$("$R/prepcmp" "$TD/$m/$L.traineddata" "${args[@]}" | tee "$D/prepcmp.txt" | tail -1)
  rec prep "$m" "$L" "$S" "$r"
done; done; done

echo "### 3) Beam search + dictionary"
for m in $MODELS; do for L in $LANGS; do for S in $SETS; do
  D="$OUT/$m/$L/$S"
  # shellcheck disable=SC2046
  r=$(REPS=1 "$R/beamcmp" "$TD/$m/$L.traineddata" $(ls "$D"/b*.beam | sed 's/\.beam$//') | tee "$D/beamcmp.txt" | tail -1)
  rec beam "$m" "$L" "$S" "$r"
done; done; done

echo "### 4) End to end (image -> words, invert_threshold=0.7, no crop)"
for m in $MODELS; do for L in $LANGS; do for S in $SETS; do
  D="$OUT/$m/$L/$S"
  # shellcheck disable=SC2046
  r=$(INV=0.7 "$R/linecmp" "$TD/$m/$L.traineddata" "$D/e" $(cat "$D/list.txt") | tee "$D/linecmp.txt" | tail -1)
  rec e2e "$m" "$L" "$S" "$r"
done; done; done

if [ "${SKIP_CORPUS:-0}" != 1 ] && [ -d "$DATA/corpus" ]; then
  echo "### 5) Tesseract PSM13 text equality + CER with PSM7 (corpus)"
  for m in $MODELS; do
    T="$OUT/$m/text"
    mkdir -p "$T"
    for L in $LANGS; do
      ls "$DATA"/corpus/$L*.png >/dev/null 2>&1 || continue
      if [ "${SKIP_REF:-0}" != 1 ] || [ ! -s "$T/t13$L.txt" ]; then
        "$BIN/tessocr" "$TD/$m" "$L" 13 1 "$DATA"/corpus/$L*.png >"$T/t13$L.txt" 2>/dev/null
        "$BIN/tessocr" "$TD/$m" "$L" 7 1 "$DATA"/corpus/$L*.png >"$T/t7$L.txt" 2>/dev/null
      fi
      TIGHT=0 "$R/ocr" "$TD/$m/$L.traineddata" "$DATA"/corpus/$L*.png >"$T/r0$L.txt" 2>/dev/null
      "$R/ocr" "$TD/$m/$L.traineddata" "$DATA"/corpus/$L*.png >"$T/r$L.txt" 2>/dev/null
      # Shared comparison (the rationale for whitespace normalization is inside the file): psm13cmp.awk
      eq=$(paste "$T/r0$L.txt" "$T/t13$L.txt" | awk -F'\t' -f "$HERE/psm13cmp.awk")
      rec psm13 "$m" "$L" corpus "PSM13≡Rust(no crop) $eq"
      rec cer "$m" "$L" corpus "Tesseract PSM7 $(python3 "$HERE/cer.py" "$T/t7$L.txt") | Rust tight crop $(python3 "$HERE/cer.py" "$T/r$L.txt")"
    done
  done
fi
echo "summary: $SUM"
