#!/usr/bin/env bash
# Training data for the PGO build (scripts/pgo.sh): models + page images in every decoded format.
#   scripts/pgo_data.sh <dir>
# -> <dir>/tessdata/{fast,best}/{eng,tur}.traineddata, <dir>/tessdata/fast/osd.traineddata
#    <dir>/pages/: phototest/eurotext (Tesseract's test images, pinned commit) as PNG (1 bpp, gray),
#    JPEG (gray, color), TIFF (G4 + LZW, one multi-page TIFF), JPEG 2000, a 2x upscaled 300 dpi gray scan,
#    a 90-degree rotated page (OSD); lines/: the committed line fixtures (tests/data/*.png).
# Needs curl and python3 (or $PYTHON) with Pillow (JPEG 2000 via Pillow's bundled OpenJPEG). Idempotent.
set -euo pipefail
HERE=$(cd "$(dirname "$0")/.." && pwd)
DIR=${1:?usage: pgo_data.sh <dir>}
mkdir -p "$DIR/pages" "$DIR/lines"
DIR=$(cd "$DIR" && pwd)

bash "$HERE/scripts/fetch_models.sh" "$DIR/tessdata" > /dev/null
[ -s "$DIR/tessdata/fast/osd.traineddata" ] || curl -fsSL --retry 3 -o "$DIR/tessdata/fast/osd.traineddata" \
  https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/main/osd.traineddata

# tesseract-ocr/test (Apache-2.0), pinned so that the training workload does not change under us
TEST_SHA=232ff181c66516116ec0e84c4963f70de15050fd
for f in phototest eurotext; do
  [ -s "$DIR/pages/$f.tif" ] || curl -fsSL --retry 3 -o "$DIR/pages/$f.tif" \
    "https://raw.githubusercontent.com/tesseract-ocr/test/$TEST_SHA/testing/$f.tif"
done

cp "$HERE"/tests/data/{eng,tur,hard,sc}*.png "$DIR/lines/"

# (multi.tif is written last: if it exists, the conversions are complete and Pillow is not needed)
[ -s "$DIR/pages/multi.tif" ] || "${PYTHON:-python3}" - "$DIR/pages" <<'PY'
import sys, os
from PIL import Image, ImageFilter, ImageOps
d = sys.argv[1]
def save(img, name, **kw):
    p = os.path.join(d, name)
    if not os.path.exists(p):
        img.save(p, **kw)
for base in ("phototest", "eurotext"):
    src = Image.open(os.path.join(d, base + ".tif")).convert("L")
    save(src.convert("1"), base + ".png")                       # 1 bpp PNG
    gray = src.filter(ImageFilter.GaussianBlur(0.7))
    save(gray, base + "_gray.png")                              # 8 bpp PNG
    save(gray, base + ".jpg", quality=85)                       # gray JPEG
    color = ImageOps.colorize(gray, black=(20, 20, 70), white=(250, 245, 230))
    save(color, base + "_color.jpg", quality=90, subsampling=2) # 4:2:0 color JPEG
    save(color, base + "_color.png")                            # RGB PNG
    save(gray, base + "_lzw.tif", compression="tiff_lzw")       # gray LZW TIFF
    save(gray, base + ".jp2", irreversible=True, quality_mode="rates", quality_layers=[20])  # JPEG 2000 (9/7)
    big = gray.resize((gray.width * 2, gray.height * 2), Image.BICUBIC)
    save(big, base + "_300dpi.png", dpi=(300, 300))             # larger page (layout analysis dominates)
    save(gray.rotate(90, expand=True, fillcolor=255), base + "_rot90.png")  # OSD
a = Image.open(os.path.join(d, "phototest.tif")).convert("1")
c = Image.open(os.path.join(d, "eurotext.tif")).convert("1")
save(a, "phototest_g4.tif", compression="group4")
# multi-page LZW TIFF (exercises the page-parallel batch path too)
save(a, "multi.tif", compression="tiff_lzw", save_all=True, append_images=[c, a, c])
PY
ls "$DIR/pages" | tr '\n' ' '; echo
