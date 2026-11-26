//! Previous CCITT fax decoder, kept as a test reference for valid streams (the production decoder is the
//! libtiff port in `ccitt.rs`; this one rejects corrupt streams where libtiff recovers). Modified Huffman
//! (TIFF compression 2 / 32771), Group 3 1D/2D and Group 4; the output is 1 bpp packed lines, black = 1.
#![allow(dead_code)]
use super::err;
use crate::error::Result;

/// Encoding type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    /// TIFF 2 (byte-aligned lines) or 32771 (16-bit aligned), no EOL
    Rle { word_align: bool },
    /// TIFF 3: `two_d` = T4Options bit 0
    G3 { two_d: bool },
    /// TIFF 4
    G4,
}

struct Table {
    /// 13-bit lookup -> (run + 1) << 4 | length ; 0 = invalid
    lut: Vec<u32>,
}

impl Table {
    fn new(codes: &[(u16, u16, u8)]) -> Table {
        let mut lut = vec![0u32; 1 << 13];
        for &(run, code, len) in codes {
            let base = (code as usize) << (13 - len as usize);
            for k in 0..1usize << (13 - len as usize) {
                lut[base + k] = ((run as u32 + 1) << 4) | len as u32;
            }
        }
        Table { lut }
    }
}

struct Bits<'a> {
    d: &'a [u8],
    /// bit position
    p: usize,
}

impl Bits<'_> {
    #[inline]
    fn peek(&self, n: usize) -> u32 {
        let mut v = 0u32;
        for k in 0..n {
            let q = self.p + k;
            let b = if q / 8 < self.d.len() {
                (self.d[q / 8] >> (7 - q % 8)) & 1
            } else {
                0
            };
            v = (v << 1) | b as u32;
        }
        v
    }
    fn left(&self) -> isize {
        (self.d.len() * 8) as isize - self.p as isize
    }
    fn skip(&mut self, n: usize) {
        self.p += n;
    }
}

enum Run {
    Len(usize),
    Eol,
}

/// A single colour run (makeup codes + terminating code).
fn read_run(b: &mut Bits, t: &Table) -> Result<Run> {
    let mut total = 0usize;
    loop {
        if b.left() <= 0 {
            return err("ccitt", "unexpected end of data");
        }
        if b.peek(12) == 1 {
            b.skip(12);
            return Ok(Run::Eol);
        }
        let e = t.lut[b.peek(13) as usize];
        if e == 0 {
            return err("ccitt", "invalid run code");
        }
        b.skip((e & 15) as usize);
        let run = (e >> 4) as usize - 1;
        total += run;
        if run < 64 {
            return Ok(Run::Len(total));
        }
    }
}

/// Canonicalizes the list of change points (equal consecutive pairs cancel out) and clamps it.
fn canon(ch: &mut Vec<usize>, w: usize) {
    let mut out: Vec<usize> = Vec::with_capacity(ch.len());
    for &c in ch.iter() {
        let c = c.min(w);
        if out.last() == Some(&c) {
            out.pop();
        } else {
            out.push(c);
        }
    }
    *ch = out;
}

/// Writes black runs (`ch` pairs: [start, end)) into an MSB-first bit line. Per run, partial
/// edge bytes are filled with a mask and the ones in between with 0xFF (identical bits to a pixel-by-pixel loop).
fn fill_row(ch: &[usize], w: usize, out: &mut [u8]) {
    out.fill(0);
    for pair in ch.chunks(2) {
        let (s, e) = (pair[0], if pair.len() > 1 { pair[1] } else { w });
        let e = e.min(w);
        if s >= e {
            continue;
        }
        let (bs, be) = (s / 8, (e - 1) / 8);
        // bits [a, b] within the byte (0 = MSB)
        let mask = |a: usize, b: usize| (0xffu8 >> a) & (0xffu8 << (7 - b));
        if bs == be {
            out[bs] |= mask(s % 8, (e - 1) % 8);
        } else {
            out[bs] |= mask(s % 8, 7);
            out[bs + 1..be].fill(0xff);
            out[be] |= mask(0, (e - 1) % 8);
        }
    }
}

