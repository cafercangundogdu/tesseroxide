# harness — reference tools, test data and verification

This directory contains the tools that verify tesseroxide runs **bit-exact** with Tesseract 5.5.x.
Reference data (models, images, dumps) is **not committed** to the repo; by default it is kept in the
`ref/` directory next to the repo root (the tools also look for it in parent directories):

```
ref/
  tesseract/        Tesseract 5.5.x source (for internal headers)
  build/            cmake Release build: libtesseract.a, config_auto.h, include/tesseract/version.h
  bin/              harness/build.sh output: dump2, beam, bench, tessocr
  tessdata/{fast,best}/{eng,tur}.traineddata
  data/             gen.py + gen_tests.py output (line*, hard*, sc*, page, corpus/)
  dumps/            verify.sh output (reference dumps + summary.tsv)
```

All scripts run on macOS (arm64, Homebrew) and Linux; paths can be overridden with environment variables.

## Tools

| File | Purpose |
|---|---|
| `dump2.cpp` | with `LSTMRecognizer::RecognizeLine`, dumps the network input (`.in`, int8/f32) and the softmax output (`.out`); Tesseract preprocessing/forward timings |
| `beam.cpp` | softmax (`.out`) + `RecodeBeamSearch` results (`.beam`: dictionary-free/dictionary labels, x's, unichar ids, certs, ratings, words, permuter). `INV=0.7` enables the inverted-color attempt |
| `tessocr.cpp` | per-line text with `TessBaseAPI` (`file<TAB>text`), p50 to stderr |
| `bench.cpp` | `TessBaseAPI` latency (p50/p90) + CER |
| `build.sh` | builds the four tools above against `libtesseract.a` + Leptonica |
| `gen.py`, `gen_tests.py`, `fonts.py` | deterministic synthetic test data |
| `verify.sh` | produces the dumps, runs the Rust comparison binaries, writes `summary.tsv` |
| `cer.py` | CER for a `file<TAB>text` list (against the adjacent `.gt`) |
| `../scripts/fetch_models.sh` | downloads tessdata_fast + tessdata_best eng/tur, compares with the system models |
| `../scripts/bench.sh` | tesseroxide vs Tesseract p50/p90 and 1/N thread throughput |

## 1. Preparation

```bash
# Static library with Tesseract internal APIs (once; if ref/build is missing):
cmake -S ref/tesseract -B ref/build -DCMAKE_BUILD_TYPE=Release -DBUILD_TRAINING_TOOLS=OFF \
      -DGRAPHICS_DISABLED=ON -DOPENMP_BUILD=OFF
make -C ref/build -j libtesseract

# Reference tools (default output: ref/bin)
harness/build.sh                    # or: harness/build.sh /other/dir
#   env: TESS_SRC, TESS_BUILD, BIN, CXX, EXTRA_LIBS

# Models -> ref/tessdata/{fast,best}
scripts/fetch_models.sh             # or: scripts/fetch_models.sh /target
```

`build.sh` compiles with C++20 (Tesseract 5.5 headers need C++20 for `constexpr`), uses
`ref/build/config_auto.h` with `HAVE_CONFIG_H` and adds libtesseract.a's dependencies (libarchive, libcurl,
libtiff, OpenMP/Accelerate if needed) according to `config_auto.h` / `CMakeCache.txt`. `bench` and
`tessocr` also link against the same static library instead of the system `libtesseract.dylib`.

Homebrew's `/opt/homebrew/share/tessdata/{eng,tur}.traineddata` files are **byte-by-byte identical to
tessdata_fast** (`fetch_models.sh` reports this).

## 2. Test data

```bash
python3 harness/gen.py      ref/data        # page.png + line00..19.png (seed 1)
python3 harness/gen_tests.py ref/data       # hard*, sc*, corpus/ (seed 7, 3, 11)
#   --sets hard,sc,corpus   --corpus-n 60
```

- `line*` — 20 clean English lines (sans 28 px)
- `hard*` — 12 hard Turkish lines: 14–60 px, blurry / noisy / inverted
- `sc*` — heights that force Leptonica `pixScale` branches: 9→4×, 18→2×, 72→0.5, 144→0.25,
  288→0.125, 100/57 area-map, 30/37 LI+sharpen, 20 LI
- `corpus/` — eng + tur, 60 lines each (blur, noise, JPEG, inverted, low contrast); the same generator as
  `ref/corpus/gen.py` — reproduces `ref/corpus` byte-by-byte on macOS

