"""Generates a synthetic full page (page.png) + single lines (line00..19.png). Deterministic (seed=1).

Usage: python3 harness/gen.py [output_dir]   (default: .)
"""

import os
import random
import sys

from PIL import Image, ImageDraw

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from fonts import font  # noqa: E402

out = sys.argv[1] if len(sys.argv) > 1 else "."
os.makedirs(out, exist_ok=True)
random.seed(1)
words = """the quick brown fox jumps over lazy dog invoice total amount customer number
payment due date account balance reference order shipping address company limited
performance analysis network memory latency throughput recognition character engine
quality measurement benchmark processing document scanned page paragraph section""".split()
fpage = font("serif", 34)
# full page A4 300dpi
W, H = 2480, 3508
img = Image.new("L", (W, H), 255)
d = ImageDraw.Draw(img)
gt = []
y = 200
while y < H - 250:
    line = " ".join(random.choice(words) for _ in range(random.randint(8, 11)))
    d.text((200, y), line, font=fpage, fill=0)
    gt.append(line)
    y += 60
img.save(os.path.join(out, "page.png"))
open(os.path.join(out, "page.gt"), "w").write("\n".join(gt) + "\n")
# single lines
f = font("sans", 28)
for i in range(20):
    line = " ".join(random.choice(words) for _ in range(random.randint(4, 7)))
    bb = d.textbbox((0, 0), line, font=f)
    im = Image.new("L", (bb[2] + 20, bb[3] + 16), 255)
    ImageDraw.Draw(im).text((10, 6), line, font=f, fill=0)
    im.save(os.path.join(out, f"line{i:02d}.png"))
    open(os.path.join(out, f"line{i:02d}.gt"), "w").write(line + "\n")
print(len(gt), "lines on page, 20 single lines ->", out)
