# Derived from pytesseract 0.3.14 (https://github.com/madmaze/pytesseract),
# Apache License, Version 2.0: pytesseract/pytesseract.py (public API: function names and
# signatures, Output, TesseractError, the OSD key table, the TSV-to-dict conversion)
# Adapted and modified by the tesseroxide Authors. See NOTICE, section 8.

"""tesseroxide — Tesseract-compatible OCR (pure Rust LSTM engine), pytesseract-like API.

    import tesseroxide
    tesseroxide.image_to_string("line.png", lang="tur", config="--psm 7")
    tesseroxide.image_to_data(pil_image, config="--psm 7", output_type=tesseroxide.Output.DICT)

Image: file path (str / os.PathLike; PNG, JPEG, TIFF, BMP, PNM, GIF, WebP, JPEG 2000), encoded bytes (bytes), numpy array (HxW, HxWx3, HxWx4;
uint8) or PIL.Image. `config` are Tesseract command-line options (``--psm``, ``--oem``,
``--dpi``, ``--tessdata-dir``, ``--user-words``, ``--user-patterns``, `-c name=value`, config names).
The GIL is released during recognition; models are cached within the process.
"""

from __future__ import annotations

import os
import shlex
import sys
from typing import Any, Dict, List, Optional

from . import _native

__all__ = [
    "Output",
    "TesseractError",
    "get_languages",
    "get_tesseract_version",
    "image_to_alto_xml",
    "image_to_boxes",
    "image_to_data",
    "image_to_osd",
    "image_to_pdf_or_hocr",
    "image_to_string",
    "images_to_outputs",
]

__version__ = _native.version().split("+tesseroxide.")[-1]


class Output:
    BYTES = "bytes"
    DATAFRAME = "data.frame"
    DICT = "dict"
    STRING = "string"


class TesseractError(RuntimeError):
    """Recognition error (equivalent of pytesseract.TesseractError: ``status``, ``message``)."""

    def __init__(self, status: int, message: str):
        super().__init__(status, message)
        self.status = status
        self.message = message


def _split(config: str) -> List[str]:
    return shlex.split(config or "", posix=sys.platform != "win32")


def _run(image: Any, lang: Optional[str], config: str, kind: str) -> bytes:
    args = _split(config)
    try:
        if isinstance(image, (str, os.PathLike)):
            return _native.recognize_file(os.fspath(image), lang, args, kind)
        if isinstance(image, (bytes, bytearray, memoryview)):
            return _native.recognize_encoded(bytes(image), lang, args, kind)
        data, w, h, c = _to_raw(image)
        return _native.recognize_raw(data, w, h, c, lang, args, kind)
    except (ValueError, RuntimeError) as e:
        raise TesseractError(1, str(e)) from None


def _to_raw(image: Any):
    """numpy array / PIL.Image -> (bytes, width, height, channels)."""
    try:
        import numpy as np  # noqa: F401
    except ImportError:  # pragma: no cover
        np = None
    try:
        from PIL import Image
    except ImportError:  # pragma: no cover
        Image = None

    if Image is not None and isinstance(image, Image.Image):
        mode = image.mode
        if mode in ("1", "I;16", "I;16B", "I;16L", "I", "F"):
            image = image.convert("L")
        elif mode == "LA":
            image = image.convert("RGBA")
        elif mode == "P":
            image = image.convert("RGBA" if "transparency" in image.info else "RGB")
        elif mode not in ("L", "RGB", "RGBA"):
            image = image.convert("RGB")
        c = {"L": 1, "RGB": 3, "RGBA": 4}[image.mode]
        return image.tobytes(), image.width, image.height, c

    if np is not None and isinstance(image, np.ndarray):
        a = image
        if a.dtype == bool:
            a = a.astype(np.uint8) * 255
        elif a.dtype != np.uint8:
            if np.issubdtype(a.dtype, np.floating) and a.size and a.max() <= 1.0:
                a = a * 255.0
            a = np.clip(a, 0, 255).astype(np.uint8)
        if a.ndim == 3 and a.shape[2] == 1:
            a = a[:, :, 0]
        if a.ndim == 2:
            c = 1
        elif a.ndim == 3 and a.shape[2] in (3, 4):
            c = a.shape[2]
        elif a.ndim == 3 and a.shape[2] == 2:  # grayscale + alpha
            a = np.dstack([a[:, :, 0]] * 3 + [a[:, :, 1]])
            c = 4
        else:
            raise TypeError(f"Unsupported image array shape {image.shape}")
        a = np.ascontiguousarray(a)
        return a.tobytes(), a.shape[1], a.shape[0], c

    raise TypeError("Unsupported image object")


def image_to_string(
    image,
    lang: Optional[str] = None,
    config: str = "",
    nice: int = 0,
    output_type: str = Output.STRING,
    timeout: int = 0,
) -> Any:
    """Recognized text (Tesseract ``txt`` output)."""
    out = _run(image, lang, config, "txt")
    if output_type == Output.BYTES:
        return out
    if output_type == Output.DICT:
        return {"text": out.decode("utf-8")}
    return out.decode("utf-8")


