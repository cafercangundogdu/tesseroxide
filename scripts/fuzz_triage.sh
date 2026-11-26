#!/usr/bin/env bash
# Triages fuzz outputs: runs each crash/OOM/timeout file on its own and groups them by
# signature (panic location | malloc size + tesseroxide frame | timeout).
#
#   scripts/fuzz_triage.sh [target...]   -> $QA/fuzz-crashes/triage.tsv (signature, count, smallest sample)
#
# For each signature the smallest file is copied to $QA/fuzz-crashes/min/<target>-<n>.bin.
set -uo pipefail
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
export TESSEROXIDE_FUZZ_MODEL="${TESSEROXIDE_FUZZ_MODEL:-$REF/tessdata/fast/eng.traineddata}"
BIN="$ROOT/fuzz/target/$(rustc -vV | sed -n 's/host: //p')/release"
targets=("$@")
[ ${#targets[@]} -gt 0 ] || targets=(traineddata png line dawg unicharset userdicts)
tmp="$(mktemp)"
for t in "${targets[@]}"; do
  for f in "$QA/fuzz-crashes/$t"/*; do
    [ -f "$f" ] || continue
    out="$("$BIN/$t" -timeout=10 -rss_limit_mb=2048 -malloc_limit_mb=1024 "$f" 2>&1)"
    sig="$(printf '%s\n' "$out" | grep -m1 -oE "panicked at [^ ]+" || true)"
    if [ -n "$sig" ]; then
      msg="$(printf '%s\n' "$out" | grep -A1 -m1 'panicked at' | tail -1 | sed -E 's/[0-9]+/N/g' | cut -c1-80)"
      sig="panic ${sig#panicked at } | $msg"
      sig="${sig//$ROOT\//}"
    elif printf '%s\n' "$out" | grep -q 'out-of-memory\|malloc limit'; then
      fr="$(printf '%s\n' "$out" | grep -m1 -oE 'in _R[^ ]*tesseroxide[^ ]*' | head -1)"
      sig="oom ${fr#in }"
    elif printf '%s\n' "$out" | grep -q 'ERROR: libFuzzer: timeout'; then
      fr="$(printf '%s\n' "$out" | grep -oE 'in _R[^ ]*tesseroxide[^ ]*' | head -1)"
      sig="timeout ${fr#in }"
    elif printf '%s\n' "$out" | grep -q 'ERROR: AddressSanitizer'; then
      fr="$(printf '%s\n' "$out" | grep -oE 'in _R[^ ]*tesseroxide[^ ]*' | head -1)"
      sig="asan-alloc ${fr#in }"
    else
      sig="not reproducible"
    fi
    printf '%s\t%s\t%s\t%s\n' "$t" "$sig" "$(wc -c <"$f" | tr -d ' ')" "$f" >>"$tmp"
  done
done
rm -rf "$QA/fuzz-crashes/min"
mkdir -p "$QA/fuzz-crashes/min"
# per signature: count + smallest file
sort -t$'\t' -k1,1 -k2,2 -k3,3n "$tmp" | awk -F'\t' '
  { key=$1"\t"$2; n[key]++; if (!(key in best)) { best[key]=$4; sz[key]=$3 } }
  END { for (k in n) printf "%s\t%d\t%s\t%s\n", k, n[k], sz[k], best[k] }' | sort >"$QA/fuzz-crashes/triage.tsv"
i=0
while IFS=$'\t' read -r t sig n sz f; do
  i=$((i + 1))
  cp "$f" "$QA/fuzz-crashes/min/$t-$i.bin"
  printf '%s-%d\t%s\tx%s\t%sB\t%s\n' "$t" "$i" "$sig" "$n" "$sz" "min/$t-$i.bin"
done <"$QA/fuzz-crashes/triage.tsv"
rm -f "$tmp"
