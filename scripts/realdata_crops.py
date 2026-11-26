#!/usr/bin/env python3
"""Produces line crops + a manifest from real datasets (roadmap 6.1, used by scripts/realbench.sh).

Usage:
  realdata_crops.py funsd <FUNSD/dataset> <output> [--split testing_data|training_data]
  realdata_crops.py tess  <tesseract-ocr/test/testing> <output>

Output: <output>/NNNNN.png + <output>/manifest.tsv  (columns: file, lang, gt, source, x, y, w, h)
  - funsd: each entity's words are split into lines by vertical overlap; the line box = the union of the word
    boxes + a margin of 25% of the height (at least 4 px); gt = the words separated by spaces.
    Lines whose box is lower than 8 px or whose text is empty are skipped.
  - tess: on page images the line boxes come from Tesseract's own page layout (`tesseract --psm 3 tsv`,
    level 4); there is no gt (empty) — only for the tesseroxide↔Tesseract identical-text ratio. Language from the file name.
  - TIFF/JPEG sources are converted to PNG (tesseroxide currently reads only PNG).
For page mode (once recognize_page exists) `pages.tsv`: page PNG, language, page gt (if any).
"""

import argparse
import csv
import glob
import json
import os
import subprocess

from PIL import Image


def clamp_box(x0, y0, x1, y1, W, H, pad):
    return max(0, x0 - pad), max(0, y0 - pad), min(W, x1 + pad), min(H, y1 + pad)


def lines_of_words(words):
    """Groups words into lines by vertical center overlap (ordered left to right)."""
    ws = sorted(
        [w for w in words if w["text"].strip()],
        key=lambda w: (w["box"][1] + w["box"][3]) / 2,
    )
    lines = []
    for w in ws:
        cy = (w["box"][1] + w["box"][3]) / 2
        h = w["box"][3] - w["box"][1]
        for ln in lines:
            if abs(ln["cy"] - cy) < 0.5 * max(h, ln["h"]):
                ln["w"].append(w)
                ln["cy"] = sum((x["box"][1] + x["box"][3]) / 2 for x in ln["w"]) / len(
                    ln["w"]
                )
                ln["h"] = max(ln["h"], h)
                break
        else:
            lines.append({"cy": cy, "h": h, "w": [w]})
    out = []
    for ln in lines:
        ws = sorted(ln["w"], key=lambda w: w["box"][0])
        out.append(ws)
    return out


def funsd(ds, out, split):
    rows, pages = [], []
    n = 0
    for ap in sorted(glob.glob(os.path.join(ds, split, "annotations", "*.json"))):
        name = os.path.basename(ap)[:-5]
        ip = os.path.join(ds, split, "images", name + ".png")
        im = Image.open(ip)
        im.load()
        W, H = im.size
        pages.append((ip, "eng", ""))
        d = json.load(open(ap, encoding="utf-8"))
        for ent in d["form"]:
            for ws in lines_of_words(ent.get("words", [])):
                x0 = min(w["box"][0] for w in ws)
                y0 = min(w["box"][1] for w in ws)
                x1 = max(w["box"][2] for w in ws)
                y1 = max(w["box"][3] for w in ws)
                if y1 - y0 < 8 or x1 - x0 < 4:
                    continue
                gt = " ".join(w["text"].strip() for w in ws)
                pad = max(4, (y1 - y0) // 4)
                b = clamp_box(x0, y0, x1, y1, W, H, pad)
                fn = f"{n:05d}.png"
                im.crop(b).save(os.path.join(out, fn))
                rows.append((fn, "eng", gt, name, b[0], b[1], b[2] - b[0], b[3] - b[1]))
                n += 1
    return rows, pages


def lang_of(fn):
    f = fn.lower()
    if "arabic" in f:
        return "ara"
    if "hebrew" in f or "hebtypo" in f:
        return "heb"
    if "devatest" in f or "raaj" in f:
        return "hin"
    return "eng"


def tess(src, out):
    rows, pages = [], []
    n = 0
    pd = os.path.join(out, "pages")
    os.makedirs(pd, exist_ok=True)
    for ip in sorted(glob.glob(os.path.join(src, "*"))):
        if not ip.lower().endswith((".tif", ".tiff", ".png", ".jpg", ".jpeg")):
            continue
        name = os.path.splitext(os.path.basename(ip))[0]
        lang = lang_of(name)
        try:
            im = Image.open(ip)
            im.load()
        except Exception:
            continue
        if im.mode not in ("L", "RGB"):
            im = im.convert("RGB" if im.mode in ("RGBA", "P", "CMYK", "LA") else "L")
        W, H = im.size
        pp = os.path.join(pd, name + ".png")
        im.save(pp)
        gtp = os.path.splitext(ip)[0] + ".txt"
        pages.append((pp, lang, gtp if os.path.exists(gtp) else ""))
        r = subprocess.run(
            ["tesseract", pp, "-", "-l", lang, "--psm", "3", "tsv"],
            capture_output=True,
            text=True,
        )
        for rec in csv.DictReader(
            r.stdout.splitlines(), delimiter="\t", quoting=csv.QUOTE_NONE
        ):
            if rec.get("level") != "4":
                continue
            x, y, w, h = (int(rec[k]) for k in ("left", "top", "width", "height"))
            if h < 8 or w < 4:
                continue
            pad = max(4, h // 4)
            b = clamp_box(x, y, x + w, y + h, W, H, pad)
            fn = f"{n:05d}.png"
            im.crop(b).save(os.path.join(out, fn))
            rows.append((fn, lang, "", name, b[0], b[1], b[2] - b[0], b[3] - b[1]))
            n += 1
    return rows, pages


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("kind", choices=["funsd", "tess"])
    ap.add_argument("src")
    ap.add_argument("out")
    ap.add_argument("--split", default="testing_data")
    a = ap.parse_args()
    os.makedirs(a.out, exist_ok=True)
    rows, pages = (
        funsd(a.src, a.out, a.split) if a.kind == "funsd" else tess(a.src, a.out)
    )
    with open(os.path.join(a.out, "manifest.tsv"), "w", encoding="utf-8") as f:
        for r in rows:
            f.write("\t".join(str(x).replace("\t", " ") for x in r) + "\n")
    with open(os.path.join(a.out, "pages.tsv"), "w", encoding="utf-8") as f:
        for p in pages:
            f.write("\t".join(p) + "\n")
    print(f"{len(rows)} lines, {len(pages)} pages -> {a.out}")


if __name__ == "__main__":
    main()
