#!/usr/bin/env python3
"""Line-image generator for all language models (roadmap 1.5, language smoke/equality test).

Usage:  langgen.py <tessdata_dir> <output_dir> [--lines 4] [--langs eng,ara,...]

For each `<tessdata>/**/*.traineddata` (including the script/ subdirectory; excluding osd/equ):
  1. lstm-unicharset + lstm-word-dawg are extracted with `combine_tessdata -u`, the word
     list is obtained with `dawg2wordlist` (if there is no dawg, letter groups are generated from the unicharset),
  2. the writing system (script) is found from the Unicode names of the characters, a macOS font covering that
     script is chosen (coverage via fontTools cmap; first the preference list, then all system fonts),
  3. `--lines` lines are drawn (PIL + raqm: correct bidi and shaping): `<out>/<lang>/NN.png` + `.gt`.
A `/` in the language name -> `_` (script/Latin -> script_Latin). `<out>/<lang>/meta.txt`: script, font, source.
Deterministic: seed from the language name (crc32). fontTools is required (ref/qa/venv).
"""

import argparse
import glob
import os
import random
import subprocess
import sys
import tempfile
import unicodedata
import zlib

from PIL import Image, ImageDraw, ImageFont

# fonts that "cover" every character but draw no glyph / symbol fonts
SKIP_FONTS = (
    "LastResort",
    "Apple Color Emoji",
    "Webdings",
    "Wingdings",
    "ZapfDingbats",
    "Keyboard",
    "Apple Braille",
    "Apple Symbols",
    "Bodoni Ornaments",
    "Hoefler Text Ornaments",
)
FONT_DIRS = [
    "/System/Library/Fonts",
    "/System/Library/Fonts/Supplemental",
    "/Library/Fonts",
]

# script -> preferred fonts (file name, ttc index)
PREF = {
    "LATIN": [("Arial.ttf", 0), ("Times New Roman.ttf", 0), ("Arial Unicode.ttf", 0)],
    "CYRILLIC": [("Arial.ttf", 0), ("Times New Roman.ttf", 0)],
    "GREEK": [("Arial.ttf", 0), ("Times New Roman.ttf", 0)],
    "ARABIC": [("GeezaPro.ttc", 0), ("DecoTypeNaskh.ttc", 0), ("Arial Unicode.ttf", 0)],
    "HEBREW": [("SFHebrew.ttf", 0), ("ArialHB.ttc", 0), ("Raanana.ttc", 0)],
    "DEVANAGARI": [
        ("Kohinoor.ttc", 0),
        ("ITFDevanagari.ttc", 0),
        ("DevanagariMT.ttc", 0),
    ],
    "BENGALI": [("KohinoorBangla.ttc", 0), ("Bangla MN.ttc", 0)],
    "GUJARATI": [("KohinoorGujarati.ttc", 0), ("Gujarati Sangam MN.ttc", 0)],
    "GURMUKHI": [("Gurmukhi MN.ttc", 0), ("Gurmukhi Sangam MN.ttc", 0)],
    "TAMIL": [("Tamil MN.ttc", 0), ("Tamil Sangam MN.ttc", 0)],
    "TELUGU": [("KohinoorTelugu.ttc", 0), ("Telugu MN.ttc", 0)],
    "KANNADA": [("NotoSansKannada.ttc", 0), ("Kannada MN.ttc", 0)],
    "MALAYALAM": [("Malayalam MN.ttc", 0), ("Malayalam Sangam MN.ttc", 0)],
    "ORIYA": [("NotoSansOriya.ttc", 0), ("Oriya MN.ttc", 0)],
    "SINHALA": [("Sinhala MN.ttc", 0), ("Sinhala Sangam MN.ttc", 0)],
    "THAI": [("Thonburi.ttc", 0), ("Ayuthaya.ttf", 0)],
    "LAO": [("Lao MN.ttc", 0), ("Lao Sangam MN.ttf", 0)],
    "KHMER": [("Khmer MN.ttc", 0), ("Khmer Sangam MN.ttf", 0)],
    "MYANMAR": [("Myanmar MN.ttc", 0), ("NotoSansMyanmar.ttc", 0)],
    "TIBETAN": [("Kokonor.ttf", 0)],
    "GEORGIAN": [("SFGeorgian.ttf", 0)],
    "ARMENIAN": [("SFArmenian.ttf", 0), ("Mshtakan.ttc", 0)],
    "ETHIOPIC": [("Kefa.ttc", 0)],
    "CHEROKEE": [("PlantagenetCherokee.ttf", 0)],
    "SYRIAC": [("NotoSansSyriac-Regular.ttf", 0)],
    "THAANA": [("NotoSansThaana-Regular.ttf", 0)],
    "CANADIAN": [("EuphemiaCAS.ttc", 0), ("NotoSansCanadianAboriginal-Regular.otf", 0)],
    "HAN": [("Hiragino Sans GB.ttc", 0), ("STHeiti Medium.ttc", 0), ("Songti.ttc", 0)],
    "HAN_TRA": [
        ("Songti.ttc", 0),
        ("STHeiti Medium.ttc", 0),
        ("Hiragino Sans GB.ttc", 0),
    ],
    "JAPANESE": [("ヒラギノ角ゴシック W3.ttc", 0), ("Hiragino Sans GB.ttc", 0)],
    "HANGUL": [("AppleSDGothicNeo.ttc", 0), ("AppleGothic.ttf", 0)],
}
# languages whose words are written without spaces (words are joined on a single line)
NOSPACE = {
    "chi_sim",
    "chi_tra",
    "chi_sim_vert",
    "chi_tra_vert",
    "jpn",
    "jpn_vert",
    "tha",
    "lao",
    "khm",
    "mya",
    "bod",
    "dzo",
    "script/HanS",
    "script/HanT",
    "script/HanS_vert",
    "script/HanT_vert",
    "script/Japanese",
    "script/Japanese_vert",
    "script/Thai",
    "script/Lao",
    "script/Khmer",
    "script/Myanmar",
    "script/Tibetan",
}