#[cfg(test)]
fn fill_row_ref(ch: &[usize], w: usize, out: &mut [u8]) {
    out.fill(0);
    for pair in ch.chunks(2) {
        let (s, e) = (pair[0], if pair.len() > 1 { pair[1] } else { w });
        for x in s..e.min(w) {
            out[x / 8] |= 0x80 >> (x % 8);
        }
    }
}

fn decode_1d(b: &mut Bits, w: usize, wt: &Table, bt: &Table, ch: &mut Vec<usize>) -> Result<bool> {
    ch.clear();
    let mut a0 = 0usize;
    let mut black = false;
    while a0 < w {
        match read_run(b, if black { bt } else { wt })? {
            Run::Eol => {
                canon(ch, w);
                ch.retain(|&c| c < w);
                return Ok(true);
            }
            Run::Len(r) => {
                a0 += r;
                ch.push(a0);
                black = !black;
            }
        }
    }
    // the end of the last run (>= w) is not a change
    canon(ch, w);
    ch.retain(|&c| c < w);
    Ok(false)
}

/// 2D line; `refl` is the reference line's change points. If EOL is seen, `Ok(true)`.
fn decode_2d(
    b: &mut Bits,
    w: usize,
    wt: &Table,
    bt: &Table,
    refl: &[usize],
    ch: &mut Vec<usize>,
) -> Result<bool> {
    ch.clear();
    let mut a0: isize = -1;
    let mut black = false;
    // b1: the first reference change to the right of a0 whose colour is the opposite of a0's
    let find_b = |a0: isize, black: bool| -> (usize, usize) {
        let start = if a0 < 0 { 0 } else { a0 as usize + 1 };
        let mut i = refl.partition_point(|&c| c < start);
        // even index: white->black transition; while white an even, while black an odd index is searched
        if (i % 2 == 1) != black {
            i += 1;
        }
        let b1 = refl.get(i).copied().unwrap_or(w);
        let b2 = refl.get(i + 1).copied().unwrap_or(w);
        (b1, b2)
    };
    while a0 < w as isize {
        if b.left() <= 0 {
            return err("ccitt", "unexpected end of data");
        }
        let p = b.peek(12);
        let (b1, b2) = find_b(a0, black);
        let pos0 = a0.max(0) as usize;
        if p >> 11 == 1 {
            // V0
            b.skip(1);
            ch.push(b1);
            a0 = b1 as isize;
            black = !black;
        } else if p >> 9 == 0b011 || p >> 9 == 0b010 {
            b.skip(3);
            let a1 = if p >> 9 == 0b011 {
                b1 + 1
            } else {
                b1.wrapping_sub(1)
            };
            if a1 > w || (a1 as isize) < a0 {
                return err("ccitt", "invalid vertical code");
            }
            ch.push(a1);
            a0 = a1 as isize;
            black = !black;
        } else if p >> 9 == 0b001 {
            b.skip(3);
            let (t1, t2) = if black { (bt, wt) } else { (wt, bt) };
            let Run::Len(r1) = read_run(b, t1)? else {
                return err("ccitt", "EOL in horizontal mode");
            };
            let Run::Len(r2) = read_run(b, t2)? else {
                return err("ccitt", "EOL in horizontal mode");
            };
            let a1 = pos0 + r1;
            let a2 = a1 + r2;
            ch.push(a1);
            ch.push(a2);
            a0 = a2 as isize;
        } else if p >> 8 == 0b0001 {
            b.skip(4);
            a0 = b2 as isize;
        } else if p >> 6 == 0b000011 || p >> 6 == 0b000010 {
            b.skip(6);
            let a1 = if p >> 6 == 0b000011 {
                b1 + 2
            } else {
                b1.wrapping_sub(2)
            };
            if a1 > w || (a1 as isize) < a0 {
                return err("ccitt", "invalid vertical code");
            }
            ch.push(a1);
            a0 = a1 as isize;
            black = !black;
        } else if p >> 5 == 0b0000011 || p >> 5 == 0b0000010 {
            b.skip(7);
            let a1 = if p >> 5 == 0b0000011 {
                b1 + 3
            } else {
                b1.wrapping_sub(3)
            };
            if a1 > w || (a1 as isize) < a0 {
                return err("ccitt", "invalid vertical code");
            }
            ch.push(a1);
            a0 = a1 as isize;
            black = !black;
        } else if p == 1 {
            b.skip(12);
            canon(ch, w);
            ch.retain(|&c| c < w);
            return Ok(true);
        } else {
            return err("ccitt", "unsupported 2D code (uncompressed mode?)");
        }
    }
    canon(ch, w);
    ch.retain(|&c| c < w);
    Ok(false)
}

