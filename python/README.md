# tesseroxide (Python)

Python binding of [tesseroxide](https://github.com/cafercangundogdu/tesseroxide), a pure-Rust port of the
Tesseract 5 OCR engine (LSTM). The API mirrors [pytesseract](https://github.com/madmaze/pytesseract), but the
engine runs in-process: no `tesseract` executable is spawned, models are cached in the process and the GIL is
released while an image is recognized.

```python
import tesseroxide

print(tesseroxide.image_to_string("page.png", lang="eng"))            # Tesseract `txt`
data = tesseroxide.image_to_data("page.png", output_type=tesseroxide.Output.DICT)
print(data["text"][:5], data["conf"][:5])                              # TSV as a dict
line = tesseroxide.image_to_string("line.png", config="--psm 7")
hocr = tesseroxide.image_to_pdf_or_hocr("page.png", extension="hocr")  # bytes
pdfs = tesseroxide.images_to_outputs(["a.png", "b.tiff"], kind="pdf", jobs=0)  # batch, shared model
```

Functions: `image_to_string`, `image_to_data`, `image_to_boxes`, `image_to_osd`, `image_to_pdf_or_hocr`,
`image_to_alto_xml`, `images_to_outputs`, `get_languages`, `get_tesseract_version`; `Output`,
`TesseractError`. `config` takes Tesseract command-line options (`--psm`, `--oem`, `--dpi`, `--tessdata-dir`,
`--user-words`, `--user-patterns`, `-c name=value`, config file names). Every Tesseract parameter is accepted, but not
every one has an effect; see the
[parameter list](https://github.com/cafercangundogdu/tesseroxide/blob/main/docs/parameters.md).

Images: a file path (PNG, JPEG, TIFF, BMP, PNM, GIF, WebP, JPEG 2000), encoded bytes, a `numpy` array
(`HxW`, `HxWx3`, `HxWx4`, `uint8`) or a `PIL.Image`.

## Models

Models are **not** included. Install Tesseract's language data (e.g. `apt install tesseract-ocr-eng`,
`brew install tesseract`) or download `.traineddata` files from
[tessdata_fast](https://github.com/tesseract-ocr/tessdata_fast) /
[tessdata_best](https://github.com/tesseract-ocr/tessdata_best), then either set `TESSDATA_PREFIX` to the
directory containing them or pass `config="--tessdata-dir DIR"`. Without either, the standard Tesseract
package directories are searched (see the main README).

## Building from source

```sh
pip install maturin
maturin build --release -m python/Cargo.toml   # from the repository root
pip install target/wheels/tesseroxide-*.whl
```

tesseroxide is an independent project. It is not affiliated with, endorsed by or sponsored by the Tesseract
OCR project or its contributors; the name "Tesseract" is used only to describe compatibility.

Licensed under Apache-2.0; see `LICENSE`, `NOTICE` (third-party attributions), `THIRD-PARTY-LICENSES` and
`licenses/README.ijg` in the wheel's `.dist-info/licenses/`.