Fonts are resolved by `fonts.py`: on macOS `/System/Library/Fonts/Supplemental` (Arial, Times New Roman,
Courier New, Georgia, Verdana…), on Linux DejaVu; it can be changed with `TESSEROXIDE_FONT_DIR`. Generation
is deterministic on the same machine; across platforms the images differ because of font differences — that
is why reference dumps are always regenerated from the images on that machine.

## 3. Verification

```bash
harness/verify.sh
#  env: REF TD BIN DATA OUT R  MODELS="fast best" LANGS="eng tur" SETS="line hard sc"
#       SKIP_REF=1 (do not regenerate the dumps)  SKIP_CORPUS=1  SKIP_BUILD=1
```

Steps (for every model × language × set):

0. Reference dumps: `dump2` → `fNN.in/.out`, `beam` → `bNN.beam/.out`, `INV=0.7 beam` → `eNN.beam`;
   the image order is in `list.txt`
1. **forward** — `compare`: runs the Rust forward pass from Tesseract's input tensor, compares the softmax
2. **preprocessing** — `prepcmp`: PreScale + pixScale + FromPix output against `.in`
3. **beam** — `beamcmp`: beam on Tesseract's softmax (dictionary-free + dictionary) + words + permuter
4. **end to end** — `linecmp`: image → words + certainty bits (invert 0.7, no crop)
5. **corpus** — `tessocr` PSM 13 text ≡ Rust (no crop); PSM 7 and Rust tight-crop CER

Results are written to the screen and to `$OUT/summary.tsv`; details in `$OUT/<m>/<lang>/<set>/*.txt`.

`docker/ref_suite.sh` (Docker and CI) adds `$OUT/env.txt` (OS, compiler and its default `-march`, CPU flags, the
per-file flags of Tesseract's dot-product sources, `tesseract --version` SIMD lines, `pagedump simd` = the paths
tesseroxide chose), `$OUT/forward_matrix.tsv` when the best-model forward is not bit-exact (which
`TESSEROXIDE_X86_MARCH` × `TESSEROXIDE_DOTPRODUCT` × `TESSEROXIDE_X86_DOT_TAIL` combination reproduces the
reference) and `$OUT/diffs/psm<N>_<lang>/` (unified Tesseract → tesseroxide diffs of the first `DIFFS`=3
differing pages per format). On x86-64 it sets `TESSEROXIDE_X86_MARCH=x86-64-v3` when `$CC` targets FMA by
default (Ubuntu 26.04 amd64v3 GCC), since a Tesseract built with that compiler contracts multiply-adds.

### Dump formats

- `.in`: `i32 h, w, c, int_mode` + body (`i8` if int_mode, else `f32`), `[t][c]`, `t = y*w + x`
- `.out`: `i32 width, class` + `f32` softmax `[t][class]`
- `.beam`: per line `key value...` — `{nodict,dict}.{labels,lx,ids,certs,ratings,xcoords}`,
  `words a|b|c`, `wordperm p1 p2 ...` (floats `%.9g`, read back bit-exact)

## 4. Cargo tests

```bash
cargo test                                             # units + fixture (+ reference tests are skipped)
TESSEROXIDE_REF=$PWD/../ref cargo test --release            # including the reference tests
TESSEROXIDE_REF=... TESSEROXIDE_REF_DUMPS=.../dumps-nofma cargo test --release --test reference
TESSEROXIDE_IO_REF=$PWD/../ref/io cargo test --release --lib io::   # image readers vs Leptonica dumps
```

- `tests/units.rs` — needs no data: TRand sequence, Tanh/Logistic golden bits (from C++), SIMD ≡ scalar,
  quantize/rounding, softmax, Reader, corrupted model error
- `tests/fixtures.rs` — `tests/data/` (22 PNG, ~290 KB) + `expected.tsv` (Tesseract 5.5.3 PSM 13 text, unchanged in 5.5.4);
  only the system tessdata (`TESSDATA_PREFIX`, Homebrew, `/usr/share/tesseract-ocr/5/tessdata`) is required,
  otherwise it is skipped. It is text-level (certainty bits are platform-dependent, see FMA below)
- `tests/multilang.rs` — `-l eng+tur` on words that one of the languages cannot read (Tesseract 5.5.4 text);
  needs the eng and tur models of the system tessdata, otherwise it is skipped
- `tests/reference.rs` — with `TESSEROXIDE_REF`: forward (fast bit-exact, best `TESSEROXIDE_FLOAT_TOL`=1e-4),
  preprocessing, beam, end to end, PSM 13 corpus. `--release` is recommended for speed
- the tesseroxide API is used only in `tests/common/mod.rs`; if the API changes, only that file is adapted.

## 5. Speed

