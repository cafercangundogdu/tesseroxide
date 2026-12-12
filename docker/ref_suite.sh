#!/usr/bin/env bash
# Platform reference bundle: produces dumps from the Tesseract built on this machine and verifies
# tesseroxide bit-exactly against them. Runs inside the Docker container (docker/run.sh) or directly in CI.
#
# Usage: docker/ref_suite.sh [step...]     steps: tools dumps expect test corpus crop page cli bench layers  (default: all)
# Environment:
#   REF        reference root (tessdata/, data/, corpus/, layers/)          (default: /ref)
#   PLAT       platform tag (for output directories)   (default: <os>-<arch>, e.g. linux-arm64)
#   TESS_SRC   Tesseract source                                          (default: /opt/tesseract)
#   TESS_BUILD cmake build directory (libtesseract.a)                     (default: /opt/tess-build)
#   BIN        C++ tools                                                  (default: $REF/bin-$PLAT)
#   OUT        dumps                                                      (default: $REF/dumps-$PLAT)
#   CARGO_TARGET_DIR  Rust output directory (kept separate so it does not clash with macOS target/)
#   MODELS / LANGS / SETS   passed to verify.sh
# Output: $OUT/summary.tsv (verify.sh), $OUT/suite.tsv (this script's summary table).
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/.." && pwd)
os=$(uname -s | tr '[:upper:]' '[:lower:]')
arch=$(uname -m)
case "$arch" in aarch64 | arm64) arch=arm64 ;; x86_64 | amd64) arch=x86_64 ;; esac
case "$os" in mingw* | msys* | cygwin*) os=windows ;; esac
REF=${REF:-/ref}
PLAT=${PLAT:-$os-$arch}
export TESS_SRC=${TESS_SRC:-/opt/tesseract}
export TESS_BUILD=${TESS_BUILD:-/opt/tess-build}
BIN=${BIN:-$REF/bin-$PLAT}
OUT=${OUT:-$REF/dumps-$PLAT}
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$REPO/target}
R=$CARGO_TARGET_DIR/release
TD=${TD:-$REF/tessdata}
# tests/fixtures.rs looks for the system tessdata; tessdata_fast = Homebrew/distribution models
export TESSDATA_PREFIX=${TESSDATA_PREFIX:-$TD/fast}
STEPS=${*:-tools dumps expect test corpus crop page cli bench layers}
NCPU=$(getconf _NPROCESSORS_ONLN 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 4)
# Tesseract CLI (build_tesseract.sh `tesseract` target): OSD, page and CLI comparisons
[ -x "$TESS_BUILD/bin/tesseract" ] && export PATH="$TESS_BUILD/bin:$PATH"
export OMP_THREAD_LIMIT=1
mkdir -p "$OUT"
SUITE="$OUT/suite.tsv"
[ -f "$SUITE" ] || printf "step\tresult\n" >"$SUITE"
note() {
  printf "%s\t%s\n" "$1" "$2" >>"$SUITE"
  echo "== $1: $2"
}
FAIL=0
# Homebrew `share/tessdata` equivalent for the CLI: tessdata_fast models (ref/qa, including osd; otherwise $TD/fast)
# + the Tesseract source's configs/, tessconfigs/, pdf.ttf (txt/tsv/hocr/makebox... config files)
clitd() {
  CTD=$OUT/tessdata-cli
  [ -f "$CTD/configs/tsv" ] && return
  mkdir -p "$CTD"
  local src=$REF/qa/tessdata/fast
  [ -d "$src" ] || src=$TD/fast
  for f in "$src"/*; do ln -sfn "$f" "$CTD/$(basename "$f")"; done
  for f in configs tessconfigs pdf.ttf; do ln -sfn "$TESS_SRC/tessdata/$f" "$CTD/$f"; done
}
# cargo build; on error show the last lines
cbuild() { (
  cd "$REPO" && cargo build --release -q --features dev-tools "$@" 2>&1 | tail -30
  exit "${PIPESTATUS[0]}"
); }

# $OUT/env.txt: everything a reference difference can depend on (OS image, compiler + its default target,
# CPU, how Tesseract was compiled, which SIMD paths both engines picked at run time).
write_env() {
  local cc=${CC:-gcc} cxx=${CXX:-g++}
  {
    echo "date: $(date -u +%FT%TZ)  plat: $PLAT"
    uname -a
    [ -f /etc/os-release ] && grep -E '^PRETTY_NAME=' /etc/os-release
    [ -n "${ImageOS:-}" ] && echo "runner image: ${ImageOS:-} ${ImageVersion:-}"
    command -v sw_vers >/dev/null && sw_vers | tr '\n' ' ' && echo
    command -v ldd >/dev/null && ldd --version 2>&1 | head -1
    echo "## compiler"
    "$cxx" --version 2>&1 | head -1
    # default target: -march/-mtune and the ISA macros it enables (FMA contraction needs __FMA__)
    "$cc" -Q --help=target 2>/dev/null | grep -E '^ +-m(arch|tune|fpmath)=' | tr -s ' \t' ' '
    echo | "$cc" -dM -E - 2>/dev/null | grep -oE '__(AVX512F|AVX2|AVX|FMA|SSE4_1|ARM_FEATURE_FMA|aarch64)__' | sort -u | tr '\n' ' '
    echo
    echo "## cpu"
    if [ -r /proc/cpuinfo ]; then
      grep -m1 -E '^(model name|CPU part|Hardware)' /proc/cpuinfo
      grep -m1 -E '^(flags|Features)' /proc/cpuinfo | tr ' ' '\n' |
        grep -xE 'sse4_1|avx|avx2|fma|avx512f|avx512bw|avx512_vnni|avx_vnni|asimd|asimddp|i8mm|osxsave|xsave' | sort -u | tr '\n' ' '
      echo
    elif command -v sysctl >/dev/null; then
      sysctl -n machdep.cpu.brand_string 2>/dev/null
    fi
    echo "## tesseract build ($TESS_BUILD)"
    grep -E '^(CMAKE_BUILD_TYPE|CMAKE_CXX_FLAGS|CMAKE_CXX_FLAGS_RELEASE|CMAKE_CXX_COMPILER):' "$TESS_BUILD/CMakeCache.txt" 2>/dev/null
    # per-file flags of the dot product / int matrix sources (each is compiled with its own -m flags)
    python3 - "$TESS_BUILD/compile_commands.json" <<'PY' 2>/dev/null
import json, re, sys
for e in json.load(open(sys.argv[1])):
    f = e["file"]
    if re.search(r"/arch/(dotproduct|intsimdmatrix)\w*\.cpp$|/lstm/functions\.cpp$", f):
        cmd = e.get("command") or " ".join(e.get("arguments", []))
        flags = [t for t in cmd.split() if re.match(r"-(O\d|m[a-z]|ffp-contract|ffast-math|march|DFAST_FLOAT|flto)", t)]
        print(f.split("/src/")[-1] + ": " + " ".join(flags))
PY
    echo "## tesseract --version (runtime SIMD detection; selection order avx512f > avx2 > avx > sse4.1)"
    command -v tesseract >/dev/null && tesseract --version 2>&1 | grep -E 'tesseract|Found'
    echo "## tesseroxide (pagedump simd)"
    [ -x "$R/examples/pagedump" ] && "$R/examples/pagedump" simd
    env | grep -E '^(TESSEROXIDE_|DOTPRODUCT=)' | sort
  } >"$OUT/env.txt" 2>&1
}

# x86-64: a compiler whose default target already has FMA (Ubuntu 26.04's amd64v3 gcc-15 is configured
# --with-arch-64=x86-64-v3) built a Tesseract in which GCC contracts multiply-adds -> select tesseroxide's
# matching flavor (src/act.rs X86Level) unless the caller chose one.
# grep reads to the end on purpose: `grep -q` stops at the match, the compiler can then die of SIGPIPE and pipefail
# turns the answer into "no" (seen in one of eight calls on a busy machine).
cc_has_fma() { ${CC:-gcc} -dM -E -x c /dev/null 2>/dev/null | grep __FMA__ >/dev/null; }
if [ "$arch" = x86_64 ] && [ -z "${TESSEROXIDE_X86_MARCH:-}" ] && cc_has_fma; then
  export TESSEROXIDE_X86_MARCH=x86-64-v3
  echo "reference compiler targets FMA by default -> TESSEROXIDE_X86_MARCH=$TESSEROXIDE_X86_MARCH"
fi

echo "PLAT=$PLAT REF=$REF BIN=$BIN OUT=$OUT"
echo "TESS_BUILD=$TESS_BUILD CARGO_TARGET_DIR=$CARGO_TARGET_DIR"
[ -f /opt/ref-env.txt ] && cat /opt/ref-env.txt
cbuild --example pagedump >/dev/null 2>&1 || true
write_env
cat "$OUT/env.txt"

# Which Tesseract dot-product variant and x86 tail shape reproduce this reference's float (best) forward?
# Run when the best-model forward is not bit-exact: one tesseroxide comparison per combination on the
# first set (scalar emulation where the CPU lacks the kernel) -> $OUT/forward_matrix.tsv.
forward_matrix() {
  local D lines
  D=$(ls -d "$OUT"/best/*/line 2>/dev/null | head -1)
  [ -n "$D" ] || return 0
  lines=$(ls "$D"/f*.in 2>/dev/null | sed 's/\.in$//')
  [ -n "$lines" ] || return 0
  local M="$OUT/forward_matrix.tsv" kinds tails marches
  printf "x86_march\tdotproduct\tx86_tail\tresult (%s)\n" "${D#"$OUT"/}" >"$M"
  case "$arch" in
  x86_64)
    marches="x86-64 x86-64-v3"
    kinds="avx512 avx fma sse generic"
    ;;
  *)
    marches="auto"
    kinds="neon generic"
    ;;
  esac
  for m in $marches; do for k in $kinds; do
    # the tail shape only matters for the -mfma / -mavx512f files
    case "$k" in fma | avx512) tails="gcc-o3 gcc-o2 fused" ;; *) tails="auto" ;; esac
    for t in $tails; do
      # shellcheck disable=SC2086
      r=$(env TESSEROXIDE_X86_MARCH=$m TESSEROXIDE_DOTPRODUCT=$k TESSEROXIDE_X86_DOT_TAIL=$t REPS=1 \
        "$R/compare" "$TD/best/$(basename "$(dirname "$D")").traineddata" $lines 2>&1 | tail -1)
      printf "%s\t%s\t%s\t%s\n" "$m" "$k" "$t" "$(echo "$r" | sed 's/.*\(all_bit_exact=.*\)/\1/')" >>"$M"
    done
  done; done
  echo "forward matrix (best, which variant reproduces the reference):"
  cat "$M"
}

