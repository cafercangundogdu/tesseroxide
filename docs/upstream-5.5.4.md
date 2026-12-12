# Tesseract 5.5.3 → 5.5.4 audit

tesseroxide's compatibility target is **Tesseract 5.5.4** (released 2026-10-28; Leptonica 1.87.0 is
unchanged). This file goes through every hunk of the upstream `5.5.3...5.5.4` diff under `src/`
(107 commits) and records whether it affects a code path tesseroxide implements. `src/training`,
`src/viewer`, the unit tests and the build files are left out.

Classification:

- **(a)** refactor, leak, UB or memory-safety fix with no output change on valid input
- **(b)** legacy engine only (tesseroxide ports only the OSD subset of the legacy classifier, see `src/osd/`)
- **(c)** behavior change on a path tesseroxide implements: ported and verified

References: "Homebrew 5.5.4" is `/opt/homebrew/bin/tesseract` 5.5.4 (macOS arm64); "the matrix" is
209 CLI jobs over the tesseract-ocr/test images (`txt tsv hocr alto page box lstmbox wordstrbox`,
PSM 0/1/3/4/6/11/12, eng/heb/ara/hin/... and language combinations), comparing
5.5.3 / 5.5.4 / tesseroxide outputs byte by byte.

## Output-visible changes (c)

