# Changelog

All notable changes to this project are documented in this file. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) (0.x: a minor release may break the API).
Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/).

The crate, the C library and the Python wheel share one version number.

## [Unreleased]

### Added
- Compiled archives for Linux x86-64 (glibc and static musl), Intel macOS and Windows x86-64, besides Linux arm64 and
  Apple silicon; every archive is tested on its own operating system before it is attached to the release.

## [0.1.0] - 2026-12-12

First public release. Compatibility target: Tesseract 5.5.4 with Leptonica 1.87
(LSTM engine). "Identical" below means compared byte by byte (outputs) or bit by bit (pixels, network values)
against those libraries on the reference sets recorded in `roadmap.md` (most of them recorded against
Tesseract 5.5.3; the 5.5.4 changes are listed under "Changed" and in `docs/upstream-5.5.4.md`). The comparisons
were made on macOS arm64, Linux arm64 and Linux x86-64, not every one on all three; parity with a Windows build
of Tesseract has not been established.

### Added

#### Recognition (LSTM)
- Reads Tesseract `.traineddata` files directly: network, unicharset (also embedded), recoder, dawgs and the
  model's config; all 321 models of tessdata_fast and tessdata_best load.
- Full LSTM network forward pass (convolve, fully connected, maxpool, LSTM incl. 2D/softmax/encoded variants,
  reversed, parallel, reconfig). Int8 (fast) models are bit-exact with Tesseract on macOS arm64, Linux arm64 and
  Linux x86-64; float (best) models on arm64 and, against GCC builds, on Linux x86-64 (x86-64 builds on the AVX2
  and AVX-512 paths; x86-64-v3 builds on the AVX2 path with `TESSEROXIDE_X86_MARCH=x86-64-v3`).
- Beam search with dictionaries (`RecodeBeamSearch`, user words and patterns), `lstm_choice_mode`, word
  confidences, inverted-line retry, multilingual recognition (`-l eng+tur`) with Tesseract's per-word language
  choice, embedded sub-languages, RTL/bidirectional text order.
- Runtime-selected int8/f32 kernels: NEON (sdot, i8mm), AVX2, AVX-VNNI, AVX-512 VNNI and scalar; x86 float
  accumulation order and dot-product tails per compiler and optimization level of the Tesseract build being
  matched; `std::sort` order of libc++, libstdc++ and MSVC STL.
- Batched recognition of several lines in one GEMM.

#### Page analysis
- Binarization: Tesseract Otsu, Leptonica Otsu and Sauvola (`thresholding_method` 0/1/2).
- Layout analysis for all page segmentation modes 0–13 (column/tab finding, tables, images, text lines,
  baselines, fixed-pitch detection, word spacing, paragraphs, CJK and Devanagari specifics), parallel and with a
  result independent of the thread count.
- Orientation and script detection (PSM 0, 1, 12) through a port of the legacy classifier's OSD subset and
  `osd.traineddata`.
- Result hierarchy with Tesseract's page/result iterators (block → paragraph → line → word → symbol).
- UNLV zone files (`.uzn`): with an input name set, every PSM except 1–3 recognizes the zones listed in
  `<image name>.uzn` instead of finding blocks, with Tesseract's `UZN file ... loaded.` message (CLI, `TessApi`,
  batch APIs; library users set `PageOptions::input_name`). A zone past the right/top image edge is an error
  where Tesseract aborts; zone pixels below the image or above its first row read as white.

#### Input and output
- Image readers pixel-identical to Leptonica `pixRead` with Tesseract's `SetImage` conversions: PNG, JPEG
  (sequential/progressive, Huffman/arithmetic, lossless; ported from libjpeg-turbo), TIFF (multi-page, BigTIFF;
  LZW, Deflate, PackBits, CCITT G3/G4, JPEG, ZSTD, LZMA; libtiff semantics), BMP, PNM, GIF, WebP and
  JPEG 2000 (ported from OpenJPEG, including HTJ2K).
- Renderers identical to Tesseract: txt, TSV, hOCR, ALTO, PAGE XML, box, lstmbox, wordstrbox and searchable
  PDF (with ports of zlib deflate, the libjpeg-turbo encoder and a G4 encoder for identical PDF streams; PDF
  with the exception under "Known limitations").
- All 633 Tesseract parameters are accepted (`-c name=value`, config files) and listed by `--print-parameters`;
  77 of them are applied, training modes and UNLV output (5) end in an error, the others have no effect. The
  command line warns when a parameter is changed that Tesseract uses outside the legacy engine and tesseroxide
  does not implement. `docs/parameters.md` lists all of them by status.

