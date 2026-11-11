# libtesseroxide_c — C ABI compatible with Tesseract `capi.h`

Programs using the Tesseract 5.5 C API (`#include <tesseract/capi.h>`) compile and link **without source
changes** against `-ltesseroxide_c` instead of `-ltesseract`. The header `include/tesseract/capi.h` is
generated from `src/lib.rs` with cbindgen:

```sh
cargo build --release -p tesseroxide-capi          # target/release/libtesseroxide_c.{dylib,so,a}
cd capi && cbindgen --config cbindgen.toml --crate tesseroxide-capi --output include/tesseract/capi.h
cc prog.c -Icapi/include -Ltarget/release -ltesseroxide_c
```

A program compiled against Tesseract's own `capi.h` can also link against libtesseroxide_c (identical ABI:
enums are `int`, `BOOL` = `int`).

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

## Supported functions (124 / 140)

**General:** TessVersion, TessDeleteText, TessDeleteTextArray, TessDeleteIntArray.

**TessBaseAPI:** Create, Delete, Init1, Init2, Init3, Init4, Init5 (model from memory), InitForAnalysePage (no-op),
SetInputName, GetInputName, SetOutputName, GetDatapath, GetSourceYResolution, SetVariable, SetDebugVariable,
GetIntVariable, GetBoolVariable, GetDoubleVariable, GetStringVariable, PrintVariables, PrintVariablesToFile,
ReadConfigFile, ReadDebugConfigFile, GetInitLanguagesAsString, GetLoadedLanguagesAsVector,
GetAvailableLanguagesAsVector, SetPageSegMode, GetPageSegMode, Rect, SetImage, SetImage2, SetSourceResolution,
SetRectangle, Recognize, ProcessPages, ProcessPage, GetIterator, GetMutableIterator (NULL), GetUTF8Text,
GetHOCRText, GetTsvText, GetBoxText, GetAltoText, GetPAGEText, GetLSTMBoxText, GetWordStrBoxText,
GetUNLVText, MeanTextConf, AllWordConfidences, Clear, End, Oem, GetUnichar, NumDawgs,
ClearAdaptiveClassifier / ClearPersistentCache / SetMinOrientationMargin (no-op), GetTextDirection (FALSE),
GetGradient (0), GetThresholdedImageScaleFactor (1), AnalyseLayout¹ (NULL).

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

**Missing (16):** functions RETURNING Leptonica `Boxa`/`Pixa`/`Pix` (GetRegions, GetTextlines,
GetTextlines1, GetStrips, GetWords, GetConnectedComponents, GetComponentImages, GetComponentImages1,
GetThresholdedImage, GetInputImage, SetInputImage, TessPageIteratorGetBinaryImage, TessPageIteratorGetImage),
legacy engine (AdaptToWordStr, TessBaseGetBlockTextOrientations) and
IsValidWord.

## Leptonica `Pix*`

libtesseroxide_c does not link against Leptonica. When `TessBaseAPISetImage2` / `ProcessPage` receives a `Pix*`,
Leptonica's accessor functions (`pixGetWidth`, `pixGetData`, ...) are resolved from the process at runtime with `dlsym`
(a program using Pix already links against Leptonica). Tesseract's `SetImage(Pix*)` conversions are applied:
the color palette is removed, 2/4/16 bpp is converted to 8 bpp, alpha in PNG-sourced RGBA is blended onto white.
There is no `Pix*` path on Windows; use the raw `TessBaseAPISetImage`.

## Differences

- Error/warning messages are written to stderr as in Tesseract (silent when the `debug_file` parameter is `/dev/null`).
- For OEM 0/2 `Init*` emits a warning and uses LSTM (no legacy engine).
- OSD: `TessBaseAPIInit3(api, path, "osd")` + `TessBaseAPIDetectOrientationScript` (same result as Tesseract;
  `examples/capi_osd.c`); additionally `TessBaseAPIGetOsdText(api, page)` (PSM 0 text, freed with `TessDeleteText`).
  In PSM 1/12 `Recognize` corrects the orientation with `osd.traineddata` from tessdata. There is no recognition (legacy) with `-l osd`.
- `TessBaseAPIGetIterator` returns NULL before recognition (as in Tesseract; `TessBaseAPIRecognize` first).
