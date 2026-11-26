"""`tesseroxide` CLI as pytesseract's `tesseract_cmd`: are the results identical to Tesseract?

    TESSEROXIDE_CLI=target/release/tesseroxide TESSEROXIDE_CORPUS=<ref/corpus> pytest python/tests/test_pytesseract_cli.py

Until page layout (PSM 3) and non-PNG formats are wired up, PSM 7/13 are compared on a single-line corpus.
If the real `tesseract` is not on PATH only the tesseroxide side is checked.
"""

import os
import shutil

import pytest

pytesseract = pytest.importorskip("pytesseract")
CLI = os.environ.get("TESSEROXIDE_CLI")
CORPUS = os.environ.get("TESSEROXIDE_CORPUS")
pytestmark = pytest.mark.skipif(
    not CLI or not CORPUS, reason="TESSEROXIDE_CLI / TESSEROXIDE_CORPUS not set"
)
TESSERACT = shutil.which("tesseract")


def with_cmd(cmd, fn, *a, **kw):
    old = pytesseract.pytesseract.tesseract_cmd
    pytesseract.pytesseract.tesseract_cmd = cmd
    try:
        return fn(*a, **kw)
    finally:
        pytesseract.pytesseract.tesseract_cmd = old


def images(lang, n=60):
    return [os.path.join(CORPUS, f"{lang}{i:03d}.png") for i in range(n)]


def test_version_and_languages():
    v = with_cmd(CLI, pytesseract.get_tesseract_version.__wrapped__)
    assert str(v) == "5.5.4"
    langs = with_cmd(CLI, pytesseract.get_languages.__wrapped__, "")
    assert "eng" in langs and "tur" in langs
    assert (
        with_cmd(CLI, pytesseract.get_languages.__wrapped__, "--tessdata-dir /dev/null")
        == []
    )
    if TESSERACT:
        assert langs == with_cmd(TESSERACT, pytesseract.get_languages.__wrapped__, "")


@pytest.mark.parametrize("lang", ["eng", "tur"])
@pytest.mark.parametrize("psm", [7, 13])
def test_image_to_string_same_as_tesseract(lang, psm):
    if not TESSERACT:
        pytest.skip("tesseract not found")
    same = 0
    for p in images(lang):
        a = with_cmd(
            CLI, pytesseract.image_to_string, p, lang=lang, config=f"--psm {psm}"
        )
        b = with_cmd(
            TESSERACT, pytesseract.image_to_string, p, lang=lang, config=f"--psm {psm}"
        )
        same += a == b
    assert same == 60


def test_image_to_data_text_and_conf_same():
    if not TESSERACT:
        pytest.skip("tesseract not found")
    for p in images("eng", 20):
        a = with_cmd(
            CLI,
            pytesseract.image_to_data,
            p,
            config="--psm 7",
            output_type=pytesseract.Output.DICT,
        )
        b = with_cmd(
            TESSERACT,
            pytesseract.image_to_data,
            p,
            config="--psm 7",
            output_type=pytesseract.Output.DICT,
        )
        assert a["level"] == b["level"]
        assert a["text"] == b["text"]
        if a["conf"] != b["conf"] and all(c in (-1, 100) for c in a["conf"]):
            # the layout path does not populate `WordResult::certainty` yet (confidences appear as 100)
            pytest.xfail("waiting on layout field: WordResult.certainty")
        assert a["conf"] == b["conf"]


def test_boxes_hocr_and_errors():
    p = images("eng", 1)[0]
    boxes = with_cmd(CLI, pytesseract.image_to_boxes, p, config="--psm 7")
    first = boxes.split("\n")[0].split(" ")
    assert len(first) == 6 and all(x.isdigit() for x in first[1:])
    hocr = with_cmd(
        CLI, pytesseract.image_to_pdf_or_hocr, p, config="--psm 7", extension="hocr"
    ).decode()
    assert hocr.startswith("<?xml") and hocr.strip().endswith("</html>")
    with pytest.raises(pytesseract.TesseractError) as e:
        with_cmd(CLI, pytesseract.image_to_osd, p)
    assert "OSD Only" in e.value.message
    with pytest.raises(pytesseract.TesseractError):
        with_cmd(CLI, pytesseract.image_to_string, p, lang="zzz", config="--psm 7")