#### Interfaces
- `tesseroxide` command line, also installed as `tox`: Tesseract-compatible arguments, output files, messages
  and exit codes; pytesseract's own test suite passes.
- `--jobs N|auto` (`TESSEROXIDE_JOBS`) page-parallel batch mode for multi-page TIFFs and image lists with
  output identical to sequential runs; `--threads N` for in-page threads.
- Rust library: `Engine`/`Session` line API, `Engine::recognize_page(s)`, `MultiEngine`, and the
  Tesseract-style `compat::TessApi`.
- C ABI `libtesseroxide_c` with a `capi.h` source-compatible with Tesseract's (125 of its 140 functions; the rest exported as stubs) and
  a runtime bridge for Leptonica `Pix*` inputs.
- Python binding (PyO3) with a pytesseract-like API, batch recognition and the GIL released during work.
- Tessdata discovery following Tesseract's rules plus the common package directories; models are not bundled.
- Works with existing Tesseract bindings (`docs/bindings.md`, tested against Tesseract 5.5.4): pytesseract,
  OCRmyPDF, node-tesseract-ocr, PHP `tesseract_ocr` and Ruby `rtesseract` through the executable; Tess4J,
  .NET `Tesseract`, Rust `tesseract`/`leptess` and gosseract's C API branch through the library.
- `scripts/install_capi.sh`: installs the C library, the header and `tesseroxide.pc`; `--compat` adds the
  `libtesseract.so.5`/`.so.5.5`/`.5.dylib` names, a `tesseract.pc` and a C++ `tesseract/publictypes.h` in
  `lib/tesseroxide/compat` for bindings that look for Tesseract by name.
- C ABI: `TessBaseAPIIsValidWord` (same values as Tesseract 5.5.4 on 180/180 word/language cases); the 15
  functions that return Leptonica objects or need the legacy engine are exported as stubs returning NULL/FALSE
  with an error message, so that bindings resolving every symbol at load time (.NET `Tesseract`) load the library.

#### Project
- Reference harness, comparison tools (`--features dev-tools`), fuzz targets, PGO build scripts, CI and
  benchmark workflows.
- `NOTICE` with the attributions of all ported code (Tesseract, Leptonica, libjpeg-turbo/IJG, libtiff, zlib,
  OpenJPEG, C++ standard library algorithms); `THIRD-PARTY-LICENSES` with the license texts of the statically
  linked Rust crates, generated by `scripts/third_party_licenses.py` and shipped in the wheel and release
  archives.

### Changed
- Compatibility target moved from Tesseract 5.5.3 to 5.5.4 (`docs/upstream-5.5.4.md` audits every upstream
  change); `--version` and `TessVersion()` report `5.5.4+tesseroxide.<version>`, and `--version` lists the
  compiled-in image codecs instead of only the PNG crate. (The `+` label replaces `5.5.4-tesseroxide-<version>`,
  which OCRmyPDF rejected as an invalid Tesseract version and SemVer orders before 5.5.4.)
- `capi.h` declares the enums (`TessPageSegMode`, `TessOcrEngineMode`, ...) as C enums like Tesseract's header,
  instead of `int` typedefs with `#define` constants; bindgen-based bindings (Rust `tesseract-sys`) get the same
  constant names as with Tesseract. ABI unchanged.
- ALTO: word confidence `WC` printed as `confidence / 100` with two decimals as in 5.5.4 (`0.05`, `1.00`; was `0.5`, `0.100`).
- Paragraph bounding boxes (TSV level 3, hOCR `ocr_par`, ALTO `TextBlock`) are the union of the paragraph's
  full row boxes, as in 5.5.4.
- ALTO `<fileName>` and PAGE XML `imageFilename` / `externalRef` escape the input name (`&`, `<`, `>`, quotes).
- Two parameters added by 5.5.4: `chop_max_seam_evals`, `chop_max_seam_evals_pass` (accepted and listed;
  Tesseract uses them in the legacy engine only).
