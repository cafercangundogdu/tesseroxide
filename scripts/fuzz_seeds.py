#!/usr/bin/env python3
"""Generate cargo-fuzz seed corpora (roadmap 1.6).

Usage: fuzz_seeds.py <ref_dir> <corpus_root>
  <corpus>/traineddata : small (<=64 KB) test models from ref/layers/models
  <corpus>/png         : tests/data PNGs (downscaled) + palette/1-2-4-16 bit/gray+alpha/RGBA variants
  <corpus>/line        : real line samples in [w-1, h, flags, pixels] format
  <corpus>/dawg        : eng fast's punc/number/word dawgs (with a 5-byte header; word dawg truncated)
  <corpus>/unicharset  : eng/tur lstm-unicharset + a small hand-written sample
  <corpus>/userdicts   : word + pattern lists
"""

import glob
import io
import os
import subprocess
import sys
import tempfile

from PIL import Image

ref, out = sys.argv[1], sys.argv[2]
here = os.path.dirname(os.path.abspath(__file__))
repo = os.path.dirname(here)


def put(target, name, data):
    d = os.path.join(out, target)
    os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, name), "wb") as f:
        f.write(data)


# traineddata
for m in sorted(glob.glob(os.path.join(ref, "layers", "models", "*.traineddata"))):
    if os.path.getsize(m) <= 65536:
        put("traineddata", os.path.basename(m), open(m, "rb").read())

# png
srcs = sorted(glob.glob(os.path.join(repo, "tests", "data", "*.png")))[:8]
for i, p in enumerate(srcs):
    im = Image.open(p)
    im.thumbnail((160, 40))
    for mode in ("L", "RGB", "RGBA", "P", "1", "LA"):
        b = io.BytesIO()
        im.convert(mode).save(b, "PNG")
        put("png", f"{i}_{mode}.png", b.getvalue())
    b = io.BytesIO()
    im.convert("I;16").save(b, "PNG")
    put("png", f"{i}_16.png", b.getvalue())
    b = io.BytesIO()
    im.convert("L").save(b, "PNG", bits=2)
    put("png", f"{i}_2bit.png", b.getvalue())
    b = io.BytesIO()
    im.convert("P", palette=Image.ADAPTIVE, colors=16).save(
        b, "PNG", bits=4, transparency=0
    )
    put("png", f"{i}_p4trns.png", b.getvalue())

# line
for i, p in enumerate(srcs):
    im = Image.open(p).convert("L")
    im.thumbnail((256, 96))
    w, h = im.size
    put("line", f"{i}.bin", bytes([w - 1, h, i % 32]) + im.tobytes())

# dawg + unicharset
eng = os.path.join(ref, "tessdata", "fast", "eng.traineddata")
tur = os.path.join(ref, "tessdata", "fast", "tur.traineddata")
with tempfile.TemporaryDirectory() as t:
    for lang, m in (("eng", eng), ("tur", tur)):
        if not os.path.exists(m):
            continue
        pre = os.path.join(t, lang)
        subprocess.run(
            ["combine_tessdata", "-u", m, pre],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        for comp, ty in (
            ("lstm-punc-dawg", 0),
            ("lstm-number-dawg", 2),
            ("lstm-word-dawg", 1),
        ):
            p = f"{pre}.{comp}"
            if os.path.exists(p):
                data = open(p, "rb").read()
                if len(data) > 65536:
                    data = data[:65536]
                put("dawg", f"{lang}_{comp}", bytes([ty, 1, 2, 3, 4]) + data)
        p = f"{pre}.lstm-unicharset"
        if os.path.exists(p):
            put("unicharset", f"{lang}.unicharset", open(p, "rb").read())
put(
    "unicharset",
    "tiny",
    b"4\nNULL 0 Common 0\nJoined 7 0,255,0,255,0,0,0,0,0,0 Latin 1 0 1 Joined\n"
    b"a 3 0,255,0,255,0,0,0,0,0,0 Latin 2 0 2 a\nb 3 Latin 3 0 3 b\nab",
)
put(
    "userdicts",
    "basic",
    "tesseroxide\nİstanbul\nçağ\n\0\\d\\d/\\d\\d\n\\A\\a\\*\n\\\\x\n".encode(),
)
put("userdicts", "words", b"hello\nworld\nfoo-bar\n")
put("userdicts", "patterns", b"\0\\n\\n\\n\n\\c\\p\\*\n")
print("ok", out)
