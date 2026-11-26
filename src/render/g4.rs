// Derived from libtiff 4.7.2 (https://libtiff.gitlab.io/libtiff/),
// libtiff license: libtiff/tif_fax3.c
//   Copyright (c) 1990-1997 Sam Leffler
//   Copyright (c) 1991-1997 Silicon Graphics, Inc.
//   Copyright (C) 1990, 1995  Frank D. Cringle.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 4.

//! CCITT Group 4 (T.6) encoder: equivalent of libtiff `tif_fax3.c` `Fax3Encode2DRow` + `Fax4PostEncode` (EOFB).
//! Same bytes as Leptonica `pixGenerateG4Data` (the strip data of a single-strip G4 TIFF).
//! Input follows the Leptonica 1 bpp convention (1 = black); in fax encoding 0 = white.
use crate::io::Image;

struct BitWriter {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl BitWriter {
    /// Appends `len` (<= 16) bits MSB first; completed bytes are written (same output as the bit-by-bit loop).
    #[inline]
    fn put(&mut self, code: u32, len: u32) {
        self.acc = (self.acc << len) | (code as u64 & ((1u64 << len) - 1));
        self.n += len;
        while self.n >= 8 {
            self.n -= 8;
            self.out.push((self.acc >> self.n) as u8);
        }
    }
    fn flush(&mut self) {
        if self.n > 0 {
            self.out.push((self.acc << (8 - self.n)) as u8);
            self.acc = 0;
            self.n = 0;
        }
    }
}

/// `putspan`: makeup codes (including the 2560 repeats) + terminating code.
fn put_span(w: &mut BitWriter, mut span: usize, tab: &[(u16, u16, u8); 104]) {
    while span >= 2624 {
        let te = tab[63 + (2560 >> 6)];
        w.put(te.1 as u32, te.2 as u32);
        span -= te.0 as usize;
    }
    if span >= 64 {
        let te = tab[63 + (span >> 6)];
        w.put(te.1 as u32, te.2 as u32);
        span -= te.0 as usize;
    }
    let te = tab[span];
    w.put(te.1 as u32, te.2 as u32);
}

/// `finddiff` on a packed row (pixel `i` = bit `63 - i % 64` of word `i / 64`, zero past the row): first pixel at
/// or after `bs` whose colour is not `color`, `be` if none in `[bs, be)` (`bs` itself if `bs >= be`). Same result
/// as libtiff's `find0span`/`find1span` based `finddiff`, 64 pixels per step.
#[inline]
fn finddiff(row: &[u64], bs: usize, be: usize, color: u8) -> usize {
    if bs >= be {
        return bs;
    }
    let inv = if color != 0 { u64::MAX } else { 0 };
    let mut i = bs;
    loop {
        let w = i / 64;
        let v = (row[w] ^ inv) << (i % 64);
        if v != 0 {
            return (i + v.leading_zeros() as usize).min(be);
        }
        i = (w + 1) * 64;
        if i >= be {
            return be;
        }
    }
}

#[inline]
fn finddiff2(row: &[u64], bs: usize, be: usize, color: u8) -> usize {
    if bs < be {
        finddiff(row, bs, be, color)
    } else {
        be
    }
}

/// Encodes a 1 bpp image with G4 (including the end-of-facsimile-block EOFB and byte padding).
pub fn encode(p: &Image) -> Vec<u8> {
    let bits = p.w;
    let words = bits / 64 + 1;
    let mut w = BitWriter {
        out: Vec::new(),
        acc: 0,
        n: 0,
    };
    let mut refl = vec![0u64; words];
    let mut cur = vec![0u64; words];
    const PASS: (u32, u32) = (1, 4);
    const HORIZ: (u32, u32) = (1, 3);
    const VCODES: [(u32, u32); 7] = [(3, 7), (3, 6), (3, 3), (1, 1), (2, 3), (2, 6), (2, 7)];
    let px = |r: &[u64], i: usize| -> u8 {
        if i < bits {
            ((r[i / 64] >> (63 - i % 64)) & 1) as u8
        } else {
            0
        }
    };
    for y in 0..p.h {
        cur.fill(0);
        // packed MSB-first row (padding bits 0) -> big-endian 64-bit words
        for (k, chunk) in p.row(y).chunks(8).enumerate() {
            let mut b = [0u8; 8];
            b[..chunk.len()].copy_from_slice(chunk);
            cur[k] = u64::from_be_bytes(b);
        }
        let mut a0 = 0usize;
        let mut a1 = if px(&cur, 0) != 0 {
            0
        } else {
            finddiff(&cur, 0, bits, 0)
        };
        let mut b1 = if px(&refl, 0) != 0 {
            0
        } else {
            finddiff(&refl, 0, bits, 0)
        };
        loop {
            let b2 = finddiff2(&refl, b1, bits, px(&refl, b1));
            if b2 >= a1 {
                let d = b1 as i64 - a1 as i64;
                if !(-3..=3).contains(&d) {
                    let a2 = finddiff2(&cur, a1, bits, px(&cur, a1));
                    w.put(HORIZ.0, HORIZ.1);
                    if a0 + a1 == 0 || px(&cur, a0) == 0 {
                        put_span(&mut w, a1 - a0, &WHITE);
                        put_span(&mut w, a2 - a1, &BLACK);
                    } else {
                        put_span(&mut w, a1 - a0, &BLACK);
                        put_span(&mut w, a2 - a1, &WHITE);
                    }
                    a0 = a2;
                } else {
                    let v = VCODES[(d + 3) as usize];
                    w.put(v.0, v.1);
                    a0 = a1;
                }
            } else {
                w.put(PASS.0, PASS.1);
                a0 = b2;
            }
            if a0 >= bits {
                break;
            }
            let c = px(&cur, a0);
            a1 = finddiff(&cur, a0, bits, c);
            b1 = finddiff(&refl, a0, bits, 1 - c);
            b1 = finddiff(&refl, b1, bits, c);
        }
        std::mem::swap(&mut refl, &mut cur);
    }
    // EOFB
    w.put(1, 12);
    w.put(1, 12);
    w.flush();
    w.out
}

// T.4 code tables (run, code, length); same data as io/ccitt.rs.
const WHITE: [(u16, u16, u8); 104] = [
    (0, 53, 8),
    (1, 7, 6),
    (2, 7, 4),
    (3, 8, 4),
    (4, 11, 4),
    (5, 12, 4),
    (6, 14, 4),
    (7, 15, 4),
    (8, 19, 5),
    (9, 20, 5),
    (10, 7, 5),
    (11, 8, 5),
    (12, 8, 6),
    (13, 3, 6),
    (14, 52, 6),
    (15, 53, 6),
    (16, 42, 6),
    (17, 43, 6),
    (18, 39, 7),
    (19, 12, 7),
    (20, 8, 7),
    (21, 23, 7),
    (22, 3, 7),
    (23, 4, 7),
    (24, 40, 7),
    (25, 43, 7),
    (26, 19, 7),
    (27, 36, 7),
    (28, 24, 7),
    (29, 2, 8),
    (30, 3, 8),
    (31, 26, 8),
    (32, 27, 8),
    (33, 18, 8),
    (34, 19, 8),
    (35, 20, 8),
    (36, 21, 8),
    (37, 22, 8),
    (38, 23, 8),
    (39, 40, 8),
    (40, 41, 8),
    (41, 42, 8),
    (42, 43, 8),
    (43, 44, 8),
    (44, 45, 8),
    (45, 4, 8),
    (46, 5, 8),
    (47, 10, 8),
    (48, 11, 8),
    (49, 82, 8),
    (50, 83, 8),
    (51, 84, 8),
    (52, 85, 8),
    (53, 36, 8),
    (54, 37, 8),
    (55, 88, 8),
    (56, 89, 8),
    (57, 90, 8),
    (58, 91, 8),
    (59, 74, 8),
    (60, 75, 8),
    (61, 50, 8),
    (62, 51, 8),
    (63, 52, 8),
    (64, 27, 5),
    (128, 18, 5),
    (192, 23, 6),
    (256, 55, 7),
    (320, 54, 8),
    (384, 55, 8),
    (448, 100, 8),
    (512, 101, 8),
    (576, 104, 8),
    (640, 103, 8),
    (704, 204, 9),
    (768, 205, 9),
    (832, 210, 9),
    (896, 211, 9),
    (960, 212, 9),
    (1024, 213, 9),
    (1088, 214, 9),
    (1152, 215, 9),
    (1216, 216, 9),
    (1280, 217, 9),
    (1344, 218, 9),
    (1408, 219, 9),
    (1472, 152, 9),
    (1536, 153, 9),
    (1600, 154, 9),
    (1664, 24, 6),
    (1728, 155, 9),
    (1792, 8, 11),
    (1856, 12, 11),
    (1920, 13, 11),
    (1984, 18, 12),
    (2048, 19, 12),
    (2112, 20, 12),
    (2176, 21, 12),
    (2240, 22, 12),
    (2304, 23, 12),
    (2368, 28, 12),
    (2432, 29, 12),
    (2496, 30, 12),
    (2560, 31, 12),
];
/// (run, code, length)
const BLACK: [(u16, u16, u8); 104] = [
    (0, 55, 10),
    (1, 2, 3),
    (2, 3, 2),
    (3, 2, 2),
    (4, 3, 3),
    (5, 3, 4),
    (6, 2, 4),
    (7, 3, 5),
    (8, 5, 6),
    (9, 4, 6),
    (10, 4, 7),
    (11, 5, 7),
    (12, 7, 7),
    (13, 4, 8),
    (14, 7, 8),
    (15, 24, 9),
    (16, 23, 10),
    (17, 24, 10),
    (18, 8, 10),
    (19, 103, 11),
    (20, 104, 11),
    (21, 108, 11),
    (22, 55, 11),
    (23, 40, 11),
    (24, 23, 11),
    (25, 24, 11),
    (26, 202, 12),
    (27, 203, 12),
    (28, 204, 12),
    (29, 205, 12),
    (30, 104, 12),
    (31, 105, 12),
    (32, 106, 12),
    (33, 107, 12),
    (34, 210, 12),
    (35, 211, 12),
    (36, 212, 12),
    (37, 213, 12),
    (38, 214, 12),
    (39, 215, 12),
    (40, 108, 12),
    (41, 109, 12),
    (42, 218, 12),
    (43, 219, 12),
    (44, 84, 12),
    (45, 85, 12),
    (46, 86, 12),
    (47, 87, 12),
    (48, 100, 12),
    (49, 101, 12),
    (50, 82, 12),
    (51, 83, 12),
    (52, 36, 12),
    (53, 55, 12),
    (54, 56, 12),
    (55, 39, 12),
    (56, 40, 12),
    (57, 88, 12),
    (58, 89, 12),
    (59, 43, 12),
    (60, 44, 12),
    (61, 90, 12),
    (62, 102, 12),
    (63, 103, 12),
    (64, 15, 10),
    (128, 200, 12),
    (192, 201, 12),
    (256, 91, 12),
    (320, 51, 12),
    (384, 52, 12),
    (448, 53, 12),
    (512, 108, 13),
    (576, 109, 13),
    (640, 74, 13),
    (704, 75, 13),
    (768, 76, 13),
    (832, 77, 13),
    (896, 114, 13),
    (960, 115, 13),
    (1024, 116, 13),
    (1088, 117, 13),
    (1152, 118, 13),
    (1216, 119, 13),
    (1280, 82, 13),
    (1344, 83, 13),
    (1408, 84, 13),
    (1472, 85, 13),
    (1536, 90, 13),
    (1600, 91, 13),
    (1664, 100, 13),
    (1728, 101, 13),
    (1792, 8, 11),
    (1856, 12, 11),
    (1920, 13, 11),
    (1984, 18, 12),
    (2048, 19, 12),
    (2112, 20, 12),
    (2176, 21, 12),
    (2240, 22, 12),
    (2304, 23, 12),
    (2368, 28, 12),
    (2432, 29, 12),
    (2496, 30, 12),
    (2560, 31, 12),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The previous encoder (one byte per pixel, SWAR skips), the reference for the packed-row one.
    mod old {
        use super::super::*;
        /// `finddiff`: first pixel starting at `bs` whose colour is not `color` (or `be` if none).
        fn finddiff_ref(row: &[u8], bs: usize, be: usize, color: u8) -> usize {
            let mut i = bs;
            // SWAR skip over 8 pixels (one pixel per byte): advance if all are `color`
            let pat = u64::from_ne_bytes([color; 8]);
            while i + 8 <= be {
                let v = u64::from_ne_bytes(row[i..i + 8].try_into().expect("8 bytes"));
                if v != pat {
                    break;
                }
                i += 8;
            }
            while i < be && row[i] == color {
                i += 1;
            }
            i
        }

        fn finddiff2_ref(row: &[u8], bs: usize, be: usize, color: u8) -> usize {
            if bs < be {
                finddiff_ref(row, bs, be, color)
            } else {
                be
            }
        }

        /// Encodes a 1 bpp image with G4 (including the end-of-facsimile-block EOFB and byte padding).
        pub(super) fn encode_ref(p: &Image) -> Vec<u8> {
            let bits = p.w;
            let mut w = BitWriter {
                out: Vec::new(),
                acc: 0,
                n: 0,
            };
            let mut refl = vec![0u8; bits + 1];
            let mut cur = vec![0u8; bits + 1];
            const PASS: (u32, u32) = (1, 4);
            const HORIZ: (u32, u32) = (1, 3);
            const VCODES: [(u32, u32); 7] =
                [(3, 7), (3, 6), (3, 3), (1, 1), (2, 3), (2, 6), (2, 7)];
            for y in 0..p.h {
                for (x, c) in cur[..bits].iter_mut().enumerate() {
                    *c = (p.get(x, y) & 1) as u8;
                }
                let px = |r: &[u8], i: usize| if i < bits { r[i] } else { 0 };
                let mut a0 = 0usize;
                let mut a1 = if px(&cur, 0) != 0 {
                    0
                } else {
                    finddiff_ref(&cur, 0, bits, 0)
                };
                let mut b1 = if px(&refl, 0) != 0 {
                    0
                } else {
                    finddiff_ref(&refl, 0, bits, 0)
                };
                loop {
                    let b2 = finddiff2_ref(&refl, b1, bits, px(&refl, b1));
                    if b2 >= a1 {
                        let d = b1 as i64 - a1 as i64;
                        if !(-3..=3).contains(&d) {
                            let a2 = finddiff2_ref(&cur, a1, bits, px(&cur, a1));
                            w.put(HORIZ.0, HORIZ.1);
                            if a0 + a1 == 0 || px(&cur, a0) == 0 {
                                put_span(&mut w, a1 - a0, &WHITE);
                                put_span(&mut w, a2 - a1, &BLACK);
                            } else {
                                put_span(&mut w, a1 - a0, &BLACK);
                                put_span(&mut w, a2 - a1, &WHITE);
                            }
                            a0 = a2;
                        } else {
                            let v = VCODES[(d + 3) as usize];
                            w.put(v.0, v.1);
                            a0 = a1;
                        }
                    } else {
                        w.put(PASS.0, PASS.1);
                        a0 = b2;
                    }
                    if a0 >= bits {
                        break;
                    }
                    let c = px(&cur, a0);
                    a1 = finddiff_ref(&cur, a0, bits, c);
                    b1 = finddiff_ref(&refl, a0, bits, 1 - c);
                    b1 = finddiff_ref(&refl, b1, bits, c);
                }
                std::mem::swap(&mut refl, &mut cur);
            }
            // EOFB
            w.put(1, 12);
            w.put(1, 12);
            w.flush();
            w.out
        }
    }

    /// Byte-identical to the previous encoder on random structured images and on the 1 bpp reference corpus.
    #[test]
    fn matches_previous_encoder() {
        let mut st = 0x1357_9bdf_2468_ace0u64;
        let mut rnd = move |n: u64| {
            st ^= st << 13;
            st ^= st >> 7;
            st ^= st << 17;
            st % n
        };
        let mut imgs = Vec::new();
        for case in 0..300 {
            let (w, h) = (1 + rnd(400) as usize, 1 + rnd(30) as usize);
            let mut img = Image::new(w, h, 1);
            let dens = rnd(100);
            for y in 0..h {
                for x in 0..w {
                    let v = if rnd(100) < dens / 3 {
                        rnd(2)
                    } else if y > 0 && case % 3 != 0 {
                        img.get(x, y - 1) as u64
                    } else {
                        (x / (1 + case % 23)) as u64 & 1
                    };
                    img.set(x, y, v as u32);
                }
            }
            imgs.push(img);
        }
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .map(|a| a.join("ref/io"))
            .find(|p| p.join("files").is_dir());
        if let Some(dir) = dir {
            for e in std::fs::read_dir(dir.join("files"))
                .into_iter()
                .flatten()
                .flatten()
            {
                if let Ok(v) = crate::io::read_images(e.path()) {
                    imgs.extend(v.into_iter().filter(|i| i.depth == 1));
                }
            }
        }
        for (k, img) in imgs.iter().enumerate() {
            assert_eq!(
                encode(img),
                old::encode_ref(img),
                "image {k} ({}x{})",
                img.w,
                img.h
            );
        }
    }

    /// `TESSEROXIDE_G4_BENCH=<1 bpp image> cargo test --release g4_bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn g4_bench() {
        let Ok(p) = std::env::var("TESSEROXIDE_G4_BENCH") else {
            return;
        };
        let img = crate::io::read_images(p).unwrap().remove(0);
        for (name, f) in [
            ("new", encode as fn(&Image) -> Vec<u8>),
            ("old", old::encode_ref),
        ] {
            let t = std::time::Instant::now();
            let n = f(&img).len();
            eprintln!(
                "G4 encode {name} {}x{}: {n} bytes, {:.2} ms",
                img.w,
                img.h,
                t.elapsed().as_secs_f64() * 1e3
            );
        }
    }
}
