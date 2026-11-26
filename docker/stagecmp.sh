#!/usr/bin/env bash
# Narrows the page layout difference down stage by stage: compares ref/layout/dump (this platform's
# Tesseract) with the tesseroxide `pagedump <mode>` outputs (portable version of ref/layout/cmpdump.sh).
# Usage: docker/stagecmp.sh <tools_dir> "<modes>" "<psms>" <images...>
# Environment: TESSDATA (dump), TD (pagedump), PAGEDUMP, V=n (first n difference lines)
T=${1:?}
MODES=$2
PSMS=$3
shift 3
PD=${PAGEDUMP:-/cargo-target/release/examples/pagedump}
tmp=$(mktemp -d)
for m in $MODES; do for p in $PSMS; do for f in "$@"; do
  "$T/dump" "$m" "$f" "$p" >"$tmp/a" 2>/dev/null
  PSM=$p "$PD" "$m" "$f" >"$tmp/b" 2>/dev/null
  if cmp -s "$tmp/a" "$tmp/b"; then
    echo "SAME $m psm$p $(basename "$f")"
  else
    echo "DIFF $m psm$p $(basename "$f") ($(wc -l <"$tmp/a")/$(wc -l <"$tmp/b") lines)"
    diff "$tmp/a" "$tmp/b" | head -"${V:-6}"
  fi
done; done; done
rm -rf "$tmp"
