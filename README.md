# tesseroxide

A pure-Rust port of the [Tesseract](https://github.com/tesseract-ocr/tesseract) 5 OCR engine (LSTM). It reads
Tesseract's `.traineddata` models and reproduces Tesseract's results — page layout analysis, line recognition,
image decoding and every output format — without linking Tesseract, Leptonica or any C image library. It
ships as a Rust library, a Tesseract-compatible command line (`tesseroxide`, short name `tox`), a C library
with Tesseract's `capi.h` interface, and a Python module with a pytesseract-like API.

Status: version 0.1.0. The library and the command line are on crates.io; the C library and the Python package are
built from source (see [Installation](#installation)). Compatibility target: **Tesseract 5.5.4** with **Leptonica 1.87**. Changes are
listed in [CHANGELOG.md](CHANGELOG.md); the detailed project status is in [roadmap.md](roadmap.md).

## How "identical to Tesseract" is meant

The project's goal is that a user cannot tell tesseroxide's output from Tesseract's. Every claim of equality in
this README means an exact comparison — bytes for output files, bits for pixels and network values — against
Tesseract / Leptonica 1.87 on the reference sets named next to it, not a similarity score. Most reference sets
were recorded against Tesseract 5.5.3; the 5.5.3 → 5.5.4 changes were ported and checked separately
([docs/upstream-5.5.4.md](docs/upstream-5.5.4.md)): on a matrix of 209 CLI jobs over Tesseract's test images
(PSM 0/1/3/4/6/11/12, English, Hebrew, Arabic, Hindi and language mixes) the txt, TSV, hOCR, ALTO, PAGE XML
and box-format outputs and the exit codes are identical to Tesseract 5.5.4 (Homebrew, macOS arm64). Within that:

- **Platforms compared:** macOS arm64, Linux arm64 and Linux x86-64. Parity with a Windows build of Tesseract
  has not been established; only the unit tests run there (see [Platforms and SIMD](#platforms-and-simd)).
- **Line recognition** (network, beam search, dictionaries) is bit-exact with `tessdata_fast` (int8) models on
  these three platforms. With `tessdata_best` (float) models it is bit-exact on arm64 (clang and GCC builds) and
  on Linux x86-64 against GCC builds (x86-64 builds on the AVX2 and AVX-512 paths, x86-64-v3 builds on the AVX2
  path; a v3 build has not yet been compared on AVX-512 hardware). Tesseract's own results depend on how it was
  compiled (FMA contraction, the C++ standard library's `std::sort`, GCC's dot-product code, on x86-64 the
  `-march` level); tesseroxide follows the toolchain Tesseract is normally built with on each target (libc++ on
  Apple/Android/FreeBSD, libstdc++ on Linux, MSVC STL on Windows; the baseline x86-64 ISA). Against a differently
  built Tesseract the text stays the same but float outputs (best-model network values, TSV confidences) can
  differ in the last bits: e.g. a Tesseract compiled for x86-64-v3, as Ubuntu 26.04's `amd64v3` GCC does by
  default, needs `TESSEROXIDE_X86_MARCH=x86-64-v3`.
- **Page layout, OSD, image readers and renderers** were compared on the reference sets recorded in
  [roadmap.md](roadmap.md) (e.g. PSM 3/4/6/11 on 304 English and 120 Turkish pages; 283 + 168 + 2883 image
  files against Leptonica dumps; pytesseract's test suite) on macOS arm64 and in Linux arm64/x86-64 Docker
  images. Results on other inputs are expected but not guaranteed to match: the port follows Tesseract's code,
  and differences found so far were fixed, not tolerated.
- **Image decoding** reproduces the library versions Leptonica 1.87 was tested with (libjpeg-turbo 3.x,
  libtiff 4.7.2, zlib 1.2.12, OpenJPEG 2.5.4, libwebp). A Tesseract linked against older system libraries may
  decode some damaged files differently (observed with Ubuntu's libjpeg-turbo/libtiff on 16 corrupt files).
- **Single-line crop:** on a set of deliberately hard synthetic lines (skew, neighbouring line fragments,
  speckle) the PSM 7 crop matched Tesseract on 57/60 English lines when last tabulated (see
  [Line accuracy](#line-accuracy)); on real line crops (FUNSD) 97–98 % of lines gave identical text in an early
  measurement. Page-mode results are the ones listed above.
- **Known, accepted differences:** best models at PSM 7 on `chi_sim_vert` / `chi_tra_vert` (one line each of
  800); the error path of the PDF renderer leaves a different partial
  file. (The PAGE XML difference recorded against 5.5.3 — RTL line polygons, where 5.5.3 read freed memory — does
  not apply to 5.5.4, which fixed that bug; RTL PAGE XML is identical to 5.5.4 in the matrix above.)
- **Known differences not yet fixed:**
  - 16-bit images: Tesseract thresholds a 16 bpp image as two 8-bit channels, tesseroxide uses the high byte
    only. Ordinary 16-bit scans give identical results (8/8 checked); a degenerate file whose high bytes are
    all zero does not;
  - with OEM 0/2 on an LSTM-only model Tesseract fails because the legacy components are missing, while
    tesseroxide recognizes with LSTM (see "Not supported");
  - 178 parameters that Tesseract uses outside the legacy engine, mostly in the page layout, are accepted but not
    implemented, for example `textord_tabfind_find_tables`, `paragraph_text_based` and `tessedit_write_images`. The
    command line names them on stderr when they are set to another value than their default. The list, and the
    values for which an applied parameter gives a different result, are in [docs/parameters.md](docs/parameters.md);
  - `-c tessedit_pageseg_mode=2` together with TSV/hOCR/PDF output: Tesseract 5.5.4 crashes after writing the
    header, tesseroxide writes the complete output (plain `--psm 2` behaves as in Tesseract).

## What is supported

| area | supported |
|---|---|
| Recognition | LSTM engine (OEM 1/3; OEM 0/2 fall back to LSTM with a warning), all tessdata_fast / tessdata_best models (321 load), multiple languages (`-l eng+tur`), embedded sub-languages, user words/patterns, character white/black lists, `lstm_choice_mode`, RTL and bidirectional text |
| Page segmentation | PSMs 0–13: automatic layout analysis (columns, tables, images, paragraphs; CJK and vertical text, Devanagari), single block/line/word/char, sparse text, OSD-assisted PSM 1/12 |
| Zone files | UNLV `.uzn` zone files next to the input image (every PSM except 1–3), as in Tesseract |
| Orientation and script detection | PSM 0 and `image_to_osd` with `osd.traineddata` (port of the legacy classifier's OSD subset) |
| Binarization | Tesseract Otsu, Leptonica Otsu, Sauvola (`thresholding_method` 0/1/2) |
| Input formats | PNG, JPEG (sequential/progressive, Huffman/arithmetic, lossless), TIFF (multi-page, BigTIFF; none, LZW, Deflate, PackBits, CCITT G3/G4, JPEG, ZSTD, LZMA), BMP, PNM/PAM, GIF, WebP, JPEG 2000 (JP2/J2K incl. HTJ2K, 8 bit); image lists |
| Output formats | txt, TSV, hOCR, ALTO, PAGE XML, box, lstmbox, wordstrbox, searchable PDF |
| Parameters | all 633 parameters of Tesseract 5.5.4 are accepted (`-c name=value`, config files) and listed by `--print-parameters`; 77 are applied, training modes and UNLV output (5) end in an error, the others have no effect ([docs/parameters.md](docs/parameters.md)) |
| Interfaces | Rust library, CLI (`tesseroxide` / `tox`), C ABI (125 of the 140 `capi.h` functions; the other 15 exported as stubs), Python |
| Throughput | in-page threads, page-parallel batch mode (`--jobs`), one shared model per process |

**Not supported:**
- the legacy (non-LSTM) OCR engine — only the classifier subset needed for OSD is ported;
- training tools (`lstmtraining`, `combine_tessdata`, …); use Tesseract to train;
- UNLV output; in the C ABI also layout-only `AnalyseLayout`, the functions that return Leptonica
  `Boxa`/`Pixa`/`Pix` objects, and cancellation/deadlines through the progress monitor (see
  [capi/README.md](capi/README.md));
- JPEG 2000 above 8 bits, tiled TIFF, animated WebP, multi-frame GIF — Leptonica rejects these as well, and
  tesseroxide reports the same errors; 12/16-bit and hierarchical JPEG;
- images over 32767 pixels per side, as in Tesseract. The Rust API's default options stop at 50 million pixels
  (A3 at 600 dpi has 70 million); `Options::max_input_pixels` changes that;
- reading PDF input (Tesseract does not either).

## Installation

Rust 1.89 or newer. The release profile uses fat LTO (a release build takes a few minutes).

```sh
cargo install tesseroxide                   # installs the commands `tesseroxide` and `tox`
cargo add tesseroxide                       # or: use it as a library
```

Compiled archives with the commands and the C library are attached to the
[GitHub releases](https://github.com/cafercangundogdu/tesseroxide/releases):

| system | archive |
|---|---|
| Linux x86-64, glibc 2.35 or newer | `…-x86_64-unknown-linux-gnu.tar.gz` |
| Linux x86-64, any distribution (static; C library as `.a` only) | `…-x86_64-unknown-linux-musl.tar.gz` |
| Linux arm64, glibc 2.35 or newer | `…-aarch64-unknown-linux-gnu-pgo.tar.gz` |
| macOS, Apple silicon | `…-aarch64-apple-darwin-pgo.tar.gz` |
| macOS, Intel | `…-x86_64-apple-darwin.tar.gz` |
| Windows x86-64 | `…-x86_64-pc-windows-msvc.zip` |

The macOS files are not notarized: after a download with a browser, run
`xattr -dr com.apple.quarantine <unpacked directory>` once.

The C library and the Python package can also be built from source:

```sh
git clone https://github.com/cafercangundogdu/tesseroxide && cd tesseroxide
cargo build --release -p tesseroxide-capi   # target/release/libtesseroxide_c.{so,dylib,dll,a}
pip install maturin && maturin build --release -m python/Cargo.toml   # Python wheel in target/wheels/
```

Pure Rust; no C compiler or system library is needed.

### Models

Models are **not bundled**. Use the language data of an installed Tesseract (`apt install tesseract-ocr-eng`,
`brew install tesseract`, …) or download `.traineddata` files from
[tessdata_fast](https://github.com/tesseract-ocr/tessdata_fast) /
[tessdata_best](https://github.com/tesseract-ocr/tessdata_best) (and `osd.traineddata` for orientation
detection). The tessdata directory is found like Tesseract finds it (`src/tessdata.rs`):

1. `--tessdata-dir DIR` (CLI, Python `config`) or the `datapath` argument of `Init` (Rust/C);
2. `TESSDATA_PREFIX` — the tessdata directory itself, as in Tesseract 4+;
3. on Windows, `tessdata\` next to the executable;
4. a prefix compiled in with `TESSEROXIDE_TESSDATA_PREFIX=<prefix>` at build time (`<prefix>/tessdata/`);
5. tesseroxide extension: the first existing of `/usr/share/tesseract-ocr/5/tessdata`,
   `/usr/share/tesseract-ocr/4.00/tessdata`, `/usr/share/tessdata`, `/usr/local/share/tessdata`,
   `/opt/homebrew/share/tessdata`, `/opt/local/share/tessdata`, and on Windows
   `C:\Program Files\Tesseract-OCR\tessdata`;
6. otherwise the current directory.

The Rust line/page API (`Engine::load`) takes a path to a `.traineddata` file directly.

## Usage

### Command line

`tesseroxide` and `tox` are the same program and accept Tesseract's command line:

```sh
tox page.png stdout                         # text of a page (PSM 3) to stdout
tox page.tiff out -l eng+deu --psm 6 txt hocr tsv pdf   # out.txt, out.hocr, out.tsv, out.pdf
tox line.png stdout --psm 7 -c tessedit_char_whitelist=0123456789:
tox page.jpg - --psm 0                      # orientation and script detection
tox --list-langs
tox list.txt out --jobs auto pdf            # image list / multi-page TIFF, pages in parallel
```

Output files, stdout/stderr messages and exit codes match Tesseract's; tools that drive the `tesseract`
executable, such as pytesseract and OCRmyPDF, work with `tesseroxide` in its place (see
[Using tesseroxide with existing Tesseract bindings](#using-tesseroxide-with-existing-tesseract-bindings)).
tesseroxide additions: `--jobs N|auto` (`TESSEROXIDE_JOBS`) and `--threads N` (`TESSEROXIDE_THREADS`), see
[Server deployment](#server-deployment-throughput), and a warning on stderr for parameters that are set but
[not implemented](docs/parameters.md#not-implemented). `--version` reports `5.5.4+tesseroxide.<version>` on its first
line, followed by the compiled-in image codecs.

**Zone files.** As in Tesseract, when the input image `page.tif` has a UNLV zone file `page.uzn` next to it
(the name up to the last `.`, plus `.uzn`), every PSM except 1–3 skips block finding and recognizes the listed
rectangles (`x y width height type` per line) in file order; stderr gets the same `UZN file page.uzn loaded.`
line. Library users opt in by setting `PageOptions::input_name` (the CLI, `TessApi` and the batch APIs set it
to the page's file name). Deviations: a zone extending past the right or top edge of the image is reported as
an error (`Error: UZN zone ...`, exit code 1) where Tesseract aborts on an assertion; pixels of a zone that
reach below the image or above its first row are read as white, where Tesseract reads outside its buffer.

### Rust

```rust
use tesseroxide::{Engine, Options, PageOptions, Pix};

// One model per process (Engine is Sync), one Session per thread.
let engine = Engine::load("/usr/share/tesseract-ocr/5/tessdata/eng.traineddata")?;
let mut session = engine.session();

// A single text line (PSM 7); Pix::open reads PNG exactly as Tesseract sees it.
let line = Pix::open("line.png")?;
let out = session.recognize_line(&line, &Options::default())?;
println!("{}", out.text);
for w in &out.words {
    println!("{} conf={:.2}", w.text, w.confidence()); // Tesseract TSV `conf`
}

// A page (layout analysis + recognition); io::read_image reads every supported format
// and returns one Pix per page.
let pages = tesseroxide::io::read_image("scan.tiff")?;
let opt = PageOptions { psm: 3, ..Default::default() };
let page = engine.recognize_page(&pages[0], &opt)?;
print!("{}", page.text());

// Many pages with one shared model, `jobs` at a time (0 = physical cores).
let results = engine.recognize_pages(&pages, &opt, 0);
```

The Tesseract-style API with tessdata discovery, parameters and all renderers:

```rust
use tesseroxide::compat::{adapter::OutputFormat, TessApi};

let mut api = TessApi::new();
api.init(None, Some("eng"), 3, &[], &[]).map_err(|_| "init failed")?; // like TessBaseAPI::Init
api.set_page_seg_mode(3);
api.set_image_file("page.jpg")?;
let hocr = api.render_text(OutputFormat::Hocr, 0)?;
let text = api.utf8_text()?;
```

More: user dictionaries (`Engine::load_with` + `dict::UserDicts::from_lists`), in-memory models
(`Engine::from_bytes`), multi-threaded line batches (`Engine::recognize_lines`), streaming page batches
(`Engine::recognize_pages_each`), multiple languages (`multilang::MultiEngine`), the result hierarchy and iterators
(`result::Page`, `Page::iter`). API reference: `cargo doc --open`.

**API stability.** The supported library API is what the crate root re-exports plus the modules `compat`,
`engine`, `error`, `io`, `multilang`, `params`, `render`, `result` and `tessdata`; it follows semantic
versioning. The other modules (forward pass, beam search, layout analysis, SIMD kernels, ...) are public so
that tools and experiments can reach them, but they are hidden from the documentation and may change in any
release.

### C

`libtesseroxide_c` implements Tesseract's C API; programs written against `<tesseract/capi.h>` compile
unchanged against the header in `capi/include`:

```c
#include <stdio.h>
#include <tesseract/capi.h>

int main(int argc, char **argv) {
  TessBaseAPI *api = TessBaseAPICreate();
  if (TessBaseAPIInit3(api, NULL, "eng") != 0) return 1;      /* NULL: default tessdata discovery */
  TessResultRenderer *txt = TessTextRendererCreate(argv[2]); /* writes <argv[2]>.txt */
  TessResultRendererInsert(txt, TessHOcrRendererCreate(argv[2]));
  BOOL ok = TessBaseAPIProcessPages(api, argv[1], NULL, 0, txt);
  printf("ok=%d mean_conf=%d\n", ok, TessBaseAPIMeanTextConf(api));
  TessDeleteResultRenderer(txt);
  TessBaseAPIDelete(api);
  return ok ? 0 : 1;
}
```

```sh
cargo build --release -p tesseroxide-capi
cc ocr.c -Icapi/include -Ltarget/release -ltesseroxide_c -Wl,-rpath,"$PWD/target/release" -o ocr
./ocr page.jpg out
```

Run these in the repository root, with the program saved there as `ocr.c`. `-Wl,-rpath` stores the directory of
the shared library in the program; without it Linux does not find `libtesseroxide_c.so` in `target/release` when
the program starts. The same source linked with `-ltesseract` writes an identical `out.txt`. Function coverage,
the Leptonica `Pix*` bridge and the differences are in [capi/README.md](capi/README.md).

### Python

```python
import tesseroxide

print(tesseroxide.image_to_string("page.png", lang="eng"))
data = tesseroxide.image_to_data("page.png", output_type=tesseroxide.Output.DICT)
print(tesseroxide.image_to_osd("page.png"))
pdfs = tesseroxide.images_to_outputs(["a.png", "b.tiff"], kind="pdf", jobs=0)
```

Same function names and arguments as pytesseract, but in-process (no subprocess per image, the GIL is
released during recognition). Inputs: paths, encoded bytes, numpy arrays, PIL images. See
[python/README.md](python/README.md).

## Using tesseroxide with existing Tesseract bindings

Bindings that run the `tesseract` executable work with tesseroxide; bindings that load `libtesseract` through
the C API (`capi.h`) work except for the calls that return Leptonica objects; bindings built on the C++ API
(`baseapi.h`) do not. Tested against Tesseract 5.5.4 on 2026-11-11 (macOS arm64 and Linux arm64); details,
versions and the full evidence in [docs/bindings.md](docs/bindings.md).

| binding | how | result |
|---|---|---|
| pytesseract 0.3.14 | `tesseract_cmd` or `PATH` | own suite 56 passed / 2 skipped, as with Tesseract; 99/99 outputs identical |
| OCRmyPDF 17.14.1 | `PATH` | own suite 2258 passed / 251 skipped, as with Tesseract; conversions identical (89/89 files) |
| node-tesseract-ocr 2.2.1 | `binary` or `PATH` | 46/46 results identical |
| PHP tesseract_ocr 2.13.0 | `executable()` or `PATH` | own suite identical to Tesseract (53 passed) |
| Ruby rtesseract 3.1.4 | `command` or `PATH` | 32/33 (one Leptonica stderr message missing); outputs identical |
| Tess4J 5.21.1-SNAPSHOT (JNA) | `jna.library.path` | 84/93 (Tesseract 90/93); Leptonica results, `AnalyseLayout`, `GetGradient` missing |
| .NET Tesseract 5.2.0 | `x64/libtesseract50.so` | 44/54 results identical; Leptonica results missing |
| Rust tesseract 0.15.2, leptess 0.14.0 | `LD_LIBRARY_PATH` or `PKG_CONFIG_PATH` | 7/7; leptess 20/24 (Leptonica results) |
| gosseract main (C API) | `LD_LIBRARY_PATH` or cgo flags | 14/14 |
| gosseract 2.4.1, tesserocr, R tesseract | — | C++ API: not swappable |

Executable swap, binding unchanged:

```sh
mkdir -p ~/.local/tesseroxide-bin && ln -s "$(command -v tesseroxide)" ~/.local/tesseroxide-bin/tesseract
export PATH=~/.local/tesseroxide-bin:$PATH        # pytesseract, OCRmyPDF, ... now run tesseroxide
```

Library swap: `scripts/install_capi.sh --prefix PREFIX --compat` installs `libtesseract.so.5` /
`libtesseract.5.dylib` names, a `tesseract.pc` and the headers under `PREFIX/lib/tesseroxide/compat`; then
`LD_LIBRARY_PATH` (`DYLD_LIBRARY_PATH` on macOS) for programs already built against Tesseract, or
`PKG_CONFIG_PATH=PREFIX/lib/tesseroxide/compat/pkgconfig` when building.

## Platforms and SIMD

SIMD kernels are chosen at run time; `-C target-cpu=native` is not needed and gave no measurable gain.

| platform | kernels | verification |
|---|---|---|
| macOS arm64 | NEON, sdot, i8mm | primary development platform; all reference suites |
| Linux arm64 | NEON, sdot, i8mm | reference suites in Docker against a GCC-built Tesseract |
| Linux x86-64 | AVX2, AVX-VNNI, AVX-512 (VNNI), SSE4.1/SSE2 helpers | reference suites in CI against GCC 13 (x86-64; AVX-512 VNNI Xeon) and GCC 15 (x86-64-v3; AVX2 EPYC) builds and in Docker (AVX2 path); AVX2/AVX-VNNI on an i9-14900K, AVX-512 on Intel SDE in CI; an x86-64-v3 Tesseract has not yet been compared on AVX-512 hardware |
| Windows x86-64 | as Linux x86-64 | unit tests in the CI matrix (MSVC); output parity with a Windows Tesseract build has not been established, and the C ABI has no Leptonica `Pix*` bridge there |

`TESSEROXIDE_ISA=auto|scalar|avx2|vnni|neon|dotprod|i8mm` forces a GEMM kernel (falls back to `auto` with a
warning if the CPU lacks it). The x86 float dot-product tail follows the GCC build of Tesseract by default
(`TESSEROXIDE_X86_DOT_TAIL=fused|gcc-o3|gcc-o2`). `TESSEROXIDE_X86_MARCH=x86-64|x86-64-v3` names the ISA level
the reference Tesseract was compiled for (default `x86-64`): with `x86-64-v3` the FMA contractions GCC makes
there are reproduced (`gcc -Q --help=target | grep march` shows a compiler's default; Ubuntu 26.04's amd64v3
`gcc-15` says `x86-64-v3`). Other variables: `TESSEROXIDE_THREADS`, `TESSEROXIDE_JOBS`,
`TESSEROXIDE_POOL_MAX`, `TESSEROXIDE_THP` (Linux), `TESSEROXIDE_QOS` (macOS), `TESSEROXIDE_PIN`,
`TESSEROXIDE_NUMA` — described in the sections below and in the module docs (`src/platform.rs`).

## Performance

Apple M2 Pro (arm64, NEON dotprod/i8mm), Tesseract 5.5.3 (Homebrew), fast models, 120-line synthetic
corpus (`ref/data/corpus`), `scripts/bench.sh`:

| lang | engine | p50 ms | p90 ms | 1 thread lines/s | 10 threads lines/s |
|---|---|---|---|---|---|
| eng | **tesseroxide** (PSM 7 crop included) | **2.91** | **4.84** | **329** | **2101** |
| eng | Tesseract PSM 7 | 12.91 | 21.48 | 68 | 472 |
| eng | Tesseract PSM 13 | 10.54 | 17.06 | 84 | 553 |
| tur | **tesseroxide** (PSM 7 crop included) | **2.26** | **3.90** | **403** | **2497** |
| tur | Tesseract PSM 7 | 11.74 | 19.15 | 76 | 527 |
| tur | Tesseract PSM 13 | 9.68 | 16.39 | 93 | 685 |

Tesseract multi-thread = parallel processes (one TessBaseAPI per thread). The cost of the PSM 7 crop is ~0.3 ms/line.
best (f32) eng: p50 18.7 ms; single thread 77 lines/s (`recognize_lines` passes lines forward in groups of 8
at a time: LSTM steps use GEMM instead of GEMV, the result is bit-exact; without grouping 49 lines/s).

**Page (PSM 3, CLI `tesseroxide img stdout --psm 3`, fast eng)**, `ref/layout/img` 8 pages (phototest, eurotext,
8071_093.3B, 8087_054.3B, trainingtimes, segmodeimg, phototest_2, deslant), median per process, including model load:

| | total ms | 8071_093.3B (3312x2550) | 8087_054.3B (2560x3300) | trainingtimes (3600x4800) |
|---|---|---|---|---|
| Tesseract 5.5.3 (single thread) | 5134 | 1947 | 2078 | 260 |
| tesseroxide, 1 thread | 1401 | 519 | 532 | 159 |
| tesseroxide, default (8 threads) | 948 | 348 | 303 | 159 |

(Measured before the later layout optimizations, which `roadmap.md` records as a further −16 % page time
at 1 thread and −35 % at 8 threads.)

Number of page-level threads: `--threads N` (CLI), else `TESSEROXIDE_THREADS=n`, else `OMP_THREAD_LIMIT=n`
(Tesseract's habit in batch jobs), else the number of cores (at most 8; hybrid Linux CPUs: the physical
P-cores). The result is independent of the thread count. Layout analysis is parallel but keeps sequential
stages, so the gain flattens after ~4–6 threads. The in-page helpers run on a persistent worker pool
(`page::par::run`; no thread is spawned per parallel call; nested use from batch workers is safe), which
never runs more threads than logical CPUs − 1 besides the callers (`TESSEROXIDE_POOL_MAX`).

Build options: release profile `lto = "fat"`, `codegen-units = 1`. Since SIMD kernels are selected at runtime
`-C target-cpu=native` gave no measurable gain on M2 Pro (page total ±2%); the portable default is kept.
On x86 the AVX2/VNNI paths are also selected at runtime. Profile-guided optimization: `scripts/pgo.sh`
(see "PGO builds" below: +2–3 % on Apple M2 Pro, slightly slower on x86-64; output byte-identical).
For profiling: `cargo build --profile profiling --features dev-tools` (release build with debug info) +
`xctrace record --template 'Time Profiler'`.

## Server deployment (throughput)

Layout analysis has sequential stages, so **in-page threads scale sub-linearly** (`TESSEROXIDE_THREADS`;
table below: 300 → 787 pages/min from 1 to 8 in-page threads). For throughput, recognize **several pages at
once with one thread each**:

| way | how | model | output |
|---|---|---|---|
| CLI, multi-page TIFF or image list | `tox list.txt out --jobs N` (`auto` = physical cores; or `TESSEROXIDE_JOBS=N`) | loaded once, shared | byte-identical to `--jobs 1` (files, stdout, stderr, exit code) |
| one process per page/document | `TESSEROXIDE_THREADS=1` (or `OMP_THREAD_LIMIT=1`, as for Tesseract) + N processes | per process | Tesseract-identical |
| Rust library | `Engine::recognize_pages(&imgs, &opt, jobs)` / `recognize_pages_each` (streaming), `MultiEngine::…`, `compat::TessApi::recognize_images` | shared (`Engine: Sync`) | identical to `recognize_page` |
| Python | `tesseroxide.images_to_outputs(images, kind="txt", jobs=0)` (GIL released) | shared | identical to `image_to_string` etc. |
| C API | `TesseroxideBaseAPISetJobs(api, n)` before `TessBaseAPIProcessPages` (or `TESSEROXIDE_JOBS`) | shared | identical |

`--jobs` is a tesseroxide extension; without it (the default, `--jobs 1`) the CLI behaves exactly like
Tesseract (pages one after another, in-page threads). With `N` jobs a document is recognized `N` pages at a
time; every worker gets `N / min(N, pages)` in-page threads (a long document: N x 1 thread, a 2-page document:
2 x N/2). Results are committed in page order (a look-ahead window of 8 pages per worker, 2 when the PDF
renderer needs the page images), so output and messages do not depend on `N`; after a failing page nothing
more is written, as in Tesseract. Sequential fallback: single page, `tessedit_page_number`, PSM 0, PSM 1/12
without `osd.traineddata`.

**Scaling** (`scripts/par_scaling.sh`, all configurations interleaved, medians of 5; PSM 3, fast eng, txt).
x86-64 Linux server (Skylake-SP, AVX-512), 16 cores, Docker; "before" = the version without the persistent
worker pool and THP handling described below; `--jobs 1` is the default sequential CLI (8 in-page threads);
pages/min:

38 pages (`ref/layout/img/*.png`; the two 3312×2550 pages take ~1.4 s each and bound N ≥ 8):

| N | tox `--jobs N` | before | tox N processes × 1 | tox N in-page threads | before | Tesseract N processes |
|---|---|---|---|---|---|---|
| 1 | 807 | 756 | 253 | 300 | 299 | 102 |
| 2 | 561 | 551 | 500 | 457 | 438 | 199 |
| 4 | 995 | 1019 | 908 | 627 | 598 | 385 |
| 8 | **1462** | 1040 | 1445 | 787 | 733 | 629 |
| 16 | **1367** | 829 | 1432 | 849 | 785 | 674 |

152 pages (the same list × 4, medians of 3): `--jobs 8` **1981** (before 1811, 8 processes 1727), `--jobs 16`
**2790** (before 1492, 16 processes 2614). Peak RSS of `--jobs 8` / `16`: 940 / 1627 MB (before 902 / 1439).
Apple M2 Pro (6P+4E, medians of 3; the machine was not idle during the runs): `--jobs 8` 2814 (before 2581,
8 processes 2564, 8 Tesseract processes 658); smaller N within the noise.

Older measurements (`scripts/batch_bench.sh`, PSM 3, fast eng, txt; `ref/layout/img` 8 pages x 4 = 32 pages,
median of 3; pages/min):

i9-14900K, 16 E-cores only (`taskset -c 16-31`), Linux, Tesseract 5.5.3 built from source
(`docker/build_tesseract.sh`), OpenMP off:

| N | tox 1 process x N threads | **tox `--jobs N`** (1 process) | tox N processes x 1 thread | Tesseract N processes x 1 thread |
|---|---|---|---|---|
| 1 | 181 | 181 | 181 | 100 (1 process) |
| 8 | 407 | **1019** | 933 | 508 |
| 16 | 442 | **1310** | 1359 | 713 |

Peak RSS: `--jobs 8` 992 MB, `--jobs 16` 1892 MB (one process); tox processes 249 MB each, Tesseract 87 MB
each. (With the first `--jobs` version, look-ahead window 2 pages/worker, N = 8 gave 822 and N = 4 470 vs
657 for processes: the in-order commit stalled behind the big 3312x2550 pages; window 8 removed the gap.)

Apple M2 Pro (6P+4E; the machine was not idle), 38 pages (`ref/layout/img/*.png`), N = 6:

| tox 1 thread | tox 6 threads | **tox `--jobs 6`** | tox 6 processes | Tesseract 6 processes | Tesseract 1 process |
|---|---|---|---|---|---|
| 695 | 1127 | **2793** | 2269 | 845 | 205 |

Peak RSS: `--jobs 6` 1486 MB (one process) vs 433 MB per process for 6 processes (2.6 GB together).

**Memory per worker.** Images are kept at their native depth (1 bpp pages packed, 8 bpp gray one byte per
pixel), the layout masks are packed, and page-sized buffers are released as soon as their stage ends. Peak
RSS on x86-64 Linux (glibc, fast eng, PSM 3; Tesseract 5.5.3 for comparison): 3600x4800 page 57 MB with the
default in-page threads / 49 MB with 1 thread (Tesseract 93 MB), A4 300 dpi 1 bpp G4 TIFF 35 MB with 1 thread
(Tesseract 54 MB), 2560x3300 text page 47 MB with 1 thread (73 MB); best eng 3600x4800 67 MB (101 MB);
`--jobs 8` over 38 pages 256 MB in one process (previous version 922 MB). Each in-page thread adds its
recognition buffers and, with glibc, an allocator arena (A4 page: ~35 MB at 1 thread, ~94 MB at 8 threads).
Plan ~50–100 MB per job for 300 dpi pages; N processes cost N x (model + largest page). Per-stage heap
profile: build with `--features memprof`, run with `TESSEROXIDE_MEMPROF=1` (`src/memprof.rs`); RSS
comparison with Tesseract: `scripts/membench.sh`. (The RSS figures in the throughput tables above predate
these changes.)

**Recommendations.**
- Throughput server: `--jobs auto` (physical cores, 1 thread each) per document, or one long-lived process
  using `Engine::recognize_pages` / `images_to_outputs`. Do not combine N processes with in-page threads:
  set `TESSEROXIDE_THREADS=1` when you run several processes (oversubscription only costs memory and cache).
- Latency (one page at a time): the default in-page threads (cores, at most 8).
- SMT: `auto` counts physical cores (SMT siblings add little to int8 GEMM / layout code and every job costs
  a page of memory); `--jobs <logical CPUs>` is safe to try.
- Hybrid CPUs (Intel P/E, Apple P/E): pages are pulled dynamically, so slower cores simply take fewer
  pages; in-page thread placement follows `platform` (macOS QoS `TESSEROXIDE_QOS`).
- NUMA: run one process per node, pinned to it (`numactl --cpunodebind=K --membind=K tox list out --jobs
  <cores of the node>`): page buffers are allocated by the worker threads and stay node-local; the shared
  model is read-only and small. Avoid one process spanning nodes with many jobs. Alternatively
  `TESSEROXIDE_NUMA=1` pins the `--jobs` workers node by node (worker i → node i·nodes/workers) so that their
  page buffers are first touched on their own node (opt-in; not measured across nodes yet).
- Containers: `auto` honours the CPU affinity/cgroup quota (`available_parallelism`).
- Thread budget: `--jobs N` uses at most N cores in total: `min(N, pages)` workers × `N / workers` in-page
  threads each (`--threads T` overrides the per-worker share); image decoding inside a worker stays within
  its share (`compat::adapter::page_threads`).

**Transparent huge pages (Linux).** Large page buffers (≥ 16 MB) are advised `MADV_HUGEPAGE`. With the common
`defrag=madvise` setting the first touch of such a buffer does synchronous *direct compaction* when no free
2 MB block is at hand; on a long-running host with fragmented memory that mostly fails after migrating pages,
and in a process with several threads every migrated or unmapped page costs TLB-shootdown interrupts on all
of its CPUs (very expensive in VMs). This was the cause of `--jobs 8` being ~21 % slower than 8 processes on
the x86-64 test server. `TESSEROXIDE_THP=batch` (the default) turns THP off (`PR_SET_THP_DISABLE`) while a page
batch with several workers runs and restores it afterwards; `off` disables it for the whole run, `on` leaves
it alone. Same server, 38 pages, PSM 3, pages/min (medians of interleaved runs):

| memory state | `--jobs 8` THP on → batch default | 1 process × 8 threads THP on / off | 1 thread THP on / off |
|---|---|---|---|
| fragmented (~250 compaction stalls per run) | 788 → **1386** (8 processes: 1280) | 532 / **718** | 239 / **272** |
| unfragmented | 1037 → **1394** | **773** / 741 | 288 / 288 |

Single pages keep THP by default (no loss when memory is unfragmented); on servers whose memory is
fragmented (`grep compact_stall /proc/vmstat` grows by hundreds per page) set `TESSEROXIDE_THP=off`.

**Allocator.** The default system allocator is kept. Measured on the same server with THP handled as above: glibc
tunables (`GLIBC_TUNABLES=glibc.malloc.top_pad=67108864:glibc.malloc.trim_threshold=1073741824:glibc.malloc.mmap_threshold=33554432`)
gain nothing at `--jobs 8` and +7 % at `--jobs 16` for +19–25 % peak RSS; mimalloc (crate 0.1.52 / mimalloc
2.2) was slower (its page purging adds TLB shootdowns), the system's mimalloc 2.0 and a large-block cache
were within noise. They are not enabled; the tunables can be set in the environment if memory allows.

## PGO builds

`scripts/pgo.sh [--target TRIPLE] [--verify]` builds the CLI and `libtesseroxide_c` with profile-guided
optimization: training data (`scripts/pgo_data.sh`: fast+best eng/tur models, Tesseract's phototest/eurotext
pages in PNG 1/8/24 bpp, JPEG gray/color, TIFF G4/LZW/multi-page, JPEG 2000), an instrumented build, the
training workload (`scripts/pgo_train.sh`: lines PSM 7/13 fast+best, PSM 3/6/11 pages with every renderer,
OSD, eng+tur, `--jobs`), `llvm-profdata merge` (`rustup component add llvm-tools`), and the
`-Cprofile-use` build into `target/<triple>/release/`. `--verify` checks that the PGO binary and the plain
release binary produce byte-identical output on the whole training set (`scripts/pgo_verify.sh`, 77 cases).
`scripts/pgo_bench.sh A B lines.lst pages.lst` compares speed (single thread, interleaved runs).
CI: `.github/workflows/release.yml` (manual or `v*` tags) builds the release archives; those for Linux aarch64 and
macOS arm64 are PGO builds, the others plain release builds.

| platform | lines (PSM 7, fast eng, 180 lines) | pages (PSM 3, 8 pages) |
|---|---|---|
| Apple M2 Pro (rustc 1.94) | +3.2% | +2.3% |
| i9-14900K E-cores, Linux (rustc 1.97) | **−2..−3%** | **−1.5..−1.8%** |

(single thread, `scripts/pgo_bench.sh`, 9 resp. 9 + 15 interleaved runs, ref/corpus eng lines x3 and
ref/layout/img 8 pages — data disjoint from the training set; x86 pinned to E-cores, machine not idle.
`pgo_verify` 77/77 identical on both. On x86_64 the PGO binary was consistently slightly *slower* (the
hot kernels are hand-written SIMD that PGO cannot improve; the profile shifts inlining/layout elsewhere),
so ship PGO for aarch64 (macOS) and check `bench=1` in the workflow before publishing x86_64 PGO
archives — plain release binaries are the safe default there. aarch64 Linux: not measured.)

## Line accuracy

Comparison with Tesseract, text per line (synthetic line sets of `harness/gen_tests.py`; measured with the
earlier stand-alone PSM 7 crop, before the line API moved onto the page layout path that the CLI uses):

| set | no crop vs PSM 13 | PSM 7: identical crop boxes | PSM 7: identical text | CER tesseroxide / Tesseract |
|---|---|---|---|---|
| corpus eng (60) | 60/60 | 60/60 | 60/60 | %0.00 / %0.00 |
| corpus tur (60) | 60/60 | 60/60 | 60/60 | %1.15 / %1.15 |
| hard eng (60: skewed, adjacent line fragments, speckle, underline, color, mixed size, inverted color) | – | 57/60 | 58/60 | %2.96 / %2.96 |
| hard tur (60) | – | 60/60 | 60/60 | %5.06 / %5.06 |

With the previous Otsu-box heuristic, PSM 7 identical text was: corpus 60/60 + 53/60, hard set 44/60 + 39/60.

## Line recognition reference

The line path (`Engine` / `Session`) stage by stage, with the Tesseract code it reproduces. "bit-exact" is
meant for macOS arm64, Linux arm64 and Linux x86-64, the platforms that were compared:

| Stage | Tesseract equivalent | fast (int8) | best (float) |
|---|---|---|---|
| PNG reading | Leptonica `pixReadStreamPng` + `SetImage` (`pixRemoveAlpha` blend onto white, palette/tRNS, 1/2/4/16 bit, gray+alpha) | bit-exact | bit-exact |
| Model reading | `TessdataManager`, `Network::CreateFromFile`, unicharset (including embedded), recoder, dawgs | ✓ | ✓ |
| Line crop (PSM 7) | Otsu `ThresholdToPix` + textord single line (blobs, flat/spline baseline, x-height, underline, noise rejection, `ROW_RES` word joining) + `LSTMRecognizeWord` + `GetRectImage` | boxes bit-exact on the corpus | identical |
| Preprocessing | `ImageData::PreScale` + Leptonica `pixScale` (LI/2×/4×/area map/smooth/unsharp; color image scaled in color then converted to gray) + `NetworkIO::FromPix` (color, 1D, variable height, fixed width + noise padding) | bit-exact | bit-exact |
| Forward | Convolve, FC, Maxpool, LSTM (+summary, +softmax, +encoded), 2D LSTM, Reversed, Parallel, Reconfig | bit-exact | bit-exact¹ |
| Inverted color attempt | `RecognizeLine` + `OutputStats` (`invert_threshold`) | bit-exact | bit-exact¹ |
| Beam search + dictionary | `RecodeBeamSearch` + `Dict::def_letter_is_okay` (punc/word/number + user dictionary/patterns) | bit-exact | bit-exact¹ |
| Words / choices | `ExtractBestPathAsWords`, `lstm_choice_mode` 1/2, word confidence (TSV `conf`) | bit-exact | bit-exact¹ |

¹ Against a Tesseract built the way tesseroxide assumes for the target (Homebrew clang on macOS arm64, GCC on
Linux arm64, GCC for x86-64 or, with `TESSEROXIDE_X86_MARCH=x86-64-v3`, for x86-64-v3; x86-64 measured on the AVX2
path). Against another build flavor the output text is identical and the network output differs by a few 1e-6.

**PSM 7 crop.** The library's line APIs (`Session::recognize_line` tight crop, `tight_boxes`,
`MultiSession::recognize_line`) use the same page path as the CLI (`page::recog::line_units`: `api::segment_page`
PSM 7 -> `TextordPage` -> words): if Tesseract splits the line into multiple words, each word is recognized
separately (`LineOutput::parts`, the blank counts between them in `blanks`), and if the line is counted as noise and dropped the text comes back empty.
`LineOutput::text` is identical to Tesseract's `GetUTF8Text` (reading order and LRM/RLM
marks on RTL/bidirectional lines) and `Engine::load` loads the model's embedded `tessedit_load_sublangs` sub-languages from the same directory and applies
Tesseract's language choice per unit. Raw result (main language only, words left to right, no bidi):
`Session::recognize_line_raw` / `recognize_batch_raw`.

Input types: `Pix` (`Pix::open` / `decode_png` / `from_rgb` / `from_rgba`, or `io::read_image` for every
format) and the `Gray` convenience type (`Gray::from_raw` / `from_rgb` / `from_rgba` / `load_png`). For
bit-exactness on color input pass a color `Pix`: Tesseract scales the color image in color first, then
converts it to gray.

`Options` (defaults):

| field | default | meaning |
|---|---|---|
| `invert_threshold` | 0.7 | Tesseract `invert_threshold` (0 = inverted color attempt off) |
| `use_dict` | true | beam with dictionary |
| `tight_crop` | true | PSM 7 crop; `false` = PSM 13 (whole image) |
| `max_scaled_width` | 16384 | maximum width of the network input (scaled to the model); if exceeded `Error::ImageTooLarge` (0 = unlimited) |
| `max_input_pixels` | 50 000 000 | input w×h upper bound (0 = unlimited) |
| `lstm_choice_mode` | 0 | Tesseract `lstm_choice_mode` (1: symbol alternatives, 2: time steps) |
| `lstm_choice_iterations` | 5 | Tesseract `lstm_choice_iterations` |

Errors are `tesseroxide::Error`: `Io`, `Png`, `Model`, `EmptyImage`, `ImageTooSmall` (the case where Tesseract says "Image too small to
scale" and returns empty), `ImageTooLarge`, `InvalidInput`, `Unsupported` (e.g. a SoftmaxNoCTC network with int8 output —
Tesseract does not support it either), `Panic` (batch API only).

`LineOutput`: `text`, `words`, `inverted`, `crop` (union of the units), `raw` (raw beam result of the first unit),
`parts` (recognition units: box, inverted color, raw result), `timings`.

## Source layout

| path | content |
|---|---|
| `src/model.rs`, `forward.rs`, `gemm*.rs`, `act.rs`, `beam.rs`, `dict.rs`, `trie.rs`, `unichar.rs` | traineddata, LSTM network, int8/f32 kernels, activations, beam search, dictionaries |
| `src/engine.rs`, `netinput.rs`, `preprocess.rs`, `multilang.rs` | line API, network input preparation, multiple languages |
| `src/page/` | layout analysis (one file per Tesseract source: `colfind`, `tabfind`, `makerow`, `tospace`, …), page API (`api.rs`), thread pool (`par.rs`) |
| `src/osd/` | orientation and script detection |
| `src/io/` | image readers (`jpeg*`, `tiff`, `ccitt`, `lzw`, `inflate`, `jp2/`, …) |
| `src/render/` | output renderers, PDF with its zlib/JPEG/G4 encoders |
| `src/result.rs`, `src/result/` | result hierarchy and iterators |
| `src/compat/`, `src/cli.rs`, `src/batch.rs` | `TessBaseAPI`-like layer, command line, page-parallel batches |
| `src/params*.rs`, `tessdata.rs`, `cxxsort.rs`, `platform.rs` | parameters, tessdata discovery, C++ `std::sort` imitations, CPU topology/threads |
| `capi/`, `python/` | C ABI and Python binding |
| `harness/`, `scripts/`, `docker/`, `tests/`, `fuzz/` | verification tooling (not part of the published crate) |

Developer tools are built with `cargo build --release --features dev-tools`: `ocr <traineddata> <png>...`
(`file<TAB>text`; env: `TIGHT=0`, `INV`, `NODICT=1`, `REPS`, `THREADS`, `BOX=1` unit boxes, `CONF=1` word
confidences; reports bad files and continues, exit code 1), `tsvconf` (word `conf`), and the comparison tools
`compare`, `prepcmp`, `beamcmp`, `linecmp`, `layercmp`, `mlcmp`. Examples: `examples/imgdump.rs` (image
comparison against Leptonica), `examples/pagedump.rs` (page layout dump). Profiling build:
`cargo build --profile profiling --features dev-tools` (release with debug info).

## Verification

Equality with Tesseract is checked against reference data produced by Tesseract and Leptonica themselves; the
reference trees (models, images, dumps; several GB) are kept outside the repository under `ref/`.

- [harness/README.md](harness/README.md): C++ tools linked against Tesseract's internal API dump network
  inputs/outputs, beam results and per-line text; `harness/verify.sh` runs all line-level comparisons.
- `cargo test --release` runs the unit tests and the committed fixtures (`tests/data`, Tesseract 5.5.3 PSM 13
  text, unchanged in 5.5.4); `TESSEROXIDE_REF=<ref>` adds the reference tests (preprocessing, forward, beam, end to end, PSM 13
  corpus), `TESSEROXIDE_IO_REF=<ref>/io` the image-reader corpus against Leptonica dumps.
- `scripts/cli_compare.sh`, `scripts/batch_compare.sh`: CLI output files, stdout/stderr and exit codes against
  the `tesseract` executable; `capi/examples/compare.sh`: the same C program linked against both libraries;
  `docker/ref_suite.sh`: the suites on Linux against a Tesseract built from source.
- Fuzzing: `fuzz/` (cargo-fuzz targets for models and image readers), minimized crash inputs are regression
  tests.
- The recorded results per area are in [roadmap.md](roadmap.md); the release procedure is in
  [docs/release.md](docs/release.md).

The PSM 7 crop boxes were taken with a dump line added to Tesseract's `LSTMRecognizeWord`; Leptonica
PNG/brightness/alpha arithmetic has been verified against Homebrew Leptonica 1.87 over the whole input space.

## License

Apache-2.0 ([LICENSE](LICENSE)). tesseroxide contains Rust translations of code from Tesseract (Apache-2.0),
Leptonica (BSD-2-Clause), libjpeg-turbo / the Independent JPEG Group's software (IJG License; SIMD code Zlib),
libtiff (libtiff license), zlib (Zlib), OpenJPEG (BSD-2-Clause) and C++ standard library algorithms (LLVM
libc++ and Microsoft STL: Apache-2.0 WITH LLVM-exception; the HP/SGI STL permission notice; MurmurHash2,
public domain), and a Python API modelled on pytesseract (Apache-2.0), whose test images are also used. Their
notices, the upstream versions and the list of derived files are in [NOTICE](NOTICE); the IJG README is in
[licenses/README.ijg](licenses/README.ijg). Binary distributions also carry the license texts of the
statically linked Rust crates in [THIRD-PARTY-LICENSES](THIRD-PARTY-LICENSES)
(`scripts/third_party_licenses.py`). This software is based in part on the work of the Independent JPEG
Group. Tesseract models are not distributed with tesseroxide.

tesseroxide is an independent project. It is not affiliated with, endorsed by or sponsored by the Tesseract
OCR project or its contributors; the name "Tesseract" is used only to describe compatibility.