def script_of(ch):
    try:
        n = unicodedata.name(ch)
    except ValueError:
        return None
    w = n.split()[0]
    if w in ("CJK",):
        return "HAN"
    if w in ("HIRAGANA", "KATAKANA"):
        return "JAPANESE"
    if w == "HANGUL":
        return "HANGUL"
    if w in (
        "DIGIT",
        "FULLWIDTH",
        "COMMA",
        "FULL",
        "HYPHEN-MINUS",
        "QUOTATION",
        "APOSTROPHE",
        "LEFT",
        "RIGHT",
        "SOLIDUS",
        "COLON",
        "SEMICOLON",
        "EXCLAMATION",
        "QUESTION",
        "PERCENT",
        "AMPERSAND",
        "NUMBER",
        "DOLLAR",
        "ASTERISK",
        "PLUS",
        "EQUALS",
        "LESS-THAN",
        "GREATER-THAN",
        "COMMERCIAL",
        "REVERSE",
        "CIRCUMFLEX",
        "LOW",
        "GRAVE",
        "VERTICAL",
        "TILDE",
        "SPACE",
        "COMBINING",
        "ZERO",
        "NO-BREAK",
        "EM",
        "EN",
        "BULLET",
        "HORIZONTAL",
        "DEGREE",
        "SECTION",
        "PILCROW",
        "MIDDLE",
        "YEN",
        "POUND",
        "EURO",
        "CENT",
        "COPYRIGHT",
        "REGISTERED",
        "TRADE",
        "MULTIPLICATION",
        "DIVISION",
        "PLUS-MINUS",
        "DOUBLE",
        "SINGLE",
        "INVERTED",
        "MACRON",
        "ACUTE",
        "DIAERESIS",
        "CEDILLA",
        "BROKEN",
        "NOT",
        "SOFT",
        "FEMININE",
        "MASCULINE",
        "SUPERSCRIPT",
        "VULGAR",
        "IDEOGRAPHIC",
        "MICRO",
        "DAGGER",
        "PER",
        "PRIME",
        "MINUS",
        "RIGHTWARDS",
        "LEFTWARDS",
        "ZERO-WIDTH",
        "ZERO WIDTH",
        "BLACK",
        "WHITE",
        "OPEN",
        "KATAKANA-HIRAGANA",
    ):
        return None
    return w


