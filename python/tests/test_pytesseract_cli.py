"""`tesseroxide` CLI as pytesseract's `tesseract_cmd`: are the results identical to Tesseract?

    TESSEROXIDE_CLI=target/release/tesseroxide TESSEROXIDE_CORPUS=<ref/corpus> pytest python/tests/test_pytesseract_cli.py

Compared are the single-line corpus (PSM 7/13), the page images in `data/` (JPEG and TIFF, PSM 3),
OSD and the error messages. The `tesseract` on PATH has to be the version that tesseroxide reports
(5.5.4). Without one only the tesseroxide side is checked and the pure comparisons are skipped.
"""

import os
import re
import shutil

import pytest

pytesseract = pytest.importorskip("pytesseract")
CLI = os.environ.get("TESSEROXIDE_CLI")
CORPUS = os.environ.get("TESSEROXIDE_CORPUS")
pytestmark = pytest.mark.skipif(
    not CLI or not CORPUS, reason="TESSEROXIDE_CLI / TESSEROXIDE_CORPUS not set"
)
TESSERACT = shutil.which("tesseract")
needs_tesseract = pytest.mark.skipif(not TESSERACT, reason="tesseract not found")

HERE = os.path.dirname(os.path.abspath(__file__))
LINE = os.path.join(HERE, "data", "line.png")
PAGE_JPG = os.path.join(HERE, "data", "page.jpg")
PAGE_TIF = os.path.join(HERE, "data", "page.tiff")


def with_cmd(cmd, fn, *a, **kw):
    old = pytesseract.pytesseract.tesseract_cmd
    pytesseract.pytesseract.tesseract_cmd = cmd
    try:
        return fn(*a, **kw)
    finally:
        pytesseract.pytesseract.tesseract_cmd = old


def same(fn, *a, **kw):
    """tesseroxide's result; with `tesseract` on PATH it has to be equal to Tesseract's."""
    got = with_cmd(CLI, fn, *a, **kw)
    if TESSERACT:
        assert got == with_cmd(TESSERACT, fn, *a, **kw)
    return got


def same_error(fn, *a, **kw):
    """The same for a failing call: (exit status, stderr as pytesseract reports it)."""

    def error(*a, **kw):
        with pytest.raises(pytesseract.TesseractError) as e:
            fn(*a, **kw)
        return e.value.status, e.value.message

    return same(error, *a, **kw)


def images(lang, n=60):
    return [os.path.join(CORPUS, f"{lang}{i:03d}.png") for i in range(n)]


def test_version_and_languages():
    # the version of this repository, as a local version label of the Tesseract version
    with open(os.path.join(HERE, "..", "pyproject.toml"), encoding="utf-8") as f:
        version = re.search(r'^version = "(.+)"$', f.read(), re.M).group(1)
    v = with_cmd(CLI, pytesseract.get_tesseract_version.__wrapped__)
    assert str(v) == f"5.5.4+tesseroxide.{version}"
    if TESSERACT:
        t = with_cmd(TESSERACT, pytesseract.get_tesseract_version.__wrapped__)
        assert str(t) == v.public
    langs = same(pytesseract.get_languages.__wrapped__, "")
    assert "eng" in langs and "tur" in langs
    assert same(pytesseract.get_languages.__wrapped__, "--tessdata-dir /dev/null") == []


@needs_tesseract
@pytest.mark.parametrize("lang", ["eng", "tur"])
@pytest.mark.parametrize("psm", [7, 13])
def test_image_to_string_same_as_tesseract(lang, psm):
    for p in images(lang):
        same(pytesseract.image_to_string, p, lang=lang, config=f"--psm {psm}")


@needs_tesseract
def test_image_to_data_same_as_tesseract():
    # the TSV as written: boxes, confidences (not rounded) and text
    for p in images("eng", 20):
        same(pytesseract.image_to_data, p, config="--psm 7")


@pytest.mark.parametrize("page", [PAGE_JPG, PAGE_TIF])
def test_page_default_psm(page):
    assert "The quick brown dog" in same(pytesseract.image_to_string, page)
    rows = same(pytesseract.image_to_data, page).splitlines()
    assert rows[0].startswith("level\tpage_num\t")
    words = [r.split("\t") for r in rows if r.startswith("5\t")]
    assert words[0][11] == "This" and all(0 < float(w[10]) < 100 for w in words)


def test_boxes_hocr_and_errors():
    p = images("eng", 1)[0]
    boxes = same(pytesseract.image_to_boxes, p, config="--psm 7")
    first = boxes.split("\n")[0].split(" ")
    assert len(first) == 6 and all(x.isdigit() for x in first[1:])
    hocr = same(
        pytesseract.image_to_pdf_or_hocr, p, config="--psm 7", extension="hocr"
    ).decode()
    assert hocr.startswith("<?xml") and hocr.strip().endswith("</html>")
    status, message = same_error(
        pytesseract.image_to_string, p, lang="zzz", config="--psm 7"
    )
    assert status == 1 and "Failed loading language 'zzz'" in message


def test_osd():
    osd = same(pytesseract.image_to_osd, PAGE_JPG, output_type=pytesseract.Output.DICT)
    assert (osd["orientation"], osd["rotate"], osd["script"]) == (0, 0, "Latin")
    status, message = same_error(pytesseract.image_to_osd, LINE)
    assert status == 1 and "Too few characters" in message
