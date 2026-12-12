# libtesseroxide_c — C ABI compatible with Tesseract `capi.h`

Programs using the Tesseract 5.5 C API (`#include <tesseract/capi.h>`) compile and link **without source
changes** against `-ltesseroxide_c` instead of `-ltesseract`. From the repository root:

```sh
cargo build --release -p tesseroxide-capi          # target/release/libtesseroxide_c.{dylib,so,a}
cc prog.c -Icapi/include -Ltarget/release -ltesseroxide_c -Wl,-rpath,"$PWD/target/release" -o prog
```

`-Wl,-rpath` stores the directory of the shared library in the program, so that it is found when the program
starts (on Linux it is not searched for in `target/release` otherwise). The header
`include/tesseract/capi.h` is generated from `src/lib.rs` with cbindgen; after a change there:

```sh
(cd capi && cbindgen --config cbindgen.toml --crate tesseroxide-capi --output include/tesseract/capi.h)
```

A program compiled against Tesseract's own `capi.h` can also link against libtesseroxide_c (identical ABI:
enums are `int`-sized C enums with Tesseract's names and values, `BOOL` = `int`), or run with it in place of
`libtesseract` (`LD_LIBRARY_PATH` / `DYLD_LIBRARY_PATH`). `scripts/install_capi.sh --prefix DIR [--compat]`
installs the library, the header (`include/tesseroxide/tesseract/capi.h`) and `tesseroxide.pc`; `--compat` adds
the `libtesseract` names, a `tesseract.pc` and a C++ `tesseract/publictypes.h` for bindings that look for
Tesseract by name. How each Tesseract binding loads it, with test results: [docs/bindings.md](../docs/bindings.md).

tesseroxide is an independent project. It is not affiliated with, endorsed by or sponsored by the Tesseract
OCR project or its contributors; the name "Tesseract" (including the `libtesseract` compat names) is used only
to describe compatibility.

## Example and verification

`examples/capi_ocr.c` uses the Tesseract C API as is (Init3, SetPageSegMode, SetImage2/SetImage,
Recognize, GetUTF8Text, AllWordConfidences, MeanTextConf, ResultIterator). `examples/build.sh` compiles the
same source against libtesseract and libtesseroxide_c, `examples/compare.sh` compares the outputs.

macOS arm64, Tesseract 5.5.3 (Homebrew), fast models, `ref/corpus`:

| mode | eng PSM 7 | tur PSM 7 | eng PSM 13 | tur PSM 13 |
|---|---|---|---|---|
| `TessBaseAPISetImage2(Pix*)` | 60/60 | 60/60 | 60/60 | 60/60 |
| `TessBaseAPISetImage` (raw buffer) | 60/60 | 60/60 | 60/60 | 60/60 |

PSM 6 (page images: JPEG, PNG, TIFF, PGM, PPM, GIF, WebP, BMP + corpus): 68/68 in both modes.
Word boxes identical to Tesseract. Iterators `tesseroxide::result::iter::ResultIter` (port of Tesseract
Page/LTR/ResultIterator); outputs (`GetTsvText`, `GetHOCRText`, `GetAltoText`, `GetPAGEText`, box
types, PDF renderer) `tesseroxide::render`. Word confidences are Tesseract's (e.g. `capi_ocr --words` prints the same
`conf` values with both libraries).

## Supported functions (125 / 140, all 140 exported)

**General:** TessVersion, TessDeleteText, TessDeleteTextArray, TessDeleteIntArray.

**TessBaseAPI:** Create, Delete, Init1, Init2, Init3, Init4, Init5 (model from memory), InitForAnalysePage (no-op),
SetInputName, GetInputName, SetOutputName, GetDatapath, GetSourceYResolution, SetVariable, SetDebugVariable,
GetIntVariable, GetBoolVariable, GetDoubleVariable, GetStringVariable, PrintVariables, PrintVariablesToFile,
ReadConfigFile, ReadDebugConfigFile, GetInitLanguagesAsString, GetLoadedLanguagesAsVector,
GetAvailableLanguagesAsVector, SetPageSegMode, GetPageSegMode, Rect, SetImage, SetImage2, SetSourceResolution,
SetRectangle, Recognize, ProcessPages, ProcessPage, GetIterator, GetMutableIterator (NULL), GetUTF8Text,
GetHOCRText, GetTsvText, GetBoxText, GetAltoText, GetPAGEText, GetLSTMBoxText, GetWordStrBoxText,
GetUNLVText, MeanTextConf, AllWordConfidences, Clear, End, Oem, GetUnichar, NumDawgs, IsValidWord,
ClearAdaptiveClassifier / ClearPersistentCache / SetMinOrientationMargin (no-op), GetTextDirection (FALSE),
GetGradient (0), GetThresholdedImageScaleFactor (1), AnalyseLayout¹ (NULL).

`SetVariable` and `ReadConfigFile` accept every parameter of Tesseract 5.5.4; 77 of the 633 are applied, see
[docs/parameters.md](../docs/parameters.md).

**Renderer:** TessTextRendererCreate, TessHOcrRendererCreate, TessHOcrRendererCreate2, TessTsvRendererCreate,
TessBoxTextRendererCreate, TessAltoRendererCreate, TessPAGERendererCreate, TessPDFRendererCreate,
TessUnlvRendererCreate, TessLSTMBoxRendererCreate, TessWordStrBoxRendererCreate, TessDeleteResultRenderer,
TessResultRendererInsert, TessResultRendererNext, TessResultRendererBeginDocument, TessResultRendererAddImage,
TessResultRendererEndDocument, TessResultRendererExtention, TessResultRendererTitle, TessResultRendererImageNum.