- Malformed models are rejected with Tesseract 5.5.4's messages (`Error: Failed to load the LSTM model from
  <path>`, `Failed loading language '<lang>'` and the specific unicharset/recoder/network checks, invalid
  inttemp counts in `osd.traineddata`) instead of tesseroxide's own error lines.
- Paragraph iteration (`RestartParagraph`, paragraph direction at the paragraph start) follows 5.5.4.
- The reference builds (`docker/build_tesseract.sh`, CI) build Tesseract 5.5.4.
- CI runs on pinned images instead of `ubuntu-latest`/`windows-latest` (x86-64 reference on both `ubuntu-24.04`,
  GCC 13, and `ubuntu-26.04`, GCC 15 for x86-64-v3; `macos-14` dropped), the compiler version is part of the
  Tesseract cache key, and a reference run uploads `env.txt` (compiler and its default `-march`, CPU, the SIMD
  paths both engines chose), `forward_matrix.tsv` and unified diffs of the first differing pages. The MinGW
  reference job copies the WIN32 `libtesseract55.a` to the name the harness links and adds `-lws2_32`.
- CI also tests the bindings on Linux x86-64 (GCC 13): the Rust tests of the C library and the Python module,
  the C examples linked against libtesseract and `libtesseroxide_c` (`capi/examples/compare.sh`, which now
  exits with 1 on any difference), and `python/tests` with the built wheel next to Tesseract 5.5.4.

### Fixed
- Several languages (`-l eng+tur`): a language that recognizes nothing in a word is rated by the number of blobs in
  the word, as in Tesseract, and no longer replaces what the other language read there (50 of 4,720 runs with
  eng+tur and tur+eng differed from Tesseract 5.5.4, now none).
- Images whose pixels need far more memory than the file are refused before the memory is allocated, with
  Leptonica's messages: a 281 KB PNG (40000 x 40000, 1 bpp palette with transparency) asked for 6.4 GB and aborted
  the process. The limits apply to the depth that is allocated (PNG, TIFF, GIF, JPEG 2000) and to the image that is
  converted for recognition; memory that is not available is an error, not an abort.
- PNG files with a damaged, repeated or misplaced optional chunk (text, colour, resolution, transparency) are read
  like libpng reads them; they were refused. 12,000 files with random optional chunks give the same pixels,
  resolution and palette as Leptonica (4,790 before).
- Multi-page TIFF: when a page cannot be read, the reason is printed, also with `--jobs`: Leptonica's line, or
  `Error: cannot read page N of the TIFF file, stopping there: ...` where Leptonica prints nothing. The output still
  ends before that page with exit code 0, as in Tesseract. `io::decode_pages` returns the reason to library users.
- The CLI, the C library and the Python package recognize images up to Tesseract's limit of 32767 x 32767 pixels; they
  refused more than 50 million (A3 at 600 dpi has 70 million). Text, TSV and hOCR of 8 pages from 70 to 1,074 million
  pixels are identical to Tesseract 5.5.4. The Rust API keeps 50 million as its default (`Options::max_input_pixels`).
- `--psm 0` refuses images over 32767 pixels per side with Tesseract's `Image too large` message. A CMYK TIFF with
  fewer than four samples per pixel is an error (was a panic).
- Searchable PDF: 1 bpp pages whose CCITT G4 data has an odd length now include the alignment byte libtiff
  adds, so the PDF is byte-identical to Tesseract's (76/76 over the 38 Tesseract test images x PSM 3/6; was
  42/76).
- `--psm 2` behaves as in Tesseract 5.5.4: prints the page orientation to stderr, writes no output files and
  exits 0 (2 for unreadable images); with `-c tessedit_pageseg_mode=2` the page is recognized normally.
- `--psm 9` removes the circle around the word before segmentation, as Tesseract does.
- A unicharset line with garbage after the properties number loads as in Tesseract (160/160 random model
  mutations now behave identically).
- In-memory model loading (`Init` with data, C API `TessBaseAPIInit5`) prints Tesseract 5.5.4's error lines;
  `TessBaseAPIInit5` honours its engine-mode argument.
- PDF `/CreationDate` is written in local time with the UTC offset, as Leptonica writes it (was UTC), so PDFs
  are byte-identical to Tesseract's when written in the same second (18/18 runs over 6 time zones); Windows
  still writes UTC.
- C ABI: messages go through the C library's `stderr` stream like Tesseract's `fprintf(stderr)`, so callers that
  redirect or buffer that stream receive them (gosseract's `Init` error test passed only with Tesseract).
- C ABI: `TessBaseAPISetImage2` finds Leptonica also when it was loaded with `RTLD_LOCAL` (.NET, Python
  `ctypes` on Linux), where the `Pix*` bridge failed before.
- C ABI: `const char*` results stay valid for as long as libtesseract's. `TessBaseAPIGetUnichar`,
  `GetStringVariable`, `GetDatapath`, `GetInputName`, `GetInitLanguagesAsString` and the script name of
  `DetectOrientationScript` freed the previous result when called again; the language name of a word, choice
  texts and `TessResultRendererExtention` were freed with their iterator or renderer. The `TessDelete*`
  functions no longer depend on the contents of the text or array, which the caller may have changed.
- `capi.h` no longer declares `fputs` and `dlsym`: a C++ program that included it before `<dlfcn.h>` did not
  compile with glibc.
- x86-64: a Tesseract compiled for x86-64-v3 (GCC's default `-ffp-contract=fast` with FMA available) can now
  be matched: `TESSEROXIDE_X86_MARCH=x86-64-v3` switches the FMA contraction table (activation interpolation,
  LSTM cell update, word/choice confidences, layout multiply-adds, `LLSQ`) and the DotProductAVX/SSE/Generic
  tails to that build's code. This is what Ubuntu 26.04's `amd64v3` package variant produces (its `gcc-15` is
  configured `--with-arch-64=x86-64-v3`; GitHub's `ubuntu-26.04` runners use it): against Tesseract 5.5.4 built
  there, the default (baseline x86-64) flavor gave TSV 50–51/60 and hOCR 58–59/60 pages per mode and best-model
  forward 0/88 lines bit-exact; with the v3 flavor everything is identical (details in `roadmap.md`). The
  JPEG 2000 9/7 wavelet and ICT follow the same switch (an OpenJPEG built by that compiler contracts like the
  arm64 build: 347/347 files identical); OSD is identical in both modes. Default-mode speed is unchanged.
  `docker/ref_suite.sh` selects it when the reference compiler targets FMA by default.
- `tests/uzn.rs`: the TSV zone-order test compares confidences exactly only where the build rounds them like
  the macOS arm64 Tesseract that produced the expected file; elsewhere every other column stays byte-exact
  and `conf` must agree within 0.01 (an x86-64 GCC build of Tesseract itself prints 96.823975 where arm64 and an
  x86-64-v3 build print 96.823967).

### Security
- `ruzstd` raised to 0.9.1 (RUSTSEC-2026-0344: a small ZSTD-compressed TIFF strip could expand to gigabytes
  in one block); regression test added.
- Small files can no longer make the image readers allocate gigabytes for other data than pixels: JPEG 2000 headers
  with many tiles and components (49 KB asked for 35 GB), LZMA-compressed TIFF strips (625 KB expanded to 4 GB) and
  PNG colour profiles (up to 1 GB; no longer read).
- Crafted models with a layer without output (a panic) or a huge convolution window (gigabytes of memory) are refused.

### Known limitations
- No legacy OCR engine (OEM 0/2 fall back to LSTM; only the OSD subset of the legacy classifier is ported) and
  no training tools.
- C ABI: no layout-only `AnalyseLayout`, no functions returning Leptonica `Boxa`/`Pixa`/`Pix` (stubs), no UNLV
  output, monitor cancel/deadline accepted but not acted on; `SetRectangle` on a colour image recognizes the
  colour crop where Tesseract uses its grey image. No C++ API: bindings built on `tesseract/baseapi.h`
  (tesserocr, R `tesseract`, gosseract 2.4.1) cannot use tesseroxide.
- Leptonica's error lines from page layout (`Error in boxClipToRectangle` / `pixScanForForeground`) are not
  written to stderr (seen on 1 of 72 images).
- 16 bpp images are thresholded from the high byte only (Tesseract uses two 8-bit channels); ordinary 16-bit
  scans give identical results, a file whose high bytes are all zero does not.
- Colour palette images (8 bpp): Tesseract recognizes a line that is exactly as high as the model's input (36 pixels)
  from the palette indices instead of the colours, which gives wrong text; tesseroxide uses the colours.
- `osd` together with other languages: `-l eng+osd --psm 1` gives other detection scores than Tesseract, and
  `-l osd+eng` stops with an error where Tesseract recognizes the page.
- Damaged TIFF files: Tesseract still returns some RGB pages (damaged JPEG strips, unknown compression) where
  tesseroxide stops with a message, and it exits with 1 where tesseroxide exits with 0 if libtiff refuses the first
  directory. `-c tessedit_page_number=N` does not reach a page behind one that cannot be read. The compressions NeXT,
  ThunderScan, PixarLog, JBIG, SGILog and LERC are not supported.
- Images with an alpha channel in formats other than PNG: Tesseract's Otsu binarization also uses the alpha channel,
  tesseroxide does not. The result differs only if the transparency varies within the image.
- 178 parameters that Tesseract uses outside the legacy engine, mostly in the page layout, have no effect, for
  example `textord_tabfind_find_tables`, `paragraph_text_based` and `tessedit_write_images`. For a few applied
  ones some values give a different result (`docs/parameters.md`).

[Unreleased]: https://github.com/cafercangundogdu/tesseroxide/compare/v0.1.0...main
[0.1.0]: https://github.com/cafercangundogdu/tesseroxide/releases/tag/v0.1.0
