#!/usr/bin/env python3
"""Synthetic JPEG fixtures for the truncated-JPEG test in src/io/jpeg_lj.rs.

Writes a deterministic, photo-like 320x240 RGB image (smooth gradients, multi-octave value noise, soft
shapes and per-pixel noise; Python standard library only) and encodes it with libjpeg-turbo's `cjpeg`:

    synthetic_420.jpg       cjpeg -quality 85 -sample 2x2
    synthetic_420_rst.jpg   cjpeg -quality 85 -sample 2x2 -restart 3B

With --tesseract PATH it also prints the expected (truncation point -> Leptonica "read error at scanline N;
nwarn = M") tables for the test: every truncated prefix is written to a temporary file and read by the
Tesseract CLI; `None` means that stderr has no such line. Truncation points: 700 + 613 k, the 4096-byte
`jpeg_stdio_src` chunk boundaries 4095/4096/4097, 8192, 12288, 16384, and the last bytes of the file
(len - 9, -6, -3, -2, -1, len).

Usage: scripts/gen_jpeg_fixtures.py OUT_DIR [--cjpeg cjpeg] [--tesseract tesseract]
"""

import argparse
import math
import os
import re
import subprocess
import sys
import tempfile

W, H = 320, 240


class Lcg:
    """Deterministic 64-bit LCG (Knuth MMIX constants)."""

    def __init__(self, seed):
        self.s = seed & 0xFFFFFFFFFFFFFFFF

    def next(self):
        self.s = (
            self.s * 6364136223846793005 + 1442695040888963407
        ) & 0xFFFFFFFFFFFFFFFF
        return self.s >> 33

    def unit(self):
        return self.next() / float(1 << 31)


def lattice(seed, gw, gh):
    r = Lcg(seed)
    return [[r.unit() for _ in range(gw + 2)] for _ in range(gh + 2)]


def value_noise(grid, x, y, cell):
    gx, gy = x / cell, y / cell
    ix, iy = int(gx), int(gy)
    fx, fy = gx - ix, gy - iy
    fx, fy = fx * fx * (3 - 2 * fx), fy * fy * (3 - 2 * fy)
    a = grid[iy][ix] * (1 - fx) + grid[iy][ix + 1] * fx
    b = grid[iy + 1][ix] * (1 - fx) + grid[iy + 1][ix + 1] * fx
    return a * (1 - fy) + b * fy


def image():
    octaves = [
        (cell, lattice(17 + i, W // cell + 1, H // cell + 1))
        for i, cell in enumerate((64, 24, 9, 4))
    ]
    rng = Lcg(2024)
    shapes = []
    for _ in range(14):
        shapes.append(
            (
                rng.unit() * W,
                rng.unit() * H,
                8 + rng.unit() * 50,
                [int(rng.unit() * 255) for _ in range(3)],
                rng.unit() < 0.5,
            )
        )
    pix = bytearray()
    noise = Lcg(99)
    for y in range(H):
        for x in range(W):
            n = sum(
                value_noise(g, x, y, c) * (0.55**i) for i, (c, g) in enumerate(octaves)
            )
            r = 90 + 80 * math.sin(x / 41.0) + 60 * n
            g = 70 + 0.35 * y + 70 * n + 25 * math.cos((x + y) / 23.0)
            b = 60 + 0.3 * x + 50 * n
            for cx, cy, rad, col, square in shapes:
                if square:
                    d = max(abs(x - cx), abs(y - cy)) - rad
                else:
                    d = math.hypot(x - cx, y - cy) - rad
                a = min(1.0, max(0.0, 0.5 - d / 3.0))  # soft edge
                if a > 0:
                    t = 0.8 * a
                    r, g, b = (
                        r * (1 - t) + col[0] * t,
                        g * (1 - t) + col[1] * t,
                        b * (1 - t) + col[2] * t,
                    )
            j = (noise.unit() - 0.5) * 22
            pix += bytes(
                max(0, min(255, int(v + j + (noise.unit() - 0.5) * 6)))
                for v in (r, g, b)
            )
    return b"P6\n%d %d\n255\n" % (W, H) + bytes(pix)


def points(n):
    p = list(range(700, n - 9, 613)) + [
        q for q in (4095, 4096, 4097, 8192, 12288, 16384) if q < n - 9
    ]
    return sorted(set(p)) + [n - 9, n - 6, n - 3, n - 2, n - 1, n]


def expected(tess, data):
    out = []
    with tempfile.TemporaryDirectory() as td:
        f = os.path.join(td, "t.jpg")
        for off in points(len(data)):
            with open(f, "wb") as fh:
                fh.write(data[:off])
            env = dict(os.environ, OMP_THREAD_LIMIT="1")
            r = subprocess.run(
                [tess, f, "stdout"], capture_output=True, text=True, env=env
            )
            m = re.search(r"read error at scanline (\d+); nwarn = (\d+)", r.stderr)
            out.append((off, (int(m.group(1)), int(m.group(2))) if m else None))
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--cjpeg", default="cjpeg")
    ap.add_argument("--tesseract")
    a = ap.parse_args()
    os.makedirs(a.out, exist_ok=True)
    ppm = image()
    for name, extra in (
        ("synthetic_420.jpg", []),
        ("synthetic_420_rst.jpg", ["-restart", "3B"]),
    ):
        jpg = subprocess.run(
            [a.cjpeg, "-quality", "85", "-sample", "2x2"] + extra,
            input=ppm,
            capture_output=True,
            check=True,
        ).stdout
        path = os.path.join(a.out, name)
        with open(path, "wb") as fh:
            fh.write(jpg)
        print(f"{path}: {len(jpg)} bytes", file=sys.stderr)
        if a.tesseract:
            print(f"// {name}")
            for off, w in expected(a.tesseract, jpg):
                print(f"({off}, {'None' if w is None else f'Some(({w[0]}, {w[1]}))'}),")


if __name__ == "__main__":
    main()
