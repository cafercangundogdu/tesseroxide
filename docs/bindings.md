# Using tesseroxide with existing Tesseract bindings

Can a program that uses Tesseract through a binding use tesseroxide instead, without code changes? It depends
on how the binding reaches Tesseract:

- **It runs the `tesseract` executable** (pytesseract, OCRmyPDF, node-tesseract-ocr, PHP `tesseract_ocr`,
  Ruby `rtesseract`): yes. Point the binding at `tesseroxide`, or put a `tesseract` symlink to it first in
  `PATH`.
- **It loads `libtesseract` through the C API** (`capi.h`: Tess4J, .NET `Tesseract`, Rust `tesseract` /
  `leptess`, gosseract's development branch): yes for text, hOCR/TSV/ALTO/PDF, iterators, confidences and OSD.
  It does not work for the calls that return Leptonica objects (component boxes, thresholded image) or need
  layout analysis without recognition.
- **It uses the C++ API** (`tesseract/baseapi.h`: tesserocr, R `tesseract`, gosseract 2.4.1): no.
  tesseroxide has no C++ ABI.

Every result below was produced on 2026-11-11 against Tesseract 5.5.4: on macOS arm64 the Homebrew build
(Leptonica 1.87.0), on Linux arm64 (Ubuntu 24.04 in Docker) a source build of Leptonica 1.87.0 and Tesseract 5.5.4
(`docker/build_tesseract.sh` with `-DBUILD_SHARED_LIBS=ON`), both with the `tessdata_fast` models.
"Identical" means byte for byte.

## Results

| binding | version | mechanism | result | evidence | what is missing |
|---|---|---|---|---|---|
| pytesseract | 0.3.14 (git) | `tesseract_cmd` / `tesseract` symlink on `PATH` | works | own suite 56 passed, 2 skipped (same as Tesseract) for both mechanisms; 99/99 outputs identical (string, data, boxes, OSD, PDF, hOCR, ALTO on 11 images) | — |
| OCRmyPDF | 17.14.1 | `tesseract` symlink on `PATH` (OCRmyPDF has no executable setting) | works (since `5.5.4+tesseroxide` versioning, see below) | Linux: own suite 2258 passed, 251 skipped, 3 xfailed, 1 xpassed with both, 1530 `tesseract` calls (35 OSD, 52 hOCR, 26 text-only PDF, 11 `--psm 2`); macOS: 5 conversions (hocr/sandwich/fpdf2 renderer, `--rotate-pages`, `-l eng+deu`, `--tesseract-pagesegmode 6 --tesseract-thresholding sauvola`, image input), 89/89 Tesseract outputs and final text layers identical | — |
| node-tesseract-ocr | 2.2.1 | `binary` option / `tesseract` on `PATH` | works | 46/46 results identical (7 configs × 6 images, stdin, image list, 2 error cases) through `binary`; own tests 13/14 with both (the failing one downloads an image the server refuses) | — |
| thiagoalessio/tesseract_ocr (PHP) | 2.13.0 (f8baebb) | `->executable()` / `tesseract` on `PATH` | works | own unit + e2e suite: 53 passed, 3 failed, 3 skipped, logs identical with both (the failures expect another Leptonica message and languages not installed); 31 `->executable()` results: identical except `version()` (`5.5.4+tesseroxide.0.1.0`) and a random temp-file name | — |
| rtesseract (Ruby) | 3.1.4 | `config.command` / `tesseract` on `PATH` | works, one stderr difference | `command`: outputs identical (text, boxes, TSV, PDF, hOCR, version on 3 images); own suite 32/33 (Tesseract 33/33) | Leptonica's `Error in boxClipToRectangle` / `pixScanForForeground` stderr lines are not written (layout code); OCR result identical |
| Tess4J (Java, JNA) | 5.21.1-SNAPSHOT (git), JNA 5.19.1, lept4j 1.25.0 | `-Djna.library.path=<compat dir>` (library name `tesseract`) | works except Leptonica results | own suite 84/93 passed (Tesseract 90/93); extra failures: `GetComponentImages` ×2, `getSegmentedRegions` ×2, `AnalyseLayout` ×2, `GetGradient` ×2 (also fails with Tesseract, different value) | Leptonica `Boxa`/`Pix` results, `AnalyseLayout`, `GetGradient` |
| Tesseract (.NET, P/Invoke) | 5.2.0 (NuGet) | `<app>/x64/libtesseract50.so` → `libtesseroxide_c.so` | works except Leptonica results | 44/54 result sections identical (4 images: text, confidence, hOCR, ALTO, TSV, box, LSTM box, WordStr, word iterator, rectangle, AnalyseLayout; OSD); different: `Version`, `GetSegmentedRegions` (0 regions) ×4, `GetThresholdedImage` (exception) ×4, one `SetRectangle` on a colour image | Leptonica results; `SetRectangle` on colour images (see capi/README.md) |
| tesseract (Rust) | 0.15.2 (tesseract-sys 0.6) | `LD_LIBRARY_PATH` (runtime) / compat `tesseract.pc` (build) | works | own suite 7 passed, 1 ignored with Tesseract, with the swapped library and when built without Tesseract installed | — |
| leptess (Rust) | 0.14.0 (tesseract-plumbing 0.11) | `LD_LIBRARY_PATH` / compat `tesseract.pc` | works except Leptonica results | built without Tesseract installed: 20/24 (Tesseract 24/24); runtime swap 13/15 test-binary tests | `GetComponentImages`, `GetInputImage` |
| gosseract (Go, cgo) | main a3b1d1f (v2.4.2-0.20260116162650) | `LD_LIBRARY_PATH` / `CGO_CPPFLAGS`/`CGO_LDFLAGS` at build time | works | own suite 14 passed (1 skipped) with Tesseract, runtime swap and build-time swap | — |
| gosseract (Go, cgo) | v2.4.1 (latest release) | — | not swappable | `tessbridge.cpp` uses `tesseract/baseapi.h`; runtime swap: `undefined symbol: _ZN9tesseract11TessBaseAPID1Ev`; build: `undefined reference to tesseract::TessBaseAPI::~TessBaseAPI()` | C++ API |
| tesserocr (Python, Cython) | 2.12.0 (git) | — | not swappable (source) | `tesseract5.pxd`: `cdef extern from "tesseract/baseapi.h"`, `cppclass TessBaseAPI` (64 methods) and the iterator classes | C++ API |
| tesseract (R, Rcpp) | 5.3.1 (git) | — | not swappable (source) | `src/tesseract_types.h` includes `tesseract/baseapi.h`; `tesseract.cpp` calls 18 `TessBaseAPI` methods and the result iterator | C++ API |

Not tested: Go and Java wrappers that run the executable, and Windows (the
`Pix*` bridge does not exist there; .NET and Tess4J on Windows load `tesseract50.dll` / `libtesseract554.dll`).

## Executable bindings

Two ways, both verified for pytesseract, node-tesseract-ocr, PHP and Ruby:

1. The binding's own setting: `pytesseract.pytesseract.tesseract_cmd = "tesseroxide"`, node
   `recognize(img, { binary: "tesseroxide" })`, PHP `(new TesseractOCR($img))->executable('tesseroxide')`, Ruby
   `RTesseract.configure { |c| c.command = 'tesseroxide' }`.
2. Drop-in, binding unchanged (the only way for OCRmyPDF):

   ```sh
   mkdir -p ~/.local/tesseroxide-bin
   ln -s "$(command -v tesseroxide)" ~/.local/tesseroxide-bin/tesseract
   export PATH=~/.local/tesseroxide-bin:$PATH
   ```

What the bindings parse, compared with Tesseract 5.5.4 when invoked as `tesseract`:

- `--version`: the first line is `tesseract 5.5.4+tesseroxide.<version>`. pytesseract, OCRmyPDF (`packaging`
  with a Tesseract-specific pattern), PHP `version_compare` and Ruby's `\d+.\d+` read it as 5.5.4. The following
  lines list tesseroxide's codecs instead of Leptonica's libraries.
- `--list-langs`, `--print-parameters`: identical.
- `--help`, `--help-extra`, `--help-psm`, `--help-oem`: the usage lines are identical; `--help-extra` adds the
  `--jobs`/`--threads` options and lacks `--print-fonts-table`; `--help-psm`/`--help-oem` end with a note on OSD
  and the missing legacy engine. No tested binding reads these.
- stdout, output files, error messages and exit codes: the binding suites above, which include their error
  cases (missing image, unknown language, blank page, OSD with too few characters), pass the same way. The one
  difference seen: Leptonica's error lines from page layout (`Error in boxClipToRectangle: box outside
  rectangle`, `Error in pixScanForForeground: invalid box`) are not written. Comparing stderr and exit code
  directly on 144 runs (72 images × PSM 2 and 3) this affected one image (rtesseract's `image_with_error.png`).

## Library bindings

`scripts/install_capi.sh --prefix PREFIX --compat` (after `cargo build --release -p tesseroxide-capi`) installs:

```text
PREFIX/lib/libtesseroxide_c.{so,dylib,a}
PREFIX/include/tesseroxide/tesseract/capi.h
PREFIX/lib/pkgconfig/tesseroxide.pc
PREFIX/lib/tesseroxide/compat/libtesseract.so, .so.5, .so.5.5        (Linux)
PREFIX/lib/tesseroxide/compat/libtesseract.dylib, .5.dylib, .5.5.dylib  (macOS)
PREFIX/lib/tesseroxide/compat/include/tesseract/capi.h, publictypes.h
PREFIX/lib/tesseroxide/compat/pkgconfig/tesseract.pc                  (Version: 5.5.4, -ltesseract)
```

The compat directory never shadows a real Tesseract unless it is put on a search path. Then:

- **Runtime swap** (program or binding already built against Tesseract): `LD_LIBRARY_PATH=PREFIX/lib/tesseroxide/compat`
  on Linux, `DYLD_LIBRARY_PATH=...` on macOS (not for SIP-protected executables such as `/usr/bin/python3`).
  The names cover the sonames in use: `libtesseract.so.5` (Debian/Ubuntu packages), `libtesseract.so.5.5`
  (Tesseract's CMake build), `libtesseract.5.dylib` (Homebrew). Verified: Rust `tesseract` and `leptess` test
  binaries, gosseract (Linux), the `capi/examples` program linked against Homebrew's libtesseract (macOS, 4/4
  runs identical).
- **Build-time swap** (`pkg-config tesseract`, `-ltesseract`): `PKG_CONFIG_PATH=PREFIX/lib/tesseroxide/compat/pkgconfig`.
  Verified for Rust `tesseract` (tesseract-sys runs bindgen over `capi.h` and, on Linux, `publictypes.h`) and
  `leptess`, and for gosseract main with `CGO_CPPFLAGS=-IPREFIX/lib/tesseroxide/compat/include
  CGO_LDFLAGS=-LPREFIX/lib/tesseroxide/compat`, all in a container from which Tesseract's headers, libraries and
  `tesseract.pc` had been removed. A program linked through the compat names records `libtesseract.so`
  (no soname on Linux), so it needs the compat directory on the runtime search path as well.
- **Tess4J:** `-Djna.library.path=PREFIX/lib/tesseroxide/compat` (JNA loads `libtesseract.so` / `.dylib`;
  `libtesseract554.dll` on Windows). Leptonica (`lept4j`) stays the real one.
- **.NET `Tesseract` 5.2.0:** it loads `x64/libtesseract50.so` and `x64/libleptonica-1.82.0.so` next to the
  application: link the first to `libtesseroxide_c.so`, the second to the installed Leptonica. On glibc ≥ 2.34
  it also needs a `libdl.so` symlink to `libdl.so.2` next to the application — with Tesseract as well.

What a binding gets from the C library:

- Leptonica images (`TessBaseAPISetImage2`, `ProcessPage`): the binding's own Leptonica creates the `Pix`;
  tesseroxide reads it through Leptonica's accessor functions found in the process — also when Leptonica was
  loaded with `RTLD_LOCAL`, as .NET does.
- All 140 `capi.h` functions are exported. 15 are stubs that write `Error: tesseroxide does not implement ...`
  and return NULL/FALSE: the 13 that return or take Leptonica `Boxa`/`Pixa`/`Pix` objects (`GetComponentImages`,
  `GetRegions`, `GetWords`, `GetThresholdedImage`, `GetInputImage`, `TessPageIteratorGetImage`, ...) and the two
  legacy-engine functions. `AnalyseLayout` returns NULL. Without the stubs .NET `Tesseract` would not load (it
  resolves every function it declares when the engine is created).
- Messages go through the C `stderr` stream, as Tesseract's do (gosseract reads the `Init` errors from a buffer
  it attaches to that stream).
- `capi.h` declares the enums as C enums with Tesseract's names, as Tesseract's header does, so bindgen-generated
  bindings get the same constant names (`TessPageSegMode_PSM_AUTO`, ...).

## C++ bindings

tesserocr, R `tesseract` and gosseract 2.4.1 compile against `tesseract/baseapi.h` and call the C++ class
`tesseract::TessBaseAPI` (mangled symbols), which tesseroxide does not provide. A C++ shim — a `TessBaseAPI`
class implemented over the C API — is realistic for narrow users: R `tesseract` uses 18 methods
(`Init`, `SetImage`, `GetUTF8Text`, `GetHOCRText`, `GetIterator`, `SetVariable`, `GetVariableAsString`,
`PrintVariables`, ...) plus the result iterator, and gosseract 2.4.1 about as many. tesserocr declares 64
`TessBaseAPI` methods and the iterator classes, several returning Leptonica objects, so it would need nearly the
full C++ API. gosseract's main branch has already moved to the C API.

## Reproducing

The commands used are plain binding test runs; the Linux container was `ubuntu:24.04` with the toolchains
from the distribution (OpenJDK 17 + Maven, .NET 8, PHP 8.3 + Composer, Ruby 3.2, Go 1.22, Python 3.12) and
Leptonica/Tesseract built by `docker/build_tesseract.sh`; tesseroxide was built in the container from the
working tree and installed with `scripts/install_capi.sh --compat`. Real and swapped runs used the same
tessdata directory (eng, deu, fra, osd from `tessdata_fast`).