```bash
scripts/bench.sh            # env: REF TD BIN CORPUS LANGS REPS THREADS PSMS
```

tesseroxide: per-line p50/p90 (single thread, tight crop) + 1/N thread throughput with `recognize_lines`.
Tesseract: reused `TessBaseAPI` PSM 7/13 p50/p90; N threads = N parallel processes
(`OMP_THREAD_LIMIT=1`), model load time is subtracted.

## arm64 note: FMA (fp-contract) and bit-exactness

Apple clang (and clang/gcc targeting aarch64 on Linux) compiles with `-ffp-contract=on` by default;
because FMA is always available on arm64, some of Tesseract's float expressions turn into **single-rounded
`fmadd`**. On x86 (without `-march=native`) no FMA is generated. The places that contract on the inference
path (verified against the disassembly of ref/build and Homebrew `libtesseract.dylib`):

| Tesseract source | expression | tesseroxide equivalent |
|---|---|---|
| `src/lstm/functions.h:56` `Tanh()` (and its `Logistic()` counterpart) | `i0 + (i1 - i0) * (x - index)` | `src/act.rs` `lookup()` (+ SIMD versions) |
| `src/lstm/functions.h:231` `MultiplyAccumulate()` ← `lstm.cpp:442` | `out[i] += u[i] * v[i]` (LSTM cell state) | `src/forward.rs` `step()`: `s += c * ig` |

Effect: on arm64 (with the default Tesseract build) the softmax differs from the first time step on in ~5%
of lines with fast models (the text stays identical). Verification:

- When Tesseract is compiled with `-ffp-contract=off` (`ref/build-nofma`), tesseroxide is **completely** bit-exact:
  ```bash
  cmake -S ref/tesseract -B ref/build-nofma -DCMAKE_BUILD_TYPE=Release -DBUILD_TRAINING_TOOLS=OFF \
        -DGRAPHICS_DISABLED=ON -DOPENMP_BUILD=OFF -DCMAKE_CXX_FLAGS=-ffp-contract=off
  make -C ref/build-nofma -j libtesseract
  TESS_BUILD=ref/build-nofma harness/build.sh ref/bin-nofma
  BIN=ref/bin-nofma OUT=ref/dumps-nofma SKIP_CORPUS=1 harness/verify.sh
  ```
- Writing those two places with `mul_add` on the Rust side (`(i1 - i0).mul_add(x - index as f32, i0)` and
  `c.mul_add(ig, st[i] * f)`) also makes fast 176/176 bit-exact against the default arm64 Tesseract
  (verified with an experimental patch; `src/` is not this directory's responsibility).

## QA: all languages, fuzzing, real data (roadmap 1.5, 1.6, 6.1)

The data is kept outside the repo, under `ref/qa/`.

| Command | Purpose | Output |
|---|---|---|
| `scripts/fetch_all_models.sh` | the whole tessdata_fast + tessdata_best repos (~2.4 GB) | `ref/qa/tessdata/{fast,best}` |
| `scripts/langqa.sh [lang...]` | 5 synthetic lines per model (`harness/langgen.py`, model dictionary + macOS font, PIL+raqm); tesseroxide (`examples/langqa`) ↔ `tessocr` PSM 13 and PSM 7 | `ref/qa/lang_report.md`, `lang_summary.tsv` |
| `TESSEROXIDE_QA=ref/qa cargo test --release --test langqa` | fixed subset equality (26 models), known differences; with `TESSEROXIDE_QA_FULL=1` all models are loaded | |
| `SECS=1500 JOBS=2 scripts/fuzz.sh [target...]` | cargo-fuzz (nightly) targets, fork mode | `ref/qa/fuzz-crashes/<target>/` |
| `scripts/fuzz_triage.sh` | groups crash files by signature, copies the smallest ones to `min/` | `ref/qa/fuzz-crashes/triage.tsv` |
| `scripts/realbench.sh [line\|page] [set...]` | FUNSD / tesseract-ocr/test line crops: tesseroxide (`examples/realbench`) ↔ `tessocr` PSM 7; identical text, CER, timing (`page` mode: TODO) | `ref/qa/realdata/crops/<set>/diff.tsv` |

`langreport.py` difference classes: `rtl-order` (tesseroxide emits the RTL line in visual order, Tesseract
in reading order), `cfg-piws` / `cfg-blacklist` / `cfg-sublangs` (config embedded in the traineddata:
`preserve_interword_spaces`, `tessedit_char_blacklist`, `tessedit_load_sublangs`), `psm7-crop-*`
(identical at PSM 13, different at PSM 7: crop/textord units).