def images_to_outputs(
    images,
    lang: Optional[str] = None,
    config: str = "",
    kind: str = "txt",
    jobs: int = 0,
    return_exceptions: bool = False,
) -> List[Any]:
    """Batch recognition (throughput mode): every image gets the same output as the single-image
    functions (``kind``: txt, tsv, box, hocr, alto, page, pdf, lstmbox, wordstrbox -> ``bytes``), but one
    model is loaded and shared, and ``jobs`` images are recognized at a time (0 = physical cores, each
    image on one core). Results are in input order. A failing image raises ``TesseractError`` (or
    ``OSError`` for unreadable files) unless ``return_exceptions=True``, which puts the exception
    instance in its place instead. OSD (``--psm 0``) is not supported here."""
    items = []
    for image in images:
        if isinstance(image, (str, os.PathLike)):
            items.append(os.fspath(image))
        elif isinstance(image, (bytes, bytearray, memoryview)):
            items.append(bytes(image))
        else:
            items.append(_to_raw(image))
    try:
        out = _native.recognize_batch(items, lang, _split(config), kind, jobs)
    except (ValueError, RuntimeError) as e:
        raise TesseractError(1, str(e)) from None
    res = []
    for r in out:
        if isinstance(r, (ValueError, RuntimeError)) and not isinstance(r, OSError):
            r = TesseractError(1, str(r))
        if isinstance(r, BaseException) and not return_exceptions:
            raise r
        res.append(r)
    return res


def image_to_boxes(
    image,
    lang: Optional[str] = None,
    config: str = "",
    nice: int = 0,
    output_type: str = Output.STRING,
    timeout: int = 0,
) -> Any:
    """Character boxes (Tesseract ``makebox``: ``character left bottom right top page``)."""
    out = _run(image, lang, config, "box")
    if output_type == Output.BYTES:
        return out
    text = out.decode("utf-8")
    if output_type == Output.DICT:
        return _table_to_dict("char left bottom right top page\n" + text, " ", 0)
    return text


def image_to_data(
    image,
    lang: Optional[str] = None,
    config: str = "",
    nice: int = 0,
    output_type: str = Output.STRING,
    timeout: int = 0,
    pandas_config=None,
) -> Any:
    """TSV (level, page/block/paragraph/line/word numbers, box, confidence, text)."""
    out = _run(image, lang, config, "tsv")
    if output_type == Output.BYTES:
        return out
    if output_type == Output.DATAFRAME:
        import io

        import pandas as pd
        from csv import QUOTE_NONE

        kwargs = {"quoting": QUOTE_NONE, "sep": "\t"}
        if pandas_config:
            kwargs.update(pandas_config)
        return pd.read_csv(io.BytesIO(out), **kwargs)
    text = out.decode("utf-8")
    if output_type == Output.DICT:
        return _table_to_dict(text, "\t", -1)
    return text


_OSD_KEYS = {
    "Page number": ("page_num", int),
    "Orientation in degrees": ("orientation", int),
    "Rotate": ("rotate", int),
    "Orientation confidence": ("orientation_conf", float),
    "Script": ("script", str),
    "Script confidence": ("script_conf", float),
}


def image_to_osd(
    image,
    lang: str = "osd",
    config: str = "",
    nice: int = 0,
    output_type: str = Output.STRING,
    timeout: int = 0,
) -> Any:
    """Orientation and script detection (Tesseract ``--psm 0``; requires ``osd.traineddata``)."""
    out = _run(image, lang, f"--psm 0 {config.strip()}", "osd")
    if output_type == Output.BYTES:
        return out
    text = out.decode("utf-8")
    if output_type == Output.DICT:
        d: Dict[str, Any] = {}
        for line in text.split("\n"):
            kv = line.split(": ")
            if len(kv) == 2 and kv[0] in _OSD_KEYS:
                key, typ = _OSD_KEYS[kv[0]]
                try:
                    d[key] = typ(kv[1])
                except ValueError:
                    pass
        return d
    return text


def image_to_pdf_or_hocr(
    image,
    lang: Optional[str] = None,
    config: str = "",
    nice: int = 0,
    extension: str = "pdf",
    timeout: int = 0,
) -> bytes:
    """Searchable PDF or hOCR bytes (Tesseract `pdf` / `hocr` output)."""
    if extension not in ("pdf", "hocr"):
        raise ValueError(f"Unsupported extension: {extension}")
    return _run(image, lang, config, extension)


def image_to_alto_xml(
    image, lang: Optional[str] = None, config: str = "", nice: int = 0, timeout: int = 0
) -> bytes:
    """ALTO XML bytes (Tesseract `alto` output)."""
    return _run(image, lang, config, "alto")


def _to_value(v: str):
    try:
        return int(v)
    except ValueError:
        try:
            return float(v)
        except ValueError:
            return v


def _table_to_dict(table: str, sep: str, str_col_idx: int) -> Dict[str, list]:
    """Identical to pytesseract ``file_to_dict``: numeric columns int/float, text column str."""
    rows = [r for r in table.split("\n") if r]
    if not rows:
        return {}
    header = rows[0].split(sep)
    result: Dict[str, list] = {h: [] for h in header}
    n = len(header)
    str_idx = str_col_idx if str_col_idx >= 0 else n + str_col_idx
    for r in rows[1:]:
        cells = r.split(sep)
        if len(cells) < n:
            cells += [""] * (n - len(cells))
        for i, h in enumerate(header):
            result[h].append(cells[i] if i == str_idx else _to_value(cells[i]))
    return result


def get_languages(config: str = "") -> List[str]:
    """``--list-langs``; ``--tessdata-dir`` may be given inside ``config``."""
    args = _split(config)
    d = None
    for i, a in enumerate(args):
        if a == "--tessdata-dir" and i + 1 < len(args):
            d = args[i + 1]
    return _native.list_languages(d)[1]


def get_tesseract_version() -> str:
    """Emulated Tesseract version + tesseroxide (``5.5.4+tesseroxide.<version>``)."""
    return _native.version()
