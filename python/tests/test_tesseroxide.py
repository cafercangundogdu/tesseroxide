"""tesseroxide Python bindings tests (pytest). Model: system tessdata (eng).

    cd python && maturin develop --release && pytest tests
For corpus comparison, TESSEROXIDE_CORPUS=<ref/corpus> (engNNN.png + t13eng.txt).
"""

import os
import threading

import pytest

import tesseroxide

HERE = os.path.dirname(os.path.abspath(__file__))
LINE = os.path.join(HERE, "data", "line.png")


def test_version():
    assert tesseroxide.get_tesseract_version().startswith("5.5.4+tesseroxide.")


def test_languages():
    langs = tesseroxide.get_languages()
    assert "eng" in langs
    assert tesseroxide.get_languages("--tessdata-dir /nonexistent/dir") == []


def test_path_bytes_pil_numpy_agree():
    ref = tesseroxide.image_to_string(LINE, config="--psm 7")
    assert ref.strip() == "This is test message"
    with open(LINE, "rb") as f:
        assert tesseroxide.image_to_string(f.read(), config="--psm 7") == ref
    PIL = pytest.importorskip("PIL.Image")
    img = PIL.open(LINE)
    assert img.mode == "LA"
    assert tesseroxide.image_to_string(img, config="--psm 7") == ref
    np = pytest.importorskip("numpy")
    arr = np.array(img.convert("RGBA"))
    assert tesseroxide.image_to_string(arr, config="--psm 7") == ref


def test_image_to_data_dict():
    d = tesseroxide.image_to_data(
        LINE, config="--psm 7", output_type=tesseroxide.Output.DICT
    )
    assert d["level"][:5] == [1, 2, 3, 4, 5]
    assert d["text"][4:] == ["This", "is", "test", "message"]
    assert all(0 <= c <= 100 for c in d["conf"][4:])
    assert d["conf"][:4] == [-1, -1, -1, -1]
    s = tesseroxide.image_to_data(LINE, config="--psm 7")
    assert s.startswith("level\tpage_num\t")


def test_boxes_and_hocr():
    b = tesseroxide.image_to_boxes(LINE, config="--psm 7")
    assert b.split("\n")[0].split(" ")[0] == "T"
    h = tesseroxide.image_to_pdf_or_hocr(
        LINE, config="--psm 7", extension="hocr"
    ).decode()
    assert h.startswith("<?xml") and h.strip().endswith("</html>")


PAGE_JPG = os.path.join(HERE, "data", "page.jpg")
PAGE_TIF = os.path.join(HERE, "data", "page.tiff")


def test_page_formats_psm6():
    a = tesseroxide.image_to_string(PAGE_JPG, config="--psm 6")
    assert "The quick brown dog" in a
    assert tesseroxide.image_to_string(PAGE_TIF, config="--psm 6") == a
    PIL = pytest.importorskip("PIL.Image")
    assert tesseroxide.image_to_string(PIL.open(PAGE_JPG), config="--psm 6") == a


def test_pdf_and_alto():
    pdf = tesseroxide.image_to_pdf_or_hocr(PAGE_JPG, config="--psm 6", extension="pdf")
    assert pdf.startswith(b"%PDF-1.5") and pdf.rstrip().endswith(b"%%EOF")
    alto = tesseroxide.image_to_alto_xml(PAGE_JPG, config="--psm 6").decode()
    assert alto.startswith("<?xml") and alto.strip().endswith("</alto>")


def test_errors():
    with pytest.raises(tesseroxide.TesseractError):
        tesseroxide.image_to_string(LINE, lang="zzz", config="--psm 7")
    with pytest.raises(OSError):
        tesseroxide.image_to_string(LINE + ".missing", config="--psm 7")
    with pytest.raises(TypeError):
        tesseroxide.image_to_string(1)


def test_batch_matches_single():
    PIL = pytest.importorskip("PIL.Image")
    with open(PAGE_JPG, "rb") as f:
        jpg = f.read()
    images = [PAGE_JPG, PAGE_TIF, jpg, PIL.open(PAGE_JPG), LINE]
    for kind, single in (
        ("txt", lambda i: tesseroxide.image_to_string(i, config="--psm 6").encode()),
        ("tsv", lambda i: tesseroxide.image_to_data(i, config="--psm 6").encode()),
    ):
        want = [single(i) for i in images]
        for jobs in (1, 3, 0):
            got = tesseroxide.images_to_outputs(
                images, config="--psm 6", kind=kind, jobs=jobs
            )
            assert got == want, (kind, jobs)
    # per-image errors: raised in order, or returned in place
    with pytest.raises(OSError):
        tesseroxide.images_to_outputs([LINE, LINE + ".missing"], config="--psm 7")
    r = tesseroxide.images_to_outputs(
        [LINE + ".missing", LINE], config="--psm 7", return_exceptions=True
    )
    assert isinstance(r[0], OSError) and r[1].decode().strip() == "This is test message"


def test_threads_release_gil():
    ref = tesseroxide.image_to_string(LINE, config="--psm 7")
    out = []

    def work():
        for _ in range(5):
            out.append(tesseroxide.image_to_string(LINE, config="--psm 7"))

    ts = [threading.Thread(target=work) for _ in range(4)]
    for t in ts:
        t.start()
    for t in ts:
        t.join()
    assert out == [ref] * 20


@pytest.mark.skipif(
    "TESSEROXIDE_CORPUS" not in os.environ, reason="TESSEROXIDE_CORPUS not set"
)
def test_corpus_psm13():
    c = os.environ["TESSEROXIDE_CORPUS"]
    for lang in ("eng", "tur"):
        ref = (
            open(os.path.join(c, f"t13{lang}.txt"), encoding="utf-8").read().split("\n")
        )
        ok = 0
        for i in range(60):
            got = tesseroxide.image_to_string(
                os.path.join(c, f"{lang}{i:03d}.png"), lang=lang, config="--psm 13"
            )
            want = ref[i].split("\t", 1)[1] if "\t" in ref[i] else ref[i]
            ok += " ".join(got.split()) == " ".join(want.split())
        assert ok == 60, (lang, ok)


def test_image_to_osd():
    if "osd" not in tesseroxide.get_languages():
        pytest.skip("osd.traineddata missing")
    d = tesseroxide.image_to_osd(PAGE_JPG, output_type=tesseroxide.Output.DICT)
    assert d["orientation"] == 0 and d["rotate"] == 0 and d["script"] == "Latin"
    s = tesseroxide.image_to_osd(PAGE_JPG)
    assert s.startswith("Page number: 0\nOrientation in degrees: 0\nRotate: 0\n")
    PIL = pytest.importorskip("PIL.Image")
    d = tesseroxide.image_to_osd(
        PIL.open(PAGE_JPG).rotate(180, expand=True), output_type=tesseroxide.Output.DICT
    )
    assert d["orientation"] == 180 and d["rotate"] == 180
    with pytest.raises(tesseroxide.TesseractError):
        tesseroxide.image_to_osd(PAGE_JPG, lang="eng")