| upstream | change | tesseroxide | verification |
|---|---|---|---|
| `ccmain/pageiterator.cpp` `BoundingBoxInternal` (#4632) | `RIL_PARA` box = union of the paragraph rows' full boxes; no longer seeded with the current row's restricted box (upper/lower dots excluded) | `src/page/recog.rs` paragraph boxes | matrix: TSV level 3, hOCR `ocr_par`, ALTO `TextBlock` now identical (12 jobs differed before) |
| `api/altorenderer.cpp` (#4616) | word `WC` printed as `std::fixed << setprecision(2) << wc / 100.0f` (was `"0." << wc`: `0.0`, `0.96`, `0.100`) | `src/render/alto.rs` | matrix: ALTO identical in all non-UZN jobs (39 jobs differed before) |
| `api/altorenderer.cpp`, `api/pagerenderer.cpp` (#4652) | input name `HOcrEscape`d in ALTO `<fileName>`, PAGE `imageFilename` and `externalRef`; null-guarded; the PAGE `ro` id is still the hash of the raw name | `src/render/alto.rs`, `src/render/pagexml.rs` | file names with `&`, `<>`, `"`, `'`, `http:` prefix: ALTO/PAGE/hOCR 15/15 identical |
| `api/pagerenderer.cpp` `AppendLinePolygon` (#4647) | RTL line polygons: use-after-free fixed; result is "rtl = word ++ old rtl", flushed at the next LTR word / end of line | already implemented that way (`src/render/pagexml.rs`); module note updated | matrix: Hebrew/Arabic PAGE XML (polygon + `page_xml_level=1`) identical; 5.5.3 crashes on several of them |
| `wordrec/wordrec.cpp` | new parameters `chop_max_seam_evals` (200000), `chop_max_seam_evals_pass` (500000) | `src/params_table.rs` (legacy-only, no effect on LSTM) | `--print-parameters` byte-identical (633 parameters) |
| `api/baseapi.cpp` `FindLines` | OSD Tesseract gets the main language's `min_characters_to_try` | already the case in `src/compat/osd.rs` (`osd_params()` reads the main parameters; `min_orientation_margin` stays the main language's, as in `pagesegmain.cpp`) | 5 images × PSM 0/1 × N ∈ {1,5,20,50,120,400,5000}: stdout+stderr+exit+TSV 70/70 (5.5.3 differed from 5.5.4 in 23 of them) |
| `ccmain/tessedit.cpp`, `lstm/lstmrecognizer.cpp`, `lstm/lstm.cpp`, `lstm/fullyconnected.cpp`, `lstm/plumbing.cpp`, `lstm/weightmatrix.cpp`, `ccutil/unicharcompress.h`, `ccutil/unicharset.cpp`, `ccstruct/matrix.h`, `ccutil/genericvector.h` | malformed models are rejected instead of aborting: `Error: Failed to load the LSTM model from <path>` + `Failed loading language`, preceded by `Error: null_char %d out of range ...`, `Error: recoder code range %d exceeds ...`, `Error: unicharset has %d characters, more than MAX_NUM_CLASSES 32767`, `<file>:<line> unichar %d has a duplicate or empty representation`, `Error: old format weight matrix not supported, cannot load model`; silent rejections: empty Plumbing / one-network Series, recoder codes outside [0, 65535), unicharset size ≤ 0, LSTM/FC/weight dimension checks | `src/model.rs` (`tesseract_load_message`), `src/unichar.rs`, `src/multilang.rs` (`load_failure_messages`), `src/compat/adapter.rs` | crafted eng models: 21/21 (stdout, stderr, exit code); multi-language combinations with good/bad/missing models: 9/9; 160 random byte mutations of the lstm/unicharset/recoder components: 160/160; the same 181 models loaded from memory (`TessBaseAPIInit5`, Homebrew libtesseract 5.5.4 vs libtesseroxide_c): 181/181 |
| `classify/intproto.cpp` `ReadIntTemplates`, `classify/adaptmatch.cpp` `InitAdaptiveClassifier` | invalid inttemp counts rejected: `Error: invalid counts in inttemp: ...` / `Error: invalid counts for class %u in inttemp: ...` + `Error: invalid inttemp component in traineddata, cannot initialize the legacy engine.` | `src/osd/model.rs`, `src/compat/osd.rs` (OSD model loading) | crafted `osd.traineddata` (header counts, per-class counts, unicharset duplicate / size 0) × (`--psm 0`, `--psm 1`, `-l osd --psm 0`): 21/21 |
| `textord/tospace.cpp` `make_prop_words` | `space_size == 0` guard: repeated-char words in a degenerate row get 1 blank (was `inf` → `uint8_t`, 255 on arm64) | `src/page/tospace.rs` | code review against the diff (no test input reaches it) |
| `textord/cjkpitch.cpp` `FPRow::Pass2Analyze` | `ibody` x clamped to the int16 range before conversion | `src/page/cjkpitch.rs` (`tbox_f_clamped`) | code review; identical for in-range values (matrix unchanged) |
| `ccmain/pageiterator.cpp` `RestartParagraph` (#4599), `ccmain/resultiterator.cpp` (#4601) | `RestartParagraph`: linear scan to the first position of the current paragraph (was: last paragraph start before the position via `cmp()`); `Next()` recomputes the paragraph direction at the paragraph start (was: anywhere in its first line); `RestartRow`/`RestartParagraph` skipped when already at the start | `src/result/iter.rs` | same result on well-formed pages (contiguous paragraphs); matrix identical incl. RTL/mixed Hebrew/Arabic pages |

## No output change (a)

| upstream | change |
|---|---|
| `api/baseapi.cpp` | `AnalyseLayout` deletes the previous `PAGE_RES` (leak); `ProcessPagesFileList` `std::move` |
| `api/pagerenderer.cpp` `RecalcPolygonline` | `numaDestroy` (leak) |
| `arch/simddetect.{cpp,h}` | detector as a function-local static (static init order); `DOTPRODUCT` env override applied after construction. tesseroxide has its own `TESSEROXIDE_DOTPRODUCT` |
| `ccmain/applybox.cpp`, `ccmain/control.cpp`, `wordrec/{chopper,findseam,wordrec}.cpp`, `wordrec/wordrec.h` | seam-evaluation budgets (OSS-Fuzz timeouts) in the legacy chopper — (b): not on the LSTM path; only the two parameters are visible (see above) |
| `ccmain/paragraphs.cpp` | `PARA` ownership via `unique_ptr`, typo in a debug message, `int64_t` in debug output |
| `ccmain/recogtraining.cpp` | iterator construction (training path) |
| `ccmain/reject.cpp` `one_ell_conflict` | copies of temporary strings (use-after-free); same values |
| `ccstruct/blamer.{cpp,h}`, `ccstruct/boxread.cpp`, `ccutil/helpers.h`, `dict/trie.cpp`, `classify/shapetable.cpp`, `lstm/plumbing.cpp` (EnumerateLayers), `lstm/recodebeam.cpp` (choice/timestep vectors) | `std::move`, initialization |
| `ccstruct/blobs.{cpp,h}` `EliminateDuplicateOutlines` | only outlines of the same edge cycle are merged (use-after-free with split thin outlines); TBLOB path of the legacy classifier — (b) |
| `ccstruct/image.h`, `ccstruct/points.h`, `ccstruct/quspline.{cpp,h}`, `ccstruct/ratngs.h` (move ctors), `ccstruct/matrix.h` (move ctor), `ccutil/clst.h`, `ccutil/elst.h`, `ccutil/kdpair.h`, `ccstruct/pageres.h`, `classify/{cluster,featdefs,ocrfeatures}.h` | constexpr / initialization / pragmas |
| `ccstruct/matrix.h` `ResizeNoInit` / `DeSerializeSize`, `ccutil/genericvector.h` `read` | 64-bit size arithmetic, size and remaining-bytes checks (corrupt models; covered by the model-load row above) |
| `ccstruct/pageres.cpp` `internal_forward` | dropped a dead `new_block = false` assignment |
| `ccstruct/pageres.cpp` `ReplaceCurrentWord` | multi-language: a language that returns no words passes back its retry copy, which shared the input `WERD` (deleted → use-after-free); now it gets its own `WERD` with a fake blob per input blob. tesseroxide models that word as a fake word with the input word's box (`src/multilang.rs` `fake_word`) and has no shared ownership. Compared on 2026-12-12: such a word is the result in 462 of 8,528 runs with two languages, with text and TSV as in 5.5.4 |
| `ccstruct/ratngs.{cpp,h}`, `ccstruct/pageres.cpp` `FakeWordFromRatings` | worst certainty `-FLT_MAX` → `kBadCertainty` (-100000): `make_bad()` (zero-blob `SetupFake`, dictionary/legacy paths) and blobs without choices; LSTM words always carry a choice per blob. Word confidences are clipped to 0 either way |
| `ccutil/indexmapbidi.{cpp,h}` | bounds checks and validation of `IndexMapBiDi` files — shape-table / training only, not used by tesseroxide (OSD models without a shape table) |
| `ccutil/unichar.cpp` `UTF8ToUTF32` | truncated trailing sequence rejected instead of reading past the end (#4495); identical for valid UTF-8 |
| `ccutil/unicharcompress.{cpp,h}` | `ASSERT_HOST`s on code ranges after the new load checks (cannot fire on a model that loaded) |
| `ccutil/unicharset.{cpp,h}` | `add_script` table zero-initialized; `has_special_codes` bounds check |
| `lstm/networkio.cpp` | `ASSERT_HOST` on part offsets (cannot fire on a model that loaded) |
| `lstm/recodebeam.cpp` `ContinueContext` | stop when a beam entry has fewer than `length` codes in its history (uninitialized prefix entries; only with corrupt recoders); `ContinueDawg` leak |
| `textord/colpartitiongrid.cpp` `ReTypeBlobs` | zero-area fake image blobs removed from the dead partition's list before deletion (double delete); the partition is discarded anyway. tesseroxide uses arenas |
| `textord/fpchop.cpp` | explicit `int16_t` cast |
| `wordrec/tface.cpp`, `wordrec/wordrec.h` | `program_editup` returns the `InitAdaptiveClassifier` result (load-failure plumbing for the inttemp row above) |

## Legacy engine only (b)

| upstream | change | OSD subset? |
|---|---|---|
| `classify/adaptive.{cpp,h}` | `AddAdaptedClass` / `ReadAdaptedClass` / `ReadAdaptedTemplates` validation | no: adapted templates are not used by OSD (no learning in OSD; tesseroxide does not read `.a` pre-adapted templates) |
| `classify/adaptmatch.cpp` | `NewAdaptedTemplates`, `MakeNewTempProtos` angle (circular midpoint), `InitAdaptedClass` | no: adaptation only. The `InitAdaptiveClassifier` messages are ported (inttemp row) |
| `classify/intproto.{cpp,h}` | `AddIntClass` returns false instead of `exit(1)`, `CreateIntTemplates` size check, `CPrunerMaskFor` clamp (pruner creation), `std::array` members | `ReadIntTemplates` checks: yes (ported). The rest builds templates (training/adaptation): no |
| `classify/normmatch.cpp` `ReadNormProtos` | `setw` on the unichar field (overlong lines) | OSD reads normproto (`src/osd/model.rs` `read_norm_protos`); overlong unichar tokens only occur in corrupt files — not ported (see "Not verified") |
| `classify/classify.h` | declarations | — |

## Known differences / not verified

- The duplicate-unichar message contains the build's `__FILE__:__LINE__`; tesseroxide prints
  `src/ccutil/unicharset.cpp:909` as the Homebrew (autotools) build of 5.5.4 does. A cmake build prints
  an absolute path.
- A traineddata without an LSTM component but with a loadable legacy unicharset: Tesseract loads the
  legacy engine, which tesseroxide does not have (it reports `Failed loading language '<lang>' (<reason>)`).
  Without a legacy unicharset the 5.5.4 lines are reproduced. OEM 0/2 on an LSTM-only model: 5.5.4
  fails (legacy components missing), tesseroxide uses LSTM (with a warning on the file-based path).
- `normmatch.cpp` overlong lines, `tospace.cpp` `space_size == 0` and `cjkpitch.cpp` out-of-range values: ported
  or analysed from the code, no test input reaches them.
- `-c tessedit_pageseg_mode=2` (PSM 2 from a variable, not `--psm 2`) with the tsv, hOCR or PDF renderer:
  5.5.4 segfaults after the document header (the renderer reads a page that `AnalyseLayout` left
  unrecognized); tesseroxide recognizes the page as `Recognize` does for txt and writes the full output.
- A 16 bpp image whose high bytes carry no contrast (e.g. 16-bit samples holding only 0..255): Tesseract's
  Otsu `ThresholdToPix` thresholds the 16 bpp pix as two 8-bit channels (`pix_channels_ = 2`), tesseroxide
  reduces 16 bpp to the high byte first. Real 16-bit images (scaled, noisy low byte) give identical results.
