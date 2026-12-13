# tesseroxide roadmap and status

tesseroxide aims to be a drop-in replacement for the LSTM engine of Tesseract 5: full-page OCR, a
Tesseract-compatible CLI and C ABI, a Rust library and a Python binding.

## Scope

- **Bit-exactness.** Line recognition targets bit-exact results with the Tesseract build of the same
  platform. Compared so far: macOS arm64, Linux arm64 and Linux x86-64; the reference suite has never run on
  Windows (see "Open"). For page layout the minimum target is identical text; the reference suites below compare
  the output files byte by byte and record where that holds.
- **Not ported:** the legacy OCR engine (OEM 0) and the training tools. Orientation and script detection
  (OSD) is supported, through the subset of the legacy classifier that it needs.

The item numbers used below group the work: 1 correctness per platform, 2 page level, 3 input, output
and parameters, 4 interfaces for existing Tesseract users, 5 performance, 6 validation on real data.

## Status by area

| Item | Status |
|---|---|
| 1.1 CI | ✅ `.github/workflows/ci.yml` (5 platforms + reference + Intel SDE). Locally reproducible in Linux arm64/x86_64 Docker. Runner images pinned since 2026-11-11 (see "CI run of 2026-11-11" in Current status). |
| 1.2 x86 SIMD real hardware | ✅ AVX2 / AVX-VNNI int8 on a real i9-14900K, AVX-512 paths on Intel SDE in CI; AVX-512 tiled f32, the -O3 AVX-512 tail and the AVX-512 VNNI int8 kernel against Tesseract on an AVX-512 Xeon in CI (2026-11-11, x86-64 GCC 13 build); open: an x86-64-v3 build on AVX-512 hardware |
| 1.3 x86 float order | ✅ Tesseract's AVX/AVX-512/SSE/FMA selection ported; unit-tested with scalar emulation. Best models bit-exact (88/88 lines) on the AVX2 path against GCC 15 builds for x86-64 and x86-64-v3 (Rosetta, 2026-11-11); the AVX-512 path against a real AVX-512 reference is still open (see Current status) |
| 1.4 libstdc++/MSVC sort | ✅ `src/cxxsort.rs`: sort + nth_element (libc++/libstdc++/MSVC); per-compiler FMA table (GCC/clang differences: LLSQ add/remove). **In Linux arm64 (GCC 13) and Linux x86_64 (SSE) Docker all checks are identical**: bit-exact dumps, page PSM 3/4/6/11 304+120, OSD, JPEG 2000 347/347, CLI 46/46 |
| 1.5 All languages | ✅ 321 models load. CLI text identical to Tesseract: fast PSM13 **805/805**, PSM7 **805/805**; best PSM13 **800/800**, PSM7 798/800 (remaining: chi_sim_vert/chi_tra_vert best PSM7 one line each) |
| 1.6 Fuzz | ✅ 6 targets; F1–F5 fixed, re-run 15 min/target: 0 crashes/OOM/timeouts; minimized samples in a regression test |
| 2.1 Binarization | ✅ 3 methods pixel-for-pixel identical |
| 2.2 Page layout | ✅ PSM 3/4/6/11: eng 304/304, tur 120/120 — txt/tsv/hocr/box byte-identical to Tesseract; RTL, multilingual, CJK (including vertical), Devanagari model configs |
| 2.3 tospace | ✅ hard set 120/120 |
| 2.4 Other PSM | ✅ All PSMs (0–13): 3/4/11 eng 304/304, tur 120/120 byte-identical; PSM 1/12 (with OSD) 346/346 identical |
| 2.5 OSD | ✅ the legacy classifier's OSD subset + osdetect; PSM 0 264/264 byte-identical; CLI/C API/Python wired up |
| 2.6 DPI | 🟡 partial |
| 2.7 Parallelism | ✅ 1 and 8 threads identical result |
| 3.1 Image formats | ✅ PNG/JPEG/TIFF(+BigTIFF, ZSTD/LZMA…)/BMP/PNM/GIF/WebP/**JPEG 2000**: 283+168+327 files pixel-identical to Leptonica (Leptonica rejects tiled TIFF too) |
| 3.2 Output renderers | ✅ 42/42 byte-identical (PAGE XML: 32, 10 intentional — Tesseract's memory bug) |
| 3.3 PDF | ✅ byte-identical on the initial reference cases (except date); JPEG 2000 input via /JPXDecode 13/13. Later found and fixed: odd-length G4 streams lacked libtiff's alignment byte (now 76/76 over the 38 Tesseract test images x PSM 3/6, 153/155 on a wider generated set) |
| 3.4 Original coordinates | ✅ word/symbol boxes identical |
| 3.5 Multilingual | ✅ all scenarios identical |
| 3.6 Parameters | 🟡 all 633 accepted and listed (`--print-parameters` byte-identical to Homebrew's Tesseract), 77 applied, 178 used by Tesseract but not implemented: [docs/parameters.md](docs/parameters.md) |
| 3.7 Result iterator | ✅ |
| 3.8 RTL | ✅ 14 RTL models (fast+best) × PSM 13/7: 280/280 identical |
| 4.1 CLI | ✅ pytesseract in its own package **56/56** (identical to Tesseract); all output files byte-identical. Minor difference: empty/partial PDF file behaviour on the error path |
| 4.2 C ABI | ✅ 125 of 140 functions (the other 15 exported as stubs); example C program identical with both libraries; existing bindings: docs/bindings.md |
| 4.3 Python | ✅ PyO3 (confidence field now populated) |
| 4.4 Tessdata discovery | ✅ |
| 4.5 Release | 🟡 metadata, `dev-tools` feature, release profile ready; first release: crates.io only (checklist in `docs/release.md`) |
| 4.6 License | ✅ LICENSE + NOTICE |
| 5.1 AVX-VNNI | ✅ written; on-hardware verification in CI |
| 5.2 Activation | ✅ (i0, i1-i0) pair tables: a single load per strip in the NEON search (~13%). Merging gate+cell+quantization into one pass was tried: no gain (the bottleneck is the search computation, not memory) |
| 5.x Batched forward pass | ✅ `forward::forward_batch` / `Session::recognize_batch`: the lines' LSTM steps in one GEMM (best eng single thread 49 -> 77 lines/s); `recognize_lines` and page recognition in groups (2 for the int8 model, 8 for f32) |
| 5.3 Page layout (Leptonica operations) | ✅ morphology (run/counter), connected components (run + union-find), foreground border/count (word level), imagefind total area table, topitch balance count, Otsu histogram: PSM 3 page single thread 2462 -> 1401 ms (8 pages). Preprocessing scaling is ~5% of line time, left untouched |
| 5.4 target-cpu / PGO | ✅ target-cpu=native gives no gain (kernels are selected at runtime). **PGO in the release pipeline**: `scripts/pgo.sh` (data → instrumented build → training workload → `llvm-profdata` → `-Cprofile-use`, `--verify` = byte-identical to plain release on 77 cases), `.github/workflows/release.yml` (linux x86_64/aarch64, macOS arm64; tags + manual). M2 Pro: lines +3%, pages +2%; x86_64 (i9 E-cores): −2% / −1.5% → plain binaries for x86_64 unless CI bench shows a gain |
| 5.z Throughput / batch mode | ✅ page-level parallelism: CLI `--jobs N|auto` / `TESSEROXIDE_JOBS` (multi-page TIFF, image lists; output byte-identical to sequential incl. stderr), `Engine/MultiEngine::recognize_pages(_each)` (shared model), `TessApi::recognize_images`, Python `images_to_outputs`, C `TesseroxideBaseAPISetJobs`. x86 16 E-cores: `--jobs 16` 1310 pages/min (16 processes 1359) vs 442 with 16 in-page threads and 713 for 16 Tesseract processes; `--jobs 8` 1019 > 8 processes 933. README "Server deployment" |
| 5.x Performance | ✅ layout analysis parallel (`src/page/par.rs`, result independent of thread count), macOS QoS, NEON/SSE2 in Leptonica operations + word-level algorithms. Page PSM 3 (8 pages): tesseroxide 1 thread ~1.4 s / 8 threads ~0.9 s, Tesseract ~5.3 s (3.8× / ~5.8×). PSM 7 crop 0.33 ms/line (including Tesseract's fixed-pitch analysis) |
| 5.y SIMD/Mac audit | ✅ `src/simd.rs` (NEON / SSE4.1 / scalar, 4×i32); JPEG IDCT+color+sampling, JPEG encoder FDCT/quantization, JPEG 2000 DWT 5/3 and 9/7 (NEON/SSE2/AVX2, matching OpenJPEG's platform FMA behaviour), OSD class pruner (SWAR+NEON/SSE2), TIFF predictor, G4, zlib match search, Leptonica scaling. JPEG 2000 code blocks/components and JPEG bands are threaded. Decoding: JPEG2000 ~4.5×, TIFF RGB 3.2×, JPEG 2–2.6×, PNG 2–4.7×; OSD 1.3–1.9×. Single QoS policy (`platform::worker_qos`, default user-initiated). Deliberately NOT used: Accelerate/BNNS/AMX (accumulation order → breaks bit-exactness), vImage (Leptonica rounding), prefetch (slowed things down), `target-cpu=apple-m1` (no measurable difference), i8mm (sdot is faster on M2); PGO +3–5%, documented but off |
| 6.1 Real data | 🟡 FUNSD 10.7k line crops: 97–98% identical text, 3.4× faster (measured before the line API moved to the page textord path); a page-level real-data benchmark has not been run yet |

Further verification notes:
- Linux arm64/x86_64 Docker verification: all identical. Known: Ubuntu's older libjpeg-turbo/libtiff versions read 16 files differently (a version difference, not tesseroxide); Tesseract's QLSQ `long double` (128-bit on Linux arm64, 80-bit on x86) is double in tesseroxide — no test difference, hidden risk.
- Library `Session` identical to Tesseract (RTL order, sub-languages); library-mode langqa 805/805 + 800/800. Raw behaviour `*_raw`.
- CLI error paths and stderr identical to Tesseract (stderr+exit code 350/350; 1100+ corrupt files including truncated JPEGs identical).

## Optimization work (2026-10-05/06)

Every item kept output bit/byte-identical (tests with float tol 0, corpus, layers, CLI, PSM 3/4/6/11 at 1 and 8 threads, stderr 188/188, pytesseract 56/56).

1. GCC x86 dot-product tail per compiler AND optimization level (`TESSEROXIDE_X86_DOT_TAIL=fused|gcc-o3|gcc-o2`, default gcc-o3); best models 0/88 → 88/88 on GCC builds.
2. x86 activations: pair-table port; gather on P-cores, pair table on E-cores/GDS-affected CPUs.
3. Tiled f32 GEMM across batched lines (12.9 → 48.6 GMAC/s; best eng 49 → 80 lines/s on i9) and tiled AVX-VNNI int8 (87 → 179 GMAC/s). AVX-VNNI/AVX2 int8 validated on real hardware (i9-14900K).
4. Dynamic row-block work distribution, CPU topology detection, hybrid default = physical P-cores, opt-in TESSEROXIDE_PIN; `to_pix` copy removed; MADV_HUGEPAGE for big buffers on Linux.
5. libtiff CCITT G3/G4 + LZW ports, zlib 1.2.12 inflate port (libdeflate-style fast loop): G4 24.9 → 8.0 ms, LZW 43 → 6 ms on i9; 9,207 mutated TIFFs identical to Leptonica.
6. libjpeg-turbo NEON/SSE2/AVX2 ports (IDCT, color, upsampling, encoder FDCT/quant/Huffman) + Huffman fast path: JPEG now at or faster than libjpeg-turbo.
7. OpenJPEG T1 64×64 / HT / DWT optimizations; JP2 2.5–4.5× faster than OpenJPEG at 8 threads.
8. `vpmaddubsw` int8 path: measured, bit-exact, no gain on Raptor Lake → rejected.
9. Layout serial parts: packed 1-bpp Leptonica ops, incremental seedfill, banded edge tracing, speculative parallel sweeps: layout 186 → 84 ms (M2, 8t) for 8071; pages −16% (1t) / −35% (8t).
10. Batch mode `--jobs N|auto` (+ library/Python/C API): 1309 pages/min vs Tesseract 747 on 16 E-cores; README "Server deployment".
11. PGO pipeline (`scripts/pgo*.sh`, `.github/workflows/release.yml`): +3.2%/+2.3% on aarch64, −2% on x86_64 → tags build PGO for aarch64 only.

## Parallel scaling (2026-10-06)

Output byte-identical for every job/thread count (tests with float tol 0, corpus 60/60+60/60, layers 29/29, CLI 130/130, PSM 3/4/6/11 at 1 and 8 threads 304/304 + 120/120, stderr parity vs Tesseract 220/220 incl. image lists with `--jobs 1/2/4/8/16`, `batch_compare` 120/120 incl. multi-page TIFFs, pytesseract 56/56).

1. **Root cause of `--jobs 8` < 8 processes on the x86-64 test server (−21 %)**: not the allocator itself but transparent huge pages. `io` advises page buffers ≥ 16 MB `MADV_HUGEPAGE`; with `defrag=madvise` on a long-running, fragmented host every such first touch does synchronous direct compaction (~500 stalls per 38-page run, 99 % failing) that migrates/unmaps pages under the address-space lock, and in one process with 8 workers every unmap/migration needs TLB-shootdown IPIs to all 8 CPUs (300k–900k per run, `munmap` 30 ms each). Separate single-threaded processes only pay the compaction. Fix: `platform::Thp`, default `batch` = `PR_SET_THP_DISABLE` while a multi-worker batch runs (`TESSEROXIDE_THP=off|on`): `--jobs 8` 788 → 1386 pages/min (fragmented), 1037 → 1394 (unfragmented). Single pages keep THP (no loss when unfragmented; `TESSEROXIDE_THP=off` gains +14 % 1 thread / +35 % 8 threads on fragmented hosts).
2. Allocator: glibc tunables (+7 % at 16 workers only, +19–25 % RSS), mimalloc 2.2 (slower: purging), system mimalloc 2.0 and an in-tree large-block cache (within noise once THP is handled) — none enabled; README documents the tunables.
3. **Persistent worker pool** `page::par::run` (caller participates, unclaimed shares run on the caller → nested use cannot deadlock or oversubscribe; logical CPUs − 1 workers): 8 in-page threads +7 %, 16 +8 % on the x86-64 server. `Engine::recognize_lines` keeps scoped threads (pool measured no gain for coarse line batches). Optional worker spinning measured: no gain, not added.
4. Global budget: batch workers run the whole page (decoding included) inside their `with_threads` share; `page_threads()` honours it; CLI `--threads N`.
5. Placement: CLI default `pmask_main` on hybrid Linux (i9-14900K −8 %; no-op on Mac/non-hybrid), batch workers drop the inherited P-core mask; opt-in `TESSEROXIDE_NUMA=1` per-node batch workers (cross-node not measured yet).
6. x86-64 server (16 cores, 38 pages): `--jobs 8` 1040 → 1462 (8 processes 1445), `--jobs 16` 829 → 1367; 152 pages: `--jobs 16` 1492 → 2790 (16 processes 2614). `scripts/par_scaling.sh` (jobs / processes / threads / Tesseract / previous binary, interleaved).

## Memory (2026-10-06): peak RSS at or below Tesseract for single pages

All outputs unchanged (full suite + base-vs-new A/B on 916 io/layout inputs and 150 multi-page TIFF variants).

- `io::Image` packed storage (1/2/4/8/16 bpp rows, 32 bpp words; **API change**: `data: Vec<u32>` → accessors), lazy TIFF pages, recognition/PDF source share pixels (`SourceImage::split`), no gray/binary copies.
- Layout: photo mask and non-text map packed (`PBits`), one packed page image for line and image finding, byte image released during line search and after component finding.
- Recognition: batch scratch handed between contexts (one set per session), network weights only in packed form, traineddata components borrowed.
- PDF: rebuilt source moves into `PdfImage`; JP2: single full tile moved, not copied; `MADV_HUGEPAGE` opt-in (`TESSEROXIDE_DECODE_HUGEPAGE=1`).
- Tools: `--features memprof` (per-stage heap, `TESSEROXIDE_MEMPROF=1`), `scripts/membench.sh`.
- x86-64 Linux: 3600x4800 PSM 3 157 → 57 MB (Tesseract 93), `--jobs 8` 38 pages 922 → 256 MB; heap peak 173 → 44 MB; pages 8 × PSM 3 1 thread −22 %.
- Remaining: with in-page threads glibc arenas + per-thread recognition buffers (~60 MB at 8 threads on an A4 page; allocator owned by the batch work); 1 bpp inputs still get a full 8 bpp recognition image.

---

## Current status (2026-11-10)

This section consolidates the sections above; where they differ, this is the current state.

Compatibility target: Tesseract 5.5.4 / Leptonica 1.87. The numbers in the sections above were measured
against Tesseract 5.5.3; the 5.5.4 changes and their verification are below and in
[docs/upstream-5.5.4.md](docs/upstream-5.5.4.md).

**Done and verified (numbers in the sections above):**
- LSTM line recognition, fast (int8) and best (float) models, all 321 tessdata_fast/best models load (1.5);
  multilingual `-l a+b` (3.5), user dictionaries/patterns, `lstm_choice_mode`, RTL/bidi (3.8).
- Page level: binarization (2.1), layout analysis for all PSMs 0–13 (2.2, 2.4), word spacing (2.3), OSD for PSM 0/1/12 via the legacy classifier's OSD subset (2.5), result iterator
  (3.7), original-image coordinates (3.4), UNLV zone files (`.uzn`; 24 stdin / multi-page TIFF / image-list /
  `--jobs` / PSM 0 cases and 12 PSM 0 OSD cases identical to Tesseract 5.5.3; the fixture outputs in
  `tests/data/uzn` are unchanged in 5.5.4).
- Input: PNG, JPEG, TIFF (multi-page, BigTIFF, LZW/Deflate/PackBits/CCITT/JPEG/ZSTD/LZMA), BMP, PNM, GIF, WebP,
  JPEG 2000 — pixel-identical to Leptonica on the reference corpora (3.1).
- Output: txt, TSV, hOCR, ALTO, PAGE XML, box/lstmbox/wordstrbox, searchable PDF (3.2, 3.3; PDF with the
  exception listed under "Open"); all 633 parameters accepted and listed, `--print-parameters` byte-identical to
  Homebrew's 5.5.4; 77 of them applied, see "Open" (3.6).
- Interfaces: Tesseract-compatible CLI `tesseroxide` / `tox` incl. pytesseract's own suite 56/56 (4.1), C ABI
  125 of 140 `capi.h` functions (4.2), Python binding (4.3), tessdata discovery (4.4), LICENSE + NOTICE (4.6).
- Performance: batched/tiled GEMM, parallel layout analysis, page-parallel batch mode (`--jobs`), SIMD image
  codecs, memory reductions (5.1–5.4 and the optimization work above); fuzzing (1.6).

**Tesseract 5.5.4 (2026-11-10/11):**
- Page matrix: 209 CLI jobs over the tesseract-ocr/test images (PSM 0/1/3/4/6/11/12; eng, heb, ara, hin and
  mixes such as `eng+heb`, `heb+eng`, `hin+eng`, `deu+eng`, `eng+deu+fra`; `page_xml_level=1` variants), outputs
  `txt tsv hocr alto page box lstmbox wordstrbox` compared byte by byte (version string and PAGE XML timestamps
  normalized): txt, TSV, hOCR, ALTO, PAGE XML and box output identical to Tesseract 5.5.4 in **209/209** jobs,
  exit codes identical in 209/209 (Tesseract 5.5.3 crashes in 14 of them on RTL PAGE XML polygons). Re-run on
  the merged tree on 2026-11-11 with Homebrew Tesseract 5.5.4, macOS arm64.
- Corrupt models against Homebrew Tesseract 5.5.4 (stdout, stderr, exit code): crafted eng models 21/21,
  crafted `osd.traineddata` variants × (`--psm 0`, `--psm 1`, `-l osd --psm 0`) 21/21, multi-language mixes
  of good/bad/missing models 9/9, random byte mutations of the lstm/unicharset/recoder components 159/160 (the
  remaining case: see "Open").
- `min_characters_to_try` for the OSD pass: 5 images × PSM 0/1 × 7 values 70/70.

**CI run of 2026-11-11 and the x86-64-v3 reference:**
- Linux x86_64 reference failed (TSV 50–51/60 and hOCR 58–59/60 pages per PSM/language, best-model forward 0/88
  lines bit-exact, CLI TSV 9/10) while txt/box/crop boxes/fast forward were identical. Cause: the
  `ubuntu-latest` label had moved to the `ubuntu-26.04` image, whose apt uses Ubuntu's `amd64v3` package
  variant; that variant's `gcc-15` is configured `--with-arch-64=x86-64-v3`, so the "default flags" Tesseract
  build there has FMA and GCC contracts multiply-adds (`100 + 5 * certainty` -> 1-ulp TSV confidences,
  `Tanh`/`Logistic` interpolation, the LSTM cell update, the DotProductAVX/SSE tails, layout).
- Evidence (Docker, linux/amd64 under Rosetta, AVX2/FMA exposed, Tesseract's own AVX2 path): Tesseract 5.5.4
  built by GCC 15.2 for x86-64 (stock Ubuntu 26.04) -> every check identical with the current tree (forward
  176/176, page 8 × 60 pages × txt/tsv/hocr/box, crop boxes 120/120 + 66/66, CLI 14/14); built by the amd64v3
  `gcc-15` (default `-march=x86-64-v3`) -> exactly the CI numbers (same pages, TSV 51/60 psm3 eng, best forward
  maxdiff 1.9e-6..6.2e-6). GCC 13 vs GCC 15 at the same `-march` do not differ in the dot products
  (disassembly); Tesseract 5.5.4's `simddetect.cpp` change only moves the detector's initialization.
- `TESSEROXIDE_X86_MARCH=x86-64-v3` (src/act.rs `X86Level`, disassembly-derived site table): against the v3
  build every check identical — forward fast 88/88 and best 88/88, beam/e2e, page PSM 3/4/6/11 × eng/tur
  480/480 pages × txt/tsv/hocr/box, corpus 60/60 + 60/60, crop boxes 120/120 + 66/66, CLI 14/14, TESSEROXIDE_REF
  tests. `docker/ref_suite.sh` sets it when `$CC` targets FMA by default.
- Default flavor after the change, same checks, all identical: GCC 13.3 (Ubuntu 24.04, x86-64, AVX2 path) and,
  natively, GCC 15.2 on Linux arm64 (Ubuntu 26.04; CI only covers GCC 13 there) — the arm64 GCC contraction
  table holds for GCC 15.
- Not verified here: AVX-512 hardware (Tesseract's DotProductAVX512F; the CI maxdiffs 1.7e-6..5.6e-6 differ from the
  AVX2 reproduction's, consistent with an AVX-512 runner; DotProductAVX512F's v3 disassembly is the same as the
  baseline one), AVX-VNNI/AVX-512 VNNI int8 kernels in page runs, clang `-march=x86-64-v3` builds (clang
  contracts less), Ubuntu's amd64v3 `libtesseract5` package (autotools `-O2`).
- v3 flavor outside the network (2026-11-11): OpenJPEG 2.5.4 built by the amd64v3 `gcc-15` with the distribution
  flags decodes all 347 files of ref/io/jp2 to exactly the Homebrew arm64 (fused) component dumps (252/347 equal
  to the x86-64 build), so the JPEG 2000 9/7 DWT and ICT now follow `TESSEROXIDE_X86_MARCH` too: 347/347
  identical in v3 mode, 347/347 against the x86-64 build in the default mode. OSD `--psm 0` on 264 images:
  264/264 identical in both modes (the v3 and x86-64 Tesseract builds print the same OSD output there).
- Default-mode performance (Docker linux/amd64 under Rosetta, single thread; medians, base = the tree before the v3 flavor): the
  first v3 version cost +9.7 % best-model forward (42.44 vs 38.69 ms/line) and +4.8–5.1 % on 120 in-process pages,
  because `act::fused` became a run-time call (`x86_level` was not inlined) inside per-element loops. After
  hoisting the decision out of the loops (LSTM cell update, scalar activations, DotProductAVX tail, JPEG 2000 ICT)
  and inlining the level check: best forward 38.76 ms/line, fast 11.08 vs 10.93 (noise: up to 15 % spread
  between rounds, min-to-min within 1.5 %), batched 60 lines 1777 vs 1784 ms (best) and 586 vs 583 ms (fast),
  pages 2180 vs 2194 ms (PSM 3) and 2070 vs 2055 ms (PSM 6). Timings with one process per page are dominated
  by Rosetta's per-process translation and are not used.
- CI now pins the images (`ubuntu-24.04` = GCC 13 baseline, `ubuntu-26.04` = GCC 15 x86-64-v3), uploads
  `env.txt`, `forward_matrix.tsv` and page diffs, and drops `macos-14` (no longer offered).
- First run on the pinned images (2026-11-11): all four reference jobs green. Both x86-64 jobs
  identical on every check (forward fast + best bit-exact, beam, end to end, 480 pages × txt/tsv/hocr/box,
  corpus 60/60 + 60/60, crop boxes 120/120 + 66/66, CLI 14/14, reference tests): `linux-x86_64-gcc13` on an
  Intel Xeon 6975P-C (AVX-512 VNNI: Tesseract's DotProductAVX512F against tesseroxide's AVX-512 f32 and VNNI
  int8 kernels) and `linux-x86_64-gcc15` on an AMD EPYC 7763 (AVX2 + FMA; compiler default
  `-march=x86-64-v3`, v3 flavor selected by `ref_suite.sh`). Not covered: a v3 build on AVX-512 hardware.

**Partial:**
- 2.6 DPI handling (recorded as partial; not revisited).
- 1.2 / x86: an x86-64-v3 Tesseract has not been compared on AVX-512 hardware (the 2026-11-11 CI run put the
  GCC 15 v3 reference on an AVX2-only EPYC; `env.txt` records the runner CPU of every run).
- 4.5 Release: metadata, packaging and checklist ready (`docs/release.md`); nothing published.
- 6.1 Real data: line-level FUNSD numbers only; no page-level real-data benchmark.

**Open:**
- Windows: which Tesseract build is the reference (MinGW or MSVC); the MSVC `std::sort` imitation is ported
  from source but not verified against real MSVC output.
- Open decision: default GCC dot-product tail shape (gcc-o3 vs distro gcc-o2), and whether x86-64-v3 should
  become the default x86 flavor once v3 compilers are common (Ubuntu's amd64v3 variant; RHEL 10 builds for v3); the default is
  the baseline ISA every x86-64 distribution's default compiler targets, v3 is opt-in.
- Windows MinGW reference job: the Tesseract build now passes (the WIN32 library is `libtesseract55.a`, in
  5.5.3 too) and so does `harness/gen_tests.py`; the 2026-12-12 run then stopped compiling `harness/dump2.cpp`
  (`allheaders.h` not found). The reference suite itself has never run on Windows. The job therefore runs only when
  it is started by name (`-f platforms=windows-mingw`), not on every push.
- 5.5 wasm32 simd128 path: not started.
- 6.2 / 6.3 side-by-side comparison tool and migration guide: not started.
- C ABI gaps: layout-only `AnalyseLayout`, functions returning Leptonica `Boxa`/`Pixa`/`Pix`, UNLV output,
  monitor cancel/deadline (see `capi/README.md`).
- 16 bpp images: thresholded from the high byte only, where Tesseract uses two 8-bit channels (ordinary 16-bit
  scans identical 8/8; a file whose high bytes are all zero differs — the 2 remaining cases of the 155-job PDF
  set and 1 of the 120 PSM 2 cases).
- 178 parameters that Tesseract uses outside the legacy engine, mostly in the page layout, are accepted without effect
  (`tessedit_write_images`, `textord_tabfind_find_tables`, `paragraph_text_based`, ...); for a few applied ones some
  values give a different result ([docs/parameters.md](docs/parameters.md), measured 2026-12-12).
- C ABI `AnalyseLayout` returns NULL.
- Resolved after the 5.5.4 move: `--psm 2` (119/120 identical incl. stdout/stderr/exit code, 88/88 with zone
  files), `--psm 9` circle removal (40/40 and 58/58), searchable PDF on 1 bpp pages (76/76), the corrupt
  unicharset case (160/160 mutations), in-memory model-load messages (187/187).
- Known, accepted differences: best models PSM 7 on `chi_sim_vert`/`chi_tra_vert` (one line each);
  empty/partial PDF on the error path; UZN zones past the right/top image edge
  are an error where Tesseract aborts, zone pixels outside the image buffer read as white; QLSQ `long double`
  computed as `double` (no observed difference). (The 10 PAGE XML cases where 5.5.3 read freed memory in RTL
  line polygons are no longer a difference: 5.5.4 fixed the bug, and RTL PAGE XML is identical to 5.5.4 in the
  page matrix above.)

**Out of scope:** the legacy OCR engine (OEM 0/2 fall back to LSTM; only the classifier subset
used by OSD is ported) and the training tools.