for step in $STEPS; do
  case "$step" in
  tools)
    "$REPO/harness/build.sh" "$BIN" || {
      note tools ERROR
      exit 1
    }
    # Layer test tool (ref/layers comes from outside; skipped if absent)
    if [ -f "$REF/layers/tools/layerdump.cpp" ]; then
      mkdir -p "$REF/layers/tools-$PLAT"
      INC=(-I"$TESS_BUILD" -I"$TESS_BUILD/include" -I"$TESS_SRC/include")
      for d in api arch ccmain ccstruct ccutil classify cutil dict lstm textord viewer wordrec training/common training/unicharset; do
        INC+=(-I"$TESS_SRC/src/$d")
      done
      DEPS=$(pkg-config --libs lept libarchive libcurl libtiff-4 2>/dev/null || echo -lleptonica -larchive -lcurl -ltiff)
      # shellcheck disable=SC2046,SC2086
      ${CXX:-g++} -std=c++20 -O2 -DHAVE_CONFIG_H -Wno-deprecated-declarations "${INC[@]}" $(pkg-config --cflags lept) \
        "$REF/layers/tools/layerdump.cpp" "$TESS_BUILD/libtesseract.a" $DEPS -lpthread -lm \
        -o "$REF/layers/tools-$PLAT/layerdump" || note layerdump "build failed"
    fi
    note tools "ok ($(ls "$BIN" | tr '\n' ' '))"
    ;;
  dumps)
    # Produces the dumps and runs the verify.sh comparisons (summary.tsv = base table)
    REF=$REF TD=$TD BIN=$BIN DATA=${DATA:-$REF/data} OUT=$OUT R=$R "$REPO/harness/verify.sh" || FAIL=1
    note dumps "$OUT/summary.tsv"
    grep -qE '^forward	best	.*all_bit_exact=false' "$OUT/summary.tsv" && forward_matrix
    ;;
  expect)
    # Equivalents of the expected data produced on macOS, from this platform's Tesseract/Leptonica/OpenJPEG
    # ("overlay" roots under $OUT; the test step uses them):
    #   $OUT/refroot   = symlinks to $REF, but osd/expected is this platform's `tesseract --psm 0` output
    #   $OUT/io        = ref/io/{files,files2} + leptdump/tessinput dumps; io/jp2 + opjdump component dumps
    #   $OUT/qa        = ref/qa/{tessdata,langimg} + tessocr langres (tests/langqa.rs subset + RTL)
    X=$OUT/iotools
    mkdir -p "$X"
    [ -f "$REF/io/leptdump.c" ] || {
      note expect "skipped: $REF/io missing (osd/langqa also need local assets)"
      continue
    }
    LEPT_CF=$(pkg-config --cflags lept)
    LEPT_LF=$(pkg-config --libs lept)
    TDEPS=""
    for pc in lept libarchive libcurl libtiff-4; do TDEPS="$TDEPS $(pkg-config --libs $pc 2>/dev/null)"; done
    # shellcheck disable=SC2086
    ${CC:-gcc} -O2 "$REF/io/leptdump.c" $LEPT_CF $LEPT_LF -o "$X/leptdump" || {
      note expect "leptdump ERROR"
      FAIL=1
      continue
    }
    # tessinput.cpp embeds the macOS Homebrew tessdata path -> this platform's tessdata
    sed "s|/opt/homebrew/share/tessdata|$TD/fast|" "$REF/io/tessinput.cpp" >"$X/tessinput.cpp"
    # shellcheck disable=SC2086
    ${CXX:-g++} -std=c++20 -O2 -DHAVE_CONFIG_H -Wno-deprecated-declarations -I"$TESS_BUILD" -I"$TESS_BUILD/include" \
      -I"$TESS_SRC/include" $LEPT_CF "$X/tessinput.cpp" "$TESS_BUILD/libtesseract.a" $TDEPS -lpthread -lm -o "$X/tessinput" ||
      {
        note expect "tessinput ERROR"
        FAIL=1
        continue
      }
    # shellcheck disable=SC2046
    ${CC:-gcc} -O2 "$REF/io/jp2/opjdump.c" $(pkg-config --cflags --libs libopenjp2) -o "$X/opjdump" || note expect "opjdump ERROR"
    # io (ref/io are local reference assets; if absent —e.g. in CI— this section is skipped)
    IO=$OUT/io
    if [ -d "$REF/io/files" ]; then
      mkdir -p "$IO/dumps" "$IO/tdumps" "$IO/dumps2" "$IO/tdumps2" "$IO/jp2/dumps" "$IO/jp2/tdumps"
      ln -sfn "$REF/io/files" "$IO/files"
      ln -sfn "$REF/io/files2" "$IO/files2"
      ln -sfn "$REF/io/jp2/files" "$IO/jp2/files"
      for pair in "files dumps tdumps" "files2 dumps2 tdumps2" "jp2/files jp2/dumps jp2/tdumps"; do
        set -- $pair
        for f in "$IO/$1"/*; do
          b=$(basename "$f")
          "$X/leptdump" "$f" "$IO/$2/$b" >"$IO/$2/$b.pages" 2>/dev/null || echo 0 >"$IO/$2/$b.pages"
          "$X/tessinput" "$f" "$IO/$3/$b" >"$IO/$3/$b.pages" 2>/dev/null || echo 0 >"$IO/$3/$b.pages"
        done
      done
      # OpenJPEG component dumps: `cdumps_brew` from a library with fused multiply-add (aarch64, x86-64-v3),
      # `cdumps_nofma` from one without (x86-64 SSE). With a fused library the other is symlinked to the macOS
      # reference, if there is one (the FMA-less source build is platform-independent).
      if [ -x "$X/opjdump" ]; then
        rm -rf "$IO/jp2/cdumps_brew" "$IO/jp2/cdumps_nofma" # of an earlier run, possibly with another compiler
        own=cdumps_nofma
        if [ "$arch" = arm64 ] || cc_has_fma; then
          own=cdumps_brew
          [ -d "$REF/io/jp2/cdumps_nofma" ] && ln -sfn "$REF/io/jp2/cdumps_nofma" "$IO/jp2/cdumps_nofma"
        fi
        mkdir -p "$IO/jp2/$own"
        for f in "$IO/jp2/files"/*; do
          "$X/opjdump" "$f" "$IO/jp2/$own/$(basename "$f")" 2>/dev/null || echo 0 >"$IO/jp2/$own/$(basename "$f")"
        done
      fi
    fi
    # OSD (ref/osd/expected.sh flow): the same list, this platform's CLI
    RR=$OUT/refroot
    if [ -f "$REF/osd/expected/list.txt" ] && [ -f "$REF/qa/tessdata/fast/osd.traineddata" ]; then
      mkdir -p "$RR/osd/expected"
      for e in "$REF"/*; do
        n=$(basename "$e")
        case "$n" in osd | dumps*) continue ;; esac
        ln -sfn "$e" "$RR/$n"
      done
      for e in "$REF"/osd/*; do
        n=$(basename "$e")
        [ "$n" = expected ] || ln -sfn "$e" "$RR/osd/$n"
      done
      cp "$REF/osd/expected/list.txt" "$RR/osd/expected/list.txt"
      while read -r f b; do
        tesseract "$REF/$f" - --psm 0 --tessdata-dir "$REF/qa/tessdata/fast" >"$RR/osd/expected/$b" 2>/dev/null
      done <"$RR/osd/expected/list.txt"
    fi
    # langqa subset (tests/langqa.rs SUBSET + RTL): tessocr PSM 13/7
    QO=$OUT/qa
    if [ -d "$REF/qa/langimg" ]; then
      mkdir -p "$QO"
      ln -sfn "$REF/qa/tessdata" "$QO/tessdata"
      ln -sfn "$REF/qa/langimg" "$QO/langimg"
      LQ="fast:eng best:eng fast:tur best:tur fast:deu fast:vie best:vie fast:rus best:ell fast:kat best:hye fast:amh
        fast:tam best:tel fast:kan best:mal fast:guj fast:sin fast:chr best:iku fast:script/Latin best:script/Cyrillic
        best:chi_sim fast:kor fast:jpn_vert best:lao"
      for k in fast best; do for l in ara heb fas div pus snd syr uig urd yid script/Arabic script/Hebrew script/Syriac script/Thaana; do
        LQ="$LQ $k:$l"
      done; done
      for kl in $LQ; do
        k=${kl%%:*}
        l=${kl#*:}
        u=${l//\//_}
        [ -f "$REF/qa/tessdata/$k/$l.traineddata" ] && [ -d "$REF/qa/langimg/$u" ] || continue
        mkdir -p "$QO/langres/$k"
        for p in 13 7; do
          "$BIN/tessocr" "$REF/qa/tessdata/$k" "$l" $p 1 "$REF/qa/langimg/$u"/*.png >"$QO/langres/$k/$u.t$p.tsv" 2>/dev/null
        done
      done
    fi
    note expect "io $(ls "$IO/dumps" 2>/dev/null | grep -c pages) + jp2 $(ls "$IO/jp2/dumps" 2>/dev/null | grep -c pages) files, osd $(cat "$RR/osd/expected/list.txt" 2>/dev/null | wc -l), langres $(ls "$QO"/langres/*/*.t13.tsv 2>/dev/null | wc -l)"
    ;;
  test)
    # if the expect step ran, this platform's expectations (osd/io/jp2/langqa), otherwise those in $REF
    TR=$REF
    [ -d "$OUT/refroot" ] && TR=$OUT/refroot
    EXTRA_ENV=()
    [ -d "$OUT/io" ] && EXTRA_ENV+=(TESSEROXIDE_IO_REF="$OUT/io" TESSEROXIDE_JP2_REF="$OUT/io/jp2")
    [ -d "$OUT/qa" ] && EXTRA_ENV+=(TESSEROXIDE_QA="$OUT/qa")
    # also io::tests (Leptonica/Tesseract image reader builds), with known library version differences
    IOSKIP=(--skip io::tests::leptonica_corpus --skip io::tests::tesseract_input_corpus)
    (cd "$REPO" && env TESSEROXIDE_FLOAT_TOL=0 TESSEROXIDE_REF="$TR" TESSEROXIDE_REF_DUMPS="$OUT" ${EXTRA_ENV[@]+"${EXTRA_ENV[@]}"} \
      cargo test --release --no-fail-fast -- "${IOSKIP[@]}" 2>&1 | tee "$OUT/cargo_test.log" |
      grep -aE "^test |test result|bit-exact|DIFF|fail|panicked|corpus|same")
    r=$(grep -c "^test result: ok" "$OUT/cargo_test.log")
    f=$(grep -c "^test result: FAILED" "$OUT/cargo_test.log")
    # a build error yields no "test result" lines at all: treat "nothing ran" as a failure, not a pass
    if [ "$f" != 0 ] || [ "$r" = 0 ] || grep -qE "^error(\[E[0-9]+\])?:" "$OUT/cargo_test.log"; then FAIL=1; fi
    note test "cargo test --release (TESSEROXIDE_FLOAT_TOL=0, io builds excluded): ok=$r FAILED=$f"
    # image reader builds; if files/ fails, files2/ was not checked, so the TIFF variants (t2_*) are run separately
    (
      cd "$REPO" && env ${EXTRA_ENV[@]+"${EXTRA_ENV[@]}"} cargo test --release -q --lib io:: -- --nocapture --test-threads=1 \
        >"$OUT/io_test.log" 2>&1
      env ${EXTRA_ENV[@]+"${EXTRA_ENV[@]}"} TESSEROXIDE_IO_ONLY=t2_ cargo test --release -q --lib io::tests -- --nocapture \
        --test-threads=1 2>&1 | grep -aE "files2|^  DIFF" >>"$OUT/io_test.log"
    )
    # -a: the DIFF lines show the start of the dumps, which can hold binary bytes; grep would print no line at all
    grep -aE "corpus|cdumps" "$OUT/io_test.log"
    # Known: this distribution's library versions are older than Homebrew's -> feature difference (not numeric):
    #   *_ll_* / *lossless*: libjpeg-turbo < 3.0 cannot read lossless JPEG (SOF3)
    #   t2_ycbcr_tiny*: libtiff < 4.7 reads very small subsampled YCbCr, 4.7 rejects it
    KNOWN='_ll_|lossless|t2_ycbcr_tiny'
    kn=$(grep -a "^  DIFF" "$OUT/io_test.log" | grep -acE "$KNOWN")
    un=$(grep -a "^  DIFF" "$OUT/io_test.log" | grep -avcE "$KNOWN")
    grep -a "^  DIFF" "$OUT/io_test.log" | grep -avE "$KNOWN" | head -10
    [ "$un" = 0 ] || FAIL=1
    note io "$(grep -aE "corpus|cdumps" "$OUT/io_test.log" | tr '\n' ';') known version difference: $kn, unexpected: $un"
    ;;
  corpus)
    # ref/check_corpus.sh equivalent: Tesseract PSM13 (this platform) text == tesseroxide (without crop)
    C=$REF/corpus
    [ -d "$C" ] || C=$REF/data/corpus
    cbuild --bin ocr || {
      note corpus "build ERROR"
      FAIL=1
      continue
    }
    mkdir -p "$OUT/corpus"
    for L in eng tur; do
      ls "$C"/$L*.png >/dev/null 2>&1 || continue
      [ -s "$OUT/corpus/t13$L.txt" ] || "$BIN/tessocr" "$TD/fast" "$L" 13 1 "$C"/$L*.png >"$OUT/corpus/t13$L.txt" 2>/dev/null
      TIGHT=0 REPS=1 "$R/ocr" "$TD/fast/$L.traineddata" "$C"/$L*.png >"$OUT/corpus/r0$L.txt" 2>/dev/null
      eq=$(paste "$OUT/corpus/r0$L.txt" "$OUT/corpus/t13$L.txt" | awk -F'\t' -f "$REPO/harness/psm13cmp.awk")
      note "corpus-$L" "PSM13==Rust $eq"
      case "$eq" in "$(echo "$eq" | cut -d/ -f2)/"*) ;; *) FAIL=1 ;; esac
    done
    ;;
  crop)
    # PSM 7 crop boxes (textord + GetRectImage): Tesseract ≡ tesseroxide tight crop
    cbuild --bin ocr || {
      note crop "build ERROR"
      FAIL=1
      continue
    }
    C=$REF/corpus
    [ -d "$C" ] || C=$REF/data/corpus
    for L in eng tur; do
      # shellcheck disable=SC2046
      imgs=$(
        ls "$C"/$L*.png "$REPO"/tests/data/$L*.png 2>/dev/null
        [ $L = eng ] && ls "$REPO"/tests/data/{hard,sc}*.png "${DATA:-$REF/data}"/{line,hard,sc}[0-9]*.png 2>/dev/null
      )
      # shellcheck disable=SC2086
      res=$(TD=$TD R=$R OUT=$OUT/crop-$L LANG_=$L BIN=$BIN bash "$HERE/cropbox.sh" $imgs | tee "$OUT/crop-$L.log" | tail -1)
      grep DIFF "$OUT/crop-$L.log" | head -5 || true
      note "crop-$L" "$res"
      case "$res" in *": "*/*)
        a=${res##*: }
        [ "${a%/*}" = "${a#*/}" ] || FAIL=1
        ;;
      esac
    done
    ;;
  page)
    # Page end to end (ref/layout/runauto.sh + rendcmp.py flow): PSM 3/4/6/11, txt/tsv/hocr/box byte by byte
    clitd
    cbuild --example pagedump || {
      note page "build ERROR"
      FAIL=1
      continue
    }
    LY=$REF/layout
    C=$REF/corpus
    [ -d "$C" ] || C=$REF/data/corpus
    for p in ${PAGE_PSMS:-3 4 6 11}; do
      for L in eng tur eng+tur; do
        case $L in
        eng) imgs=$(ls "$LY"/img/*.png "$LY"/lf_imgs/*.png "$LY"/tf_imgs/*.png "$LY"/para_imgs/*.png "$LY"/hard/eng*.png "$C"/eng*.png 2>/dev/null) ;;
        tur) imgs=$(ls "$LY"/hard/tur*.png "$C"/tur*.png 2>/dev/null) ;;
        # language choice per word, also where one of the languages recognizes nothing (lf_imgs: tables, frames, photos)
        *) imgs=$(ls "$LY"/img/*.png "$LY"/lf_imgs/*.png "$LY"/hard/*.png 2>/dev/null) ;;
        esac
        [ -n "$imgs" ] || continue
        # shellcheck disable=SC2086
        res=$(TESS=$(command -v tesseract) PAGEDUMP=$R/examples/pagedump TD=$CTD OUT=$OUT JOBS=${JOBS:-4} \
          python3 "$HERE/rendcmp.py" --psm "$p" --lang $L --fmt txt,tsv,hocr,box $imgs | tee "$OUT/page-psm$p-$L.log" | tail -1)
        grep -E "^(DIFF|ERROR)" "$OUT/page-psm$p-$L.log" | head -5
        note "page-psm$p-$L" "${res#== }"
        grep -qE "^(DIFF|ERROR)" "$OUT/page-psm$p-$L.log" && FAIL=1
      done
    done
    ;;
  cli)
    # scripts/cli_compare.sh: tesseroxide CLI ↔ Tesseract CLI (text scenarios + output files + formats)
    clitd
    cbuild --bin tesseroxide || {
      note cli "build ERROR"
      FAIL=1
      continue
    }
    C=$REF/corpus
    [ -d "$C" ] || C=$REF/data/corpus
    PG=$REF/pytess_src/pytesseract/tests/data
    TESSDATA_PREFIX=$CTD PATH="$(dirname "$(command -v tesseract)"):$PATH" bash "$REPO/scripts/cli_compare.sh" "$R/tesseroxide" "$C" "$PG" >"$OUT/cli.log" 2>&1
    grep -vE "^ " "$OUT/cli.log"
    note cli "$(grep -cE ': (SAME|([0-9]+)/\2)$' "$OUT/cli.log") full / $(grep -cE '^[^ =].*: ' "$OUT/cli.log") scenarios"
    ;;
  bench)
    # Speed claim (roadmap 5.x): tesseroxide ↔ Tesseract, same corpus on the same machine (scripts/bench.sh).
    # If it stays below MIN_SPEEDUP (default 2.0) the step is counted as failed. The numbers are written to $OUT/bench.tsv
    # (machine-readable) and $OUT/bench.log.
    cbuild --bin ocr || {
      note bench "build ERROR"
      FAIL=1
      continue
    }
    C=$REF/corpus
    [ -d "$C" ] || C=$REF/data/corpus
    # bench.sh takes models as $BF/<language>.traineddata (default $REF/tessdata/fast)
    BF=$TD/fast
    [ -f "$BF/eng.traineddata" ] || BF=$TD
    BENCH_OUT=$(MIN_SPEEDUP=${MIN_SPEEDUP:-2.0} BENCH_TSV="$OUT/bench.tsv" TD=$BF BIN=$BIN CORPUS=$C \
      REPS=${BENCH_REPS:-3} THREADS=${BENCH_THREADS:-$NCPU} LANGS=${LANGS:-eng tur} \
      bash "$REPO/scripts/bench.sh" 2>&1 | tee "$OUT/bench.log") || FAIL=1
    if [ ! -s "$OUT/bench.tsv" ]; then
      note bench "ERROR (no measurement produced)"
      FAIL=1
      continue
    fi
    printf '%s\n' "$BENCH_OUT" | sed -n '1,3p;/^speedup/p'
    note bench "$(printf '%s' "$BENCH_OUT" | sed -n 's/^speedup //p' | tr '\n' ';' | sed 's/;$//') (MIN_SPEEDUP=${MIN_SPEEDUP:-2.0})"
    ;;
  layers)
    LD=$REF/layers/tools-$PLAT/layerdump
    [ -x "$LD" ] || {
      note layers "skipped (no layerdump)"
      continue
    }
    cbuild --bin layercmp || {
      note layers "build ERROR"
      FAIL=1
      continue
    }
    L=$REF/layers
    LO=$OUT/layers
    mkdir -p "$LO"
    GRAY="$L/img/eng000.png $L/img/eng001.png $L/img/tur002.png $L/img/eng003.png"
    COLOR="$L/img/c_eng000.png $L/img/c_eng001.png $L/img/c_tur002.png"
    ok=0
    tot=0
    for m in "$L"/models/*.traineddata; do
      n=$(basename "$m" .traineddata)
      case "$n" in color*) IMGS="$COLOR" ;; *) IMGS="$GRAY $L/img/c_eng001.png" ;; esac
      rm -f "$LO/$n"*.in "$LO/$n"*.out
      # shellcheck disable=SC2086
      "$LD" "$m" "$LO/$n" $IMGS >"$LO/$n.log" 2>&1 || {
        echo "$n: layerdump ERROR"
        continue
      }
      P=$(ls "$LO/$n"[0-9][0-9].in | sed 's/\.in$//')
      # shellcheck disable=SC2086
      res=$("$R/layercmp" "$m" $P -- $IMGS | tail -1)
      echo "$n: $res"
      tot=$((tot + 1))
      case "$res" in *"bit-exact"*true* | *"all_bit_exact=true"*) ok=$((ok + 1)) ;; esac
    done
    [ "$ok" = "$tot" ] || FAIL=1
    note layers "bit-exact $ok/$tot"
    ;;
  *)
    echo "unknown step: $step"
    exit 2
    ;;
  esac
done
exit $FAIL