def load_cmaps():
    """All system fonts (file, index) -> set of code points. Cache: output directory instead of ~/.cache."""
    from fontTools.ttLib import TTCollection, TTFont

    out = {}
    for d in FONT_DIRS:
        for f in sorted(os.listdir(d)):
            p = os.path.join(d, f)
            if not f.lower().endswith((".ttf", ".otf", ".ttc")) or f.startswith(
                SKIP_FONTS
            ):
                continue
            try:
                if f.lower().endswith(".ttc"):
                    fonts = TTCollection(p, lazy=True).fonts[:1]
                else:
                    fonts = [TTFont(p, lazy=True)]
                for i, ft in enumerate(fonts):
                    cm = ft.getBestCmap() or {}
                    # macOS file names may be NFD (ヒラギノ…); NFC so they match the preference list
                    out[(unicodedata.normalize("NFC", f), i)] = (
                        p,
                        frozenset(cm.keys()),
                    )
            except Exception:
                continue
    return out


def words_of(model, tmp):
    """(words, unicharset characters, source)"""
    pre = os.path.join(tmp, "m")
    subprocess.run(
        ["combine_tessdata", "-u", model, pre],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    uni = pre + ".lstm-unicharset"
    chars = []
    if os.path.exists(uni):
        with open(uni, encoding="utf-8", errors="replace") as f:
            lines = f.read().split("\n")
        for ln in lines[1:]:
            if not ln.strip():
                continue
            u = ln.split(" ")[0]
            if u in ("NULL", "Joined", "|Broken|0|1") or not u:
                continue
            chars.append(u)
    dawg = pre + ".lstm-word-dawg"
    words = []
    if os.path.exists(dawg) and os.path.exists(uni):
        wl = os.path.join(tmp, "words.txt")
        subprocess.run(
            ["dawg2wordlist", uni, dawg, wl],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        if os.path.exists(wl):
            with open(wl, encoding="utf-8", errors="replace") as f:
                words = [w.strip() for w in f if w.strip()]
    for f in glob.glob(pre + ".*"):
        os.remove(f)
    return words, chars, ("dawg" if words else "unicharset")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("tessdata")
    ap.add_argument("out")
    ap.add_argument("--lines", type=int, default=5)
    ap.add_argument("--langs", default="")
    ap.add_argument(
        "--force",
        action="store_true",
        help="also regenerate existing language directories",
    )
    a = ap.parse_args()
    models = sorted(
        glob.glob(os.path.join(a.tessdata, "*.traineddata"))
        + glob.glob(os.path.join(a.tessdata, "script", "*.traineddata"))
    )
    want = set(x for x in a.langs.split(",") if x)
    cmaps = load_cmaps()
    print(f"{len(cmaps)} font", file=sys.stderr)
    tmp = tempfile.mkdtemp()
    for m in models:
        lang = os.path.relpath(m, a.tessdata)[: -len(".traineddata")]
        if lang in ("osd", "equ") or (want and lang not in want):
            continue
        if not a.force and os.path.exists(
            os.path.join(a.out, lang.replace("/", "_"), "meta.txt")
        ):
            continue
        rng = random.Random(zlib.crc32(lang.encode()))
        words, chars, src = words_of(m, tmp)
        if not chars:
            print(f"{lang}: no unicharset, skipped", file=sys.stderr)
            continue
        pool = words if words else None
        if pool is None:
            letters = [
                c for c in chars if any(unicodedata.category(x)[0] == "L" for x in c)
            ] or chars
            pool = [
                "".join(rng.choice(letters) for _ in range(rng.randint(2, 6)))
                for _ in range(400)
            ]
        # script: majority of the characters in the random sample; if a non-Latin script is more than 15%, that one
        # (dictionaries also contain Latin words)
        probe = pool if len(pool) <= 3000 else rng.sample(pool, 3000)
        cnt = {}
        for w in probe:
            for ch in w:
                s = script_of(ch)
                if s:
                    cnt[s] = cnt.get(s, 0) + 1
        tot = sum(cnt.values()) or 1
        nonlat = {k: v for k, v in cnt.items() if k != "LATIN" and v / tot > 0.15}
        named = (
            lang.split("/")[-1].upper().replace("_VERT", "")
            if lang.startswith("script/")
            else ""
        )
        named = {"HANS": "HAN", "HANT": "HAN"}.get(named, named)
        if named in cnt and named != "LATIN":
            # script/<Script> models mostly also contain Latin words; the named script is preferred
            script = named
        elif "JAPANESE" in cnt and cnt["JAPANESE"] / tot > 0.05:
            script = "JAPANESE"
        elif nonlat:
            script = max(nonlat, key=nonlat.get)
        else:
            script = max(cnt, key=cnt.get) if cnt else "LATIN"
        okscr = {script, None} | ({"HAN"} if script == "JAPANESE" else set())
        spool = [w for w in pool if all(script_of(c) in okscr for c in w)]
        if len(spool) >= 20:
            pool = spool
        pref_key = (
            "HAN_TRA"
            if script == "HAN" and ("tra" in lang or "HanT" in lang)
            else script
        )
        # font selection: the one best covering the characters of the sampled words (preference list first; if the preferred
        # font covers 97%, it is chosen, and the uncovered words are discarded)
        sample = pool if len(pool) <= 5000 else rng.sample(pool, 5000)
        need = {ord(c) for w in sample for c in w if not c.isspace()}
        prefs = [k for k in PREF.get(pref_key, []) if k in cmaps]
        cands = prefs + [k for k in cmaps if k not in prefs]
        best, bcov = None, -1.0
        for j, k in enumerate(cands):
            cov = len(need & cmaps[k][1]) / max(1, len(need))
            if cov > bcov + 1e-9:
                best, bcov = k, cov
            if cov >= 0.999 or (j < len(prefs) and cov >= 0.97):
                break
        fpath, fset = cmaps[best][0], cmaps[best][1]
        ok = [w for w in sample if all(ord(c) in fset or c.isspace() for c in w)]
        if not ok:
            print(f"{lang}: no words drawable with the font", file=sys.stderr)
            continue
        nospace = lang in NOSPACE
        od = os.path.join(a.out, lang.replace("/", "_"))
        os.makedirs(od, exist_ok=True)
        sizes = [32, 40, 26, 36, 30, 44]
        for i in range(a.lines):
            target = 10 if script in ("HAN", "JAPANESE", "HANGUL") else 28
            ws, n = [], 0
            while n < target and len(ws) < 12:
                w = rng.choice(ok)
                ws.append(w)
                n += len(w) + 1
            text = ("" if nospace else " ").join(ws)
            if i == a.lines - 1 and all(ord(c) in fset for c in "0123456789"):
                text += (" " if not nospace else "") + str(rng.randint(10, 9999))
            size = sizes[i % len(sizes)]
            font = ImageFont.truetype(
                fpath, size, index=best[1], layout_engine=ImageFont.Layout.RAQM
            )
            pad = size // 3
            if lang.endswith("_vert"):
                # Vertical models: characters are stacked (column), then rotated 90° counter-clockwise
                # (the top of the column goes to the left) — Tesseract feeds a vertical line to the network in this direction.
                text = text.replace(" ", "")
                step = int(size * 1.15)
                W, H = size * 2 + 2 * pad, step * len(text) + 2 * pad
                img = Image.new("L", (W, H), 255)
                dr = ImageDraw.Draw(img)
                for j, ch in enumerate(text):
                    bx0, by0, bx1, by1 = font.getbbox(ch)
                    dr.text(
                        ((W - (bx1 - bx0)) // 2 - bx0, pad + j * step),
                        ch,
                        font=font,
                        fill=0,
                    )
                img = img.rotate(90, expand=True, fillcolor=255)
            else:
                x0, y0, x1, y1 = font.getbbox(text)
                W, H = max(1, x1 - x0) + 2 * pad, max(1, y1 - y0) + 2 * pad
                img = Image.new("L", (W, H), 255)
                ImageDraw.Draw(img).text((pad - x0, pad - y0), text, font=font, fill=0)
            img.save(os.path.join(od, f"{i:02d}.png"))
            with open(os.path.join(od, f"{i:02d}.gt"), "w", encoding="utf-8") as f:
                f.write(text + "\n")
        with open(os.path.join(od, "meta.txt"), "w", encoding="utf-8") as f:
            f.write(
                f"lang={lang}\nscript={script}\nfont={os.path.basename(fpath)}#{best[1]}\ncoverage={bcov:.3f}\n"
                f"source={src}\nwords={len(words)}\n"
            )
        print(
            f"{lang}\t{script}\t{os.path.basename(fpath)}\tcov={bcov:.3f}\t{src}",
            file=sys.stderr,
        )


if __name__ == "__main__":
    main()