/// Decodes one strip: `rows` lines, each line `ceil(w/8)` bytes.
pub(super) fn decode(data: &[u8], w: usize, rows: usize, mode: Mode) -> Result<Vec<u8>> {
    let wt = Table::new(&WHITE);
    let bt = Table::new(&BLACK);
    let bpl = w.div_ceil(8);
    let mut out = vec![0u8; bpl * rows];
    let mut b = Bits { d: data, p: 0 };
    let mut refl: Vec<usize> = Vec::new();
    let mut ch: Vec<usize> = Vec::new();
    for y in 0..rows {
        match mode {
            Mode::Rle { word_align } => {
                decode_1d(&mut b, w, &wt, &bt, &mut ch)?;
                let a = if word_align { 16 } else { 8 };
                b.p = b.p.div_ceil(a) * a;
            }
            Mode::G3 { two_d } => {
                // SYNC_EOL: at least 11 zeros followed by 1 (preceded by fill zeros)
                loop {
                    if b.left() < 12 {
                        return err("ccitt", "EOL not found");
                    }
                    if b.peek(11) == 0 {
                        break;
                    }
                    b.skip(1);
                }
                while b.peek(1) == 0 {
                    if b.left() <= 0 {
                        return err("ccitt", "EOL not found");
                    }
                    b.skip(1);
                }
                b.skip(1);
                let is1d = if two_d {
                    let t = b.peek(1);
                    b.skip(1);
                    t == 1
                } else {
                    true
                };
                let eol = if is1d {
                    decode_1d(&mut b, w, &wt, &bt, &mut ch)?
                } else {
                    decode_2d(&mut b, w, &wt, &bt, &refl, &mut ch)?
                };
                if eol {
                    // EOL within the line: the rest is white; the EOL is consumed, the next line starts without seeking an EOL
                    b.p -= 12;
                }
            }
            Mode::G4 => {
                let eol = decode_2d(&mut b, w, &wt, &bt, &refl, &mut ch)?;
                if eol {
                    // EOFB: the remaining lines are white
                    fill_row(&ch, w, &mut out[y * bpl..(y + 1) * bpl]);
                    return Ok(out);
                }
            }
        }
        fill_row(&ch, w, &mut out[y * bpl..(y + 1) * bpl]);
        std::mem::swap(&mut refl, &mut ch);
    }
    Ok(out)
}

/// (run, code, length)
pub(super) const WHITE: [(u16, u16, u8); 104] = [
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
pub(super) const BLACK: [(u16, u16, u8); 104] = [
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
mod fill_tests {
    #[test]
    fn fill_row_matches_pixel_loop() {
        let mut st = 0x2545_f491u64;
        let mut rnd = move |n: usize| {
            st ^= st << 13;
            st ^= st >> 7;
            st ^= st << 17;
            (st % n as u64) as usize
        };
        for w in 1..80 {
            for _ in 0..200 {
                // increasing transitions (some exceed w, equal ones, an odd number of elements)
                let mut ch = vec![];
                let mut x = 0;
                while ch.len() < 12 && x <= w + 3 {
                    x += rnd(9);
                    ch.push(x);
                }
                if rnd(2) == 0 {
                    ch.pop();
                }
                let n = w.div_ceil(8);
                let (mut a, mut b) = (vec![0x5au8; n], vec![0xa5u8; n]);
                super::fill_row(&ch, w, &mut a);
                super::fill_row_ref(&ch, w, &mut b);
                assert_eq!(a, b, "w={w} ch={ch:?}");
            }
        }
    }
}