**PageIterator:** Delete, Copy, Begin, Next, IsAtBeginningOf, IsAtFinalElement, BoundingBox, BlockType, Baseline,
Orientation, ParagraphInfo.

**ResultIterator:** Delete, Copy, GetPageIterator, GetPageIteratorConst, GetChoiceIterator, Next, GetUTF8Text,
Confidence, WordRecognitionLanguage, WordFontAttributes (NULL; LSTM produces no font attributes), WordIsFromDictionary,
WordIsNumeric, SymbolIsSuperscript / SymbolIsSubscript / SymbolIsDropcap (FALSE).

**ChoiceIterator:** Delete, Next, GetUTF8Text, Confidence (`lstm_choice_mode` choices; otherwise the symbol itself).

**Monitor (ETEXT_DESC):** TessMonitorCreate, Delete, SetCancelFunc, SetCancelThis, GetCancelThis,
SetProgressFunc, GetProgress, SetDeadlineMSecs (accepted; progress jumps to 100 when recognition ends; cancel/timeout
are not implemented).

¹ Layout analysis without recognition is not available (returns NULL with an error message). UNLV output
(GetUNLVText, TessUnlvRendererCreate) is not produced.

tesseroxide extensions (not in Tesseract's header): `TessBaseAPIGetOsdText`, `TesseroxideBaseAPISetJobs`,
`TesseroxideBaseAPIGetJobs`.

`IsValidWord` returns the same values as Tesseract 5.5.4 (180/180: 45 words × eng, deu, fra, eng+deu).

`const char*` results belong to the library, as in Tesseract. They stay valid until `TessBaseAPIDelete`, also after the
iterator they came from is deleted; the input name and the title of a renderer only until they change. `char*`
results and arrays are freed with `TessDeleteText`, `TessDeleteTextArray` and `TessDeleteIntArray`.

**Not implemented (15, exported as stubs):** functions that return or take Leptonica `Boxa`/`Pixa`/`Pix` results
(GetRegions, GetTextlines, GetTextlines1, GetStrips, GetWords, GetConnectedComponents, GetComponentImages,
GetComponentImages1, GetThresholdedImage, GetInputImage, SetInputImage, TessPageIteratorGetBinaryImage,
TessPageIteratorGetImage) and the legacy engine (AdaptToWordStr, TessBaseGetBlockTextOrientations). They exist
because bindings that resolve every symbol when they load the library (.NET `Tesseract`, Tess4J's `TessAPI1`)
would otherwise not load it; each call writes `Error: tesseroxide does not implement ...` and returns NULL /
FALSE with NULL out-parameters (`SetInputImage` is ignored).

## Leptonica `Pix*`

libtesseroxide_c does not link against Leptonica. When `TessBaseAPISetImage2` / `ProcessPage` receives a `Pix*`,
Leptonica's accessor functions (`pixGetWidth`, `pixGetData`, ...) are resolved from the process at runtime with `dlsym`
(a program using Pix already links against Leptonica). If Leptonica was loaded with `RTLD_LOCAL` (.NET, Python
`ctypes` on Linux) it is found among the loaded objects instead. Tesseract's `SetImage(Pix*)` conversions are applied:
the color palette is removed, 2/4/16 bpp is converted to 8 bpp, alpha in PNG-sourced RGBA is blended onto white.
There is no `Pix*` path on Windows; use the raw `TessBaseAPISetImage`.

## Differences

- Error/warning messages are written to the C library's `stderr` stream as in Tesseract (`fprintf(stderr)`), so a
  caller that redirects or buffers that stream (gosseract collects the `Init` errors this way) sees them; silent
  when the `debug_file` parameter is `/dev/null`.
- `SetRectangle` on a colour image: Tesseract recognizes the rectangle from the thresholder's grey image
  (`Tesseract::BestPix` falls back to it because the original image is wider than the rectangle), tesseroxide
  from the colour crop. Observed on 2 of 18 rectangle cases (the RGBA `hebrew.png`; grey images identical).
- For OEM 0/2 `Init*` emits a warning and uses LSTM (no legacy engine).
- OSD: `TessBaseAPIInit3(api, path, "osd")` + `TessBaseAPIDetectOrientationScript` (same result as Tesseract;
  `examples/capi_osd.c`); additionally `TessBaseAPIGetOsdText(api, page)` (PSM 0 text, freed with `TessDeleteText`).
  In PSM 1/12 `Recognize` corrects the orientation with `osd.traineddata` from tessdata. There is no recognition (legacy) with `-l osd`.
- `TessBaseAPIGetIterator` returns NULL before recognition (as in Tesseract; `TessBaseAPIRecognize` first).
- With `lstm_choice_mode` 1 or 2 the choice iterator also returns the spaces among the choices of a symbol.
- Return values that differ in corner cases (compared with Tesseract 5.5.4):

  | call | tesseroxide | Tesseract |
  |---|---|---|
  | `GetInputName` before an input name is set | `""` | NULL |
  | `GetStringVariable` for an int or bool parameter | its value | NULL |
  | `GetUnichar(-1)` | NULL | `__INVALID_UNICHAR__` |
  | `SetVariable` for a parameter that only `Init*` may set, `SetDebugVariable` for one that is not a debug parameter | sets it, returns TRUE | ignores it, returns TRUE |
  | `Init*` again with the same data path, languages and engine mode | parameters back to their defaults | parameters kept |
  | `GetInputName`, `GetInitLanguagesAsString` after `End` | unchanged | cleared |
  | `TessResultRendererInsert` | appends to the end of the chain | inserts directly after the given renderer |
  | `TessResultRendererImageNum` before the first page | 0 | -1 |
