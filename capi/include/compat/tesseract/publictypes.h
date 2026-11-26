/* SPDX-License-Identifier: Apache-2.0
 *
 * tesseroxide compat header: the C++ enums and constants of Tesseract 5.5 `tesseract/publictypes.h`
 * (namespace `tesseract`), with Tesseract's names and values. Bindings that generate their types from
 * this header next to `capi.h` (e.g. the Rust `tesseract-sys` crate on Linux) build against tesseroxide's
 * compat layout with it (`scripts/install_capi.sh --compat`, docs/bindings.md). The values are the ones
 * the C API uses (`TessPageSegMode`, `TessOcrEngineMode`, ... in capi.h). Not part of the C API.
 */
#ifndef TESSERACT_CCSTRUCT_PUBLICTYPES_H_
#define TESSERACT_CCSTRUCT_PUBLICTYPES_H_

#ifndef __cplusplus
#error "tesseract/publictypes.h is a C++ header; C programs use tesseract/capi.h"
#endif

namespace tesseract {

constexpr int kPointsPerInch = 72;
constexpr int kMinCredibleResolution = 70;
constexpr int kMaxCredibleResolution = 2400;
constexpr int kResolutionEstimationFactor = 10;

enum PolyBlockType {
  PT_UNKNOWN,
  PT_FLOWING_TEXT,
  PT_HEADING_TEXT,
  PT_PULLOUT_TEXT,
  PT_EQUATION,
  PT_INLINE_EQUATION,
  PT_TABLE,
  PT_VERTICAL_TEXT,
  PT_CAPTION_TEXT,
  PT_FLOWING_IMAGE,
  PT_HEADING_IMAGE,
  PT_PULLOUT_IMAGE,
  PT_HORZ_LINE,
  PT_VERT_LINE,
  PT_NOISE,
  PT_COUNT
};

inline bool PTIsLineType(PolyBlockType type) {
  return type == PT_HORZ_LINE || type == PT_VERT_LINE;
}
inline bool PTIsImageType(PolyBlockType type) {
  return type == PT_FLOWING_IMAGE || type == PT_HEADING_IMAGE || type == PT_PULLOUT_IMAGE;
}
inline bool PTIsTextType(PolyBlockType type) {
  return type == PT_FLOWING_TEXT || type == PT_HEADING_TEXT || type == PT_PULLOUT_TEXT ||
         type == PT_TABLE || type == PT_VERTICAL_TEXT || type == PT_CAPTION_TEXT ||
         type == PT_INLINE_EQUATION;
}
inline bool PTIsPulloutType(PolyBlockType type) {
  return type == PT_PULLOUT_IMAGE || type == PT_PULLOUT_TEXT;
}

enum Orientation {
  ORIENTATION_PAGE_UP = 0,
  ORIENTATION_PAGE_RIGHT = 1,
  ORIENTATION_PAGE_DOWN = 2,
  ORIENTATION_PAGE_LEFT = 3,
};

enum WritingDirection {
  WRITING_DIRECTION_LEFT_TO_RIGHT = 0,
  WRITING_DIRECTION_RIGHT_TO_LEFT = 1,
  WRITING_DIRECTION_TOP_TO_BOTTOM = 2,
};

enum TextlineOrder {
  TEXTLINE_ORDER_LEFT_TO_RIGHT = 0,
  TEXTLINE_ORDER_RIGHT_TO_LEFT = 1,
  TEXTLINE_ORDER_TOP_TO_BOTTOM = 2,
};

enum PageSegMode {
  PSM_OSD_ONLY = 0,
  PSM_AUTO_OSD = 1,
  PSM_AUTO_ONLY = 2,
  PSM_AUTO = 3,
  PSM_SINGLE_COLUMN = 4,
  PSM_SINGLE_BLOCK_VERT_TEXT = 5,
  PSM_SINGLE_BLOCK = 6,
  PSM_SINGLE_LINE = 7,
  PSM_SINGLE_WORD = 8,
  PSM_CIRCLE_WORD = 9,
  PSM_SINGLE_CHAR = 10,
  PSM_SPARSE_TEXT = 11,
  PSM_SPARSE_TEXT_OSD = 12,
  PSM_RAW_LINE = 13,
  PSM_COUNT
};

inline bool PSM_OSD_ENABLED(int m) { return m <= PSM_AUTO_OSD || m == PSM_SPARSE_TEXT_OSD; }
inline bool PSM_ORIENTATION_ENABLED(int m) { return m <= PSM_AUTO || m == PSM_SPARSE_TEXT_OSD; }
inline bool PSM_COL_FIND_ENABLED(int m) { return m >= PSM_AUTO_OSD && m <= PSM_AUTO; }
inline bool PSM_SPARSE(int m) { return m == PSM_SPARSE_TEXT || m == PSM_SPARSE_TEXT_OSD; }
inline bool PSM_BLOCK_FIND_ENABLED(int m) { return m >= PSM_AUTO_OSD && m <= PSM_SINGLE_COLUMN; }
inline bool PSM_LINE_FIND_ENABLED(int m) { return m >= PSM_AUTO_OSD && m <= PSM_SINGLE_BLOCK; }
inline bool PSM_WORD_FIND_ENABLED(int m) {
  return (m >= PSM_AUTO_OSD && m <= PSM_SINGLE_LINE) || m == PSM_SPARSE_TEXT ||
         m == PSM_SPARSE_TEXT_OSD;
}

enum PageIteratorLevel { RIL_BLOCK, RIL_PARA, RIL_TEXTLINE, RIL_WORD, RIL_SYMBOL };

enum ParagraphJustification {
  JUSTIFICATION_UNKNOWN,
  JUSTIFICATION_LEFT,
  JUSTIFICATION_CENTER,
  JUSTIFICATION_RIGHT,
};

enum OcrEngineMode {
  OEM_TESSERACT_ONLY,
  OEM_LSTM_ONLY,
  OEM_TESSERACT_LSTM_COMBINED,
  OEM_DEFAULT,
  OEM_COUNT
};

} // namespace tesseract

#endif // TESSERACT_CCSTRUCT_PUBLICTYPES_H_
