"""Test sets (deterministic seeds):
  hard*.png   Turkish hard lines (blurred / noisy / inverted colors, 14-60 px fonts)       seed 7
  sc*.png     heights that force the Leptonica pixScale branches                          seed 3
              9->4x, 18->2x, 72->0.5, 144->0.25, 288->0.125, 100/57 area-map, 30/37 LI+sharpen, 20 LI
  corpus/     eng+tur line corpus (default 60+60; same generator as ref/corpus/gen.py)    seed 11

Usage: python3 harness/gen_tests.py [output_dir] [--sets hard,sc,corpus] [--corpus-n 60]
harness/gen.py is used for line*.png and page.png.
"""

import argparse
import io
import os
import random
import sys

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from fonts import font  # noqa: E402

ap = argparse.ArgumentParser()
ap.add_argument("out", nargs="?", default=".")
ap.add_argument("--sets", default="hard,sc,corpus")
ap.add_argument("--corpus-n", type=int, default=60)
args = ap.parse_args()
OUT = args.out
SETS = set(args.sets.split(","))
os.makedirs(OUT, exist_ok=True)


def P(*a):
    return os.path.join(OUT, *a)


def text_bbox(line, f):
    return ImageDraw.Draw(Image.new("L", (1, 1))).textbbox((0, 0), line, font=f)


if "hard" in SETS:
    random.seed(7)
    np.random.seed(7)
    words = "Fatura toplam tutarı müşteri numarası ödeme tarihi İstanbul Çağlayan şirketi vergi dairesi 1.234,56 TL %18 KDV".split()
    fonts = ["sans", "serif", "mono", "sans-bold"]
    for i in range(12):
        line = " ".join(random.choice(words) for _ in range(random.randint(3, 6)))
        f = font(random.choice(fonts), random.choice([14, 18, 24, 40, 60]))
        bb = text_bbox(line, f)
        im = Image.new("L", (bb[2] + 20, bb[3] + 16), 255)
        ImageDraw.Draw(im).text((10, 6), line, font=f, fill=0)
        a = np.array(im).astype(np.float32)
        if i % 3 == 1:
            a = np.array(im.filter(ImageFilter.GaussianBlur(1.2))).astype(np.float32)
        if i % 3 == 2:
            a = a + np.random.normal(0, 40, a.shape)
        if i % 4 == 3:
            a = 255 - a
        Image.fromarray(np.clip(a, 0, 255).astype(np.uint8)).save(P(f"hard{i:02d}.png"))
        open(P(f"hard{i:02d}.gt"), "w", encoding="utf-8").write(line + "\n")

if "sc" in SETS:
    np.random.seed(3)
    f = font("sans", 200)
    base = Image.new("L", (1400, 260), 255)
    ImageDraw.Draw(base).text((20, 10), "Scale 1234 çğış", font=f, fill=0)
    for i, h in enumerate([9, 18, 72, 144, 100, 30, 20, 36, 37, 288, 57, 144]):
        w = max(8, int(1400 * h / 260) + (i % 3))
        im = base.resize((w, h), Image.BILINEAR)
        a = np.array(im).astype(np.int32) + np.random.randint(-20, 20, (h, w))
        Image.fromarray(np.clip(a, 0, 255).astype(np.uint8)).save(P(f"sc{i:02d}.png"))
        open(P(f"sc{i:02d}.gt"), "w", encoding="utf-8").write("Scale 1234 çğış\n")

if "corpus" in SETS:
    os.makedirs(P("corpus"), exist_ok=True)
    cf = ["sans", "serif", "mono", "sans-bold", "georgia", "verdana"]
    random.seed(11)
    np.random.seed(11)
    eng = "the quick brown fox jumps over lazy dog invoice total amount customer number payment due date account balance January 2026 USD 1,250.00 Ltd. (see note) info@example.com #4521 12:45 PM 98.6%".split()
    tur = "fatura toplam tutarı müşteri numarası ödeme tarihi İstanbul Ankara İzmir Çağlayan şirketi vergi dairesi KDV %18 1.234,56 TL sipariş öğrenci ığdır şeker Şubat No: 45/B".split()

    def make(words, lang, n):
        for i in range(n):
            line = " ".join(random.choice(words) for _ in range(random.randint(3, 8)))
            f = font(random.choice(cf), random.choice([16, 20, 24, 32, 40, 56]))
            bb = text_bbox(line, f)
            mx = random.choice([4, 8, 15, 30])
            my = random.choice([3, 6, 12, 20])
            im = Image.new(
                "L", (bb[2] + 2 * mx, bb[3] + 2 * my), random.randint(225, 255)
            )
            ImageDraw.Draw(im).text((mx, my), line, font=f, fill=random.randint(0, 50))
            k = i % 6
            if k == 1:
                im = im.filter(ImageFilter.GaussianBlur(random.uniform(0.6, 1.3)))
            a = np.array(im).astype(np.float32)
            if k == 2:
                a += np.random.normal(0, random.uniform(10, 35), a.shape)
            if k == 3:
                b = io.BytesIO()
                Image.fromarray(np.clip(a, 0, 255).astype(np.uint8)).save(
                    b, "JPEG", quality=random.randint(15, 40)
                )
                a = np.array(Image.open(b)).astype(np.float32)
            if k == 4:
                a = 255 - a
            if k == 5:
                a = a * random.uniform(0.4, 0.7) + random.uniform(40, 90)
            Image.fromarray(np.clip(a, 0, 255).astype(np.uint8)).save(
                P("corpus", f"{lang}{i:03d}.png")
            )
            open(P("corpus", f"{lang}{i:03d}.gt"), "w", encoding="utf-8").write(
                line + "\n"
            )

    make(eng, "eng", args.corpus_n)
    make(tur, "tur", args.corpus_n)

print("generated:", ",".join(sorted(SETS)), "->", OUT)
