#!/usr/bin/env bash
# Runs the cargo-fuzz targets for a bounded time (roadmap 1.6).
#
#   scripts/fuzz.sh [target...]     # default: all targets
#
# Targets (fuzz/fuzz_targets): traineddata, png, line, dawg, unicharset, userdicts, jp2, jpeg.
# env: SECS (time per target, 1200), JOBS (number of concurrent targets, 2), REF, QA ($REF/qa)
# Corpus: $QA/fuzz/corpus/<target> (seeds in $QA/fuzz/seeds, generated with scripts/fuzz_seeds.py if missing)
# Crash/timeout/OOM files: $QA/fuzz-crashes/<target>/ (crash-*, timeout-*, oom-*, slow-unit-*)
# Reproduce: cd fuzz && cargo +nightly fuzz run -O <target> <file>
# Minimize:  cd fuzz && cargo +nightly fuzz tmin -O <target> <file>
# Requires: rustup toolchain install nightly; cargo install cargo-fuzz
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
SECS="${SECS:-1200}"
JOBS="${JOBS:-2}"
PY="${PY:-$QA/venv/bin/python}"
[ -x "$PY" ] || PY=python3
export TESSEROXIDE_FUZZ_MODEL="${TESSEROXIDE_FUZZ_MODEL:-$REF/tessdata/fast/eng.traineddata}"

[ -d "$QA/fuzz/seeds" ] || "$PY" "$ROOT/scripts/fuzz_seeds.py" "$REF" "$QA/fuzz/seeds"
(cd "$ROOT/fuzz" && nice -n 10 cargo +nightly fuzz build -O >&2)

targets=("$@")
[ ${#targets[@]} -gt 0 ] || targets=(traineddata png line dawg unicharset userdicts)

run_t() {
  local t="$1" maxlen=4096
  case "$t" in traineddata) maxlen=65536 ;; png | line | dawg | unicharset) maxlen=16384 ;; esac
  mkdir -p "$QA/fuzz/corpus/$t" "$QA/fuzz-crashes/$t" "$QA/fuzz/seeds/$t"
  cd "$ROOT/fuzz"
  nice -n 10 cargo +nightly fuzz run -O "$t" "$QA/fuzz/corpus/$t" "$QA/fuzz/seeds/$t" -- \
    -max_total_time="$SECS" -timeout=10 -rss_limit_mb=2048 -malloc_limit_mb=1024 -max_len="$maxlen" \
    -fork=1 -ignore_crashes=1 -ignore_ooms=1 -ignore_timeouts=1 \
    -artifact_prefix="$QA/fuzz-crashes/$t/" >"$QA/fuzz/$t.log" 2>&1 || true
  # in fork mode it does not stop at the first crash; every crash/OOM/timeout is stored as a separate file
  echo "$t: $(grep -E '^#[0-9]+: cov' "$QA/fuzz/$t.log" | tail -1 | cut -c1-120) \
crash files: $(ls "$QA/fuzz-crashes/$t" | wc -l | tr -d ' ')"
}
export -f run_t
export ROOT QA SECS
printf '%s\n' "${targets[@]}" | xargs -P "$JOBS" -I{} bash -c 'run_t {}'
