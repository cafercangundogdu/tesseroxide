// Derived from Leptonica 1.87.0 (https://github.com/DanBloomberg/leptonica),
// BSD-2-Clause: src/jpegio.c
//   Copyright (C) 2001 Leptonica.  All rights reserved.
// Derived from libjpeg-turbo 3.2.0 (https://github.com/libjpeg-turbo/libjpeg-turbo),
// IJG License: src/jdhuff.c, src/jdmarker.c, src/jdatasrc.c
//   Copyright (C) 1991-1997, Thomas G. Lane.
//   Copyright (C) 1999, Ken Murchison.
//   Copyright (C) 2009-2011, 2016, 2018-2019, 2022, D. R. Commander.
//   Copyright (C) 2018, Matthias Räncker.
//   Copyright (C) 1991-1998, Thomas G. Lane.
//   Copyright (C) 2012, 2015, 2022, 2024, 2026, D. R. Commander.
//   Copyright (C) 1994-1996, Thomas G. Lane.
//   Copyright (C) 2013, 2016, 2022, D. R. Commander.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, sections 2 and 3.

//! Imitation of the line where Leptonica `pixReadStreamJpeg` stops on truncated/corrupt entropy data.
//!
//! After every `jpeg_read_scanlines(1 row)` call Leptonica (hint 0) looks at the libjpeg warning count
//! and, if it is nonzero, writes `"read error at scanline %d; nwarn = %d"` and discards the image. The line number
//! depends on which iMCU row libjpeg-turbo (3.2.0, 64 bit) was decoding when the warning occurred:
//!
//! - In multi-scan (progressive, or the first scan not containing all components) files all input is
//!   read inside `jpeg_start_decompress`: line 0; warnings = end of file (JWRN_JPEG_EOF) + scan that ran
//!   out of data (JWRN_HIT_MARKER).
//! - In a single-scan sequential file, iMCU row R is decoded while output row `R·8·vmax` is requested (with
//!   context rows — h2v2/h1v2 "fancy" upsampling — the last row group of the previous iMCU, `R·8·vmax − vmax`).
//!   Which MCU the warning occurs in depends on libjpeg-turbo's bit buffer read-ahead
//!   (`jpeg_fill_bit_buffer` fills up to 57 bits; `jpeg_stdio_src` reads the file in 4096-byte chunks;
//!   if a chunk holds more than `512 · blocks_in_MCU` bytes, `decode_mcu_fast` fills 6 bytes at a time).
//!   Therefore reading is imitated bit-exactly here: byte consumption, fast/slow path selection, RST handling
//!   (`process_restart`, `next_marker`, `jpeg_resync_to_restart`) and warning counting.
use super::{HuffTable, State};

/// libjpeg-turbo `jdatasrc.c` INPUT_BUF_SIZE
const INPUT_BUF: usize = 4096;
/// `jdhuff.c` BUFSIZE (DCTSIZE2 * 8)
const FAST_BUF: usize = 64 * 8;
/// 64 bit `bit_buf_type`: MIN_GET_BITS = BIT_BUF_SIZE - 7
const MIN_GET_BITS: i32 = 57;
const LOOKAHEAD: u32 = 8;

/// `jpeg_stdio_src` + file: at the end (on the first and every refill) JWRN_JPEG_EOF and a fake `FF D9`.
struct Src<'a> {
    d: &'a [u8],
    pos: usize,
    /// byte position remaining in the fake EOI buffer (None: file data)
    fake: Option<usize>,
}

impl Src<'_> {
    fn bytes_in_buffer(&self) -> usize {
        match self.fake {
            Some(i) => 2 - i,
            None => {
                let end = self.pos.div_ceil(INPUT_BUF) * INPUT_BUF;
                end.min(self.d.len()) - self.pos
            }
        }
    }

    /// One byte (calls `fill_input_buffer` if needed)
    fn byte(&mut self, warn: &mut u32) -> u8 {
        if let Some(i) = self.fake {
            if i < 2 {
                self.fake = Some(i + 1);
                return [0xff, 0xd9][i];
            }
            // the fake buffer is exhausted too: refill -> end of file again
            *warn += 1;
            self.fake = Some(1);
            return 0xff;
        }
        if self.pos < self.d.len() {
            self.pos += 1;
            return self.d[self.pos - 1];
        }
        *warn += 1;
        self.fake = Some(1);
        0xff
    }
}

/// libjpeg-turbo derived Huffman table (8-bit lookahead)
struct Tbl<'a> {
    t: &'a HuffTable,
    lookup: [u16; 256],
}

impl<'a> Tbl<'a> {
    fn new(t: &'a HuffTable) -> Self {
        // from our 9-bit table: codes with length <= 8 are determined by the first 8 bits; the rest are (9 << 8)
        let lookup = std::array::from_fn(|i| {
            let e = t.look[i << 1];
            if e != 0 && (e >> 8) <= 8 { e } else { 9 << 8 }
        });
        Tbl { t, lookup }
    }
}

struct Sim<'a> {
    src: Src<'a>,
    get_buffer: u64,
    bits_left: i32,
    unread_marker: u8,
    insufficient: bool,
    warn: u32,
    discarded: usize,
    next_rst: u8,
}

impl Sim<'_> {
    /// `jpeg_fill_bit_buffer`
    fn fill(&mut self, nbits: i32) {
        if self.unread_marker == 0 {
            while self.bits_left < MIN_GET_BITS {
                let mut c = self.src.byte(&mut self.warn);
                if c == 0xff {
                    loop {
                        c = self.src.byte(&mut self.warn);
                        if c != 0xff {
                            break;
                        }
                    }
                    if c == 0 {
                        c = 0xff;
                    } else {
                        self.unread_marker = c;
                        return self.no_more_bytes(nbits);
                    }
                }
                self.get_buffer = (self.get_buffer << 8) | c as u64;
                self.bits_left += 8;
            }
        } else {
            self.no_more_bytes(nbits);
        }
    }

    fn no_more_bytes(&mut self, nbits: i32) {
        if nbits > self.bits_left {
            if !self.insufficient {
                self.warn += 1; // JWRN_HIT_MARKER
                self.insufficient = true;
            }
            self.get_buffer <<= MIN_GET_BITS - self.bits_left;
            self.bits_left = MIN_GET_BITS;
        }
    }

    #[inline]
    fn check(&mut self, n: i32) {
        if self.bits_left < n {
            self.fill(n);
        }
    }

    #[inline]
    fn get_bits(&mut self, n: i32) -> u32 {
        self.bits_left -= n;
        ((self.get_buffer >> self.bits_left) & ((1u64 << n) - 1)) as u32
    }

    /// `jpeg_huff_decode`
    fn huff_slow(&mut self, h: &Tbl, min_bits: i32) -> u32 {
        let mut l = min_bits;
        self.check(l);
        let mut code = self.get_bits(l) as i32;
        while l <= 16 && code > h.t.maxcode[l as usize] {
            code <<= 1;
            self.check(1);
            code |= self.get_bits(1) as i32;
            l += 1;
        }
        if l > 16 {
            self.warn += 1; // JWRN_HUFF_BAD_CODE
            return 0;
        }
        h.t.huffval
            .get((code + h.t.valoffset[l as usize]) as usize & 0xff)
            .copied()
            .unwrap_or(0) as u32
    }

    /// `HUFF_DECODE` (slow path)
    fn huff(&mut self, h: &Tbl) -> u32 {
        if self.bits_left < LOOKAHEAD as i32 {
            self.fill(0);
            if self.bits_left < LOOKAHEAD as i32 {
                return self.huff_slow(h, 1);
            }
        }
        let look = ((self.get_buffer >> (self.bits_left - LOOKAHEAD as i32)) & 0xff) as usize;
        let e = h.lookup[look];
        let nb = (e >> 8) as i32;
        if nb <= LOOKAHEAD as i32 {
            self.bits_left -= nb;
            (e & 0xff) as u32
        } else {
            self.huff_slow(h, nb)
        }
    }

    /// `decode_mcu_slow`
    fn mcu_slow(&mut self, blocks: &[(&Tbl, &Tbl)]) {
        for &(dc, ac) in blocks {
            let s = self.huff(dc) as i32;
            if s != 0 {
                self.check(s);
                self.get_bits(s);
            }
            let mut k = 1;
            while k < 64 {
                let rs = self.huff(ac) as i32;
                let (r, s) = (rs >> 4, rs & 15);
                if s != 0 {
                    k += r;
                    self.check(s);
                    self.get_bits(s);
                } else {
                    if r != 15 {
                        break;
                    }
                    k += 15;
                }
                k += 1;
            }
        }
    }

    /// `decode_mcu_fast`: on success the state is committed; if a marker is encountered, `false` (state is
    /// unchanged, the caller re-decodes with the slow path).
    fn mcu_fast(&mut self, blocks: &[(&Tbl, &Tbl)]) -> bool {
        let d = self.src.d;
        let mut buf = self.src.pos;
        let mut gb = self.get_buffer;
        let mut bl = self.bits_left;
        let mut marker = 0u8;
        let fill = |gb: &mut u64, bl: &mut i32, buf: &mut usize, marker: &mut u8| {
            if *bl <= 16 {
                for _ in 0..6 {
                    let c0 = d[*buf];
                    *buf += 1;
                    let c1 = d.get(*buf).copied().unwrap_or(0);
                    *gb = (*gb << 8) | c0 as u64;
                    *bl += 8;
                    if c0 == 0xff {
                        *buf += 1;
                        if c1 != 0 {
                            *marker = c1;
                            *buf -= 2;
                            *gb &= !0xff;
                        }
                    }
                }
            }
        };
        let get = |gb: u64, bl: &mut i32, n: i32| -> u32 {
            *bl -= n;
            ((gb >> *bl) & ((1u64 << n) - 1)) as u32
        };
        let huff = |h: &Tbl, gb: &mut u64, bl: &mut i32, buf: &mut usize, marker: &mut u8| -> u32 {
            fill(gb, bl, buf, marker);
            let e = h.lookup[((*gb >> (*bl - 8)) & 0xff) as usize];
            let mut nb = (e >> 8) as i32;
            *bl -= nb;
            let mut s = (e & 0xff) as i32;
            if nb > 8 {
                s = ((*gb >> *bl) & ((1u64 << nb) - 1)) as i32;
                while nb <= 16 && s > h.t.maxcode[nb as usize] {
                    s = (s << 1) | get(*gb, bl, 1) as i32;
                    nb += 1;
                }
                s = if nb > 16 {
                    0
                } else {
                    h.t.huffval
                        .get((s + h.t.valoffset[nb as usize]) as usize & 0xff)
                        .copied()
                        .unwrap_or(0) as i32
                };
            }
            s as u32
        };
        for &(dc, ac) in blocks {
            let s = huff(dc, &mut gb, &mut bl, &mut buf, &mut marker) as i32;
            if s != 0 {
                fill(&mut gb, &mut bl, &mut buf, &mut marker);
                get(gb, &mut bl, s);
            }
            let mut k = 1;
            while k < 64 {
                let rs = huff(ac, &mut gb, &mut bl, &mut buf, &mut marker) as i32;
                let (r, s) = (rs >> 4, rs & 15);
                if s != 0 {
                    k += r;
                    fill(&mut gb, &mut bl, &mut buf, &mut marker);
                    get(gb, &mut bl, s);
                } else {
                    if r != 15 {
                        break;
                    }
                    k += 15;
                }
                k += 1;
            }
        }
        if marker != 0 {
            return false;
        }
        self.src.pos = buf;
        self.get_buffer = gb;
        self.bits_left = bl;
        true
    }

    /// `next_marker` (`jdmarker.c`)
    fn next_marker(&mut self) {
        loop {
            let mut c = self.src.byte(&mut self.warn);
            while c != 0xff {
                self.discarded += 1;
                c = self.src.byte(&mut self.warn);
            }
            loop {
                c = self.src.byte(&mut self.warn);
                if c != 0xff {
                    break;
                }
            }
            if c != 0 {
                if self.discarded != 0 {
                    self.warn += 1; // JWRN_EXTRANEOUS_DATA
                    self.discarded = 0;
                }
                self.unread_marker = c;
                return;
            }
            self.discarded += 2;
        }
    }

    /// `process_restart` + `read_restart_marker` + `jpeg_resync_to_restart`
    fn process_restart(&mut self) {
        self.discarded += (self.bits_left / 8) as usize;
        self.bits_left = 0;
        if self.unread_marker == 0 {
            self.next_marker();
        }
        let desired = self.next_rst as i32;
        if self.unread_marker as i32 == 0xd0 + desired {
            self.unread_marker = 0;
        } else {
            self.warn += 1; // JWRN_MUST_RESYNC
            let mut marker = self.unread_marker as i32;
            loop {
                let rst = |k: i32| 0xd0 + (k & 7);
                let action = if marker < 0xc0 {
                    2
                } else if !(0xd0..=0xd7).contains(&marker) {
                    3
                } else if marker == rst(desired + 1) || marker == rst(desired + 2) {
                    3
                } else if marker == rst(desired - 1) || marker == rst(desired - 2) {
                    2
                } else {
                    1
                };
                match action {
                    1 => {
                        self.unread_marker = 0;
                        break;
                    }
                    2 => {
                        self.next_marker();
                        marker = self.unread_marker as i32;
                    }
                    _ => break,
                }
            }
        }
        self.next_rst = (self.next_rst + 1) & 7;
        if self.unread_marker == 0 {
            self.insufficient = false;
        }
    }
}

/// The line where Leptonica (hint 0) stops in the scanline loop and the libjpeg warning count at that moment;
/// `None`: reading is not cut off on this path (success, or header/other error; see `compat::leptread`).
pub(crate) fn leptonica_abort(d: &[u8]) -> Option<(usize, u32)> {
    let mut st = State::new();
    st.stop_at_sos = true;
    st.parse(d, false).ok()?;
    let (start, sos) = st.first_sos.clone()?;
    let f = st.frame.as_ref()?;
    if f.lossless || st.arith {
        return None;
    }
    let ns = *sos.first()? as usize;
    if f.progressive || ns < f.comps.len() {
        // all input is read in jpeg_start_decompress
        let mut full = State::new();
        let r = full.parse(d, false);
        return if full.truncated {
            Some((0, 2))
        } else if r.is_ok() && !full.eoi {
            Some((0, 1))
        } else {
            None
        };
    }
    // single scan, sequential: SOS table selectors
    if ns == 0 || sos.len() < 1 + 2 * ns + 3 {
        return None;
    }
    let mut comps = Vec::with_capacity(ns);
    for i in 0..ns {
        let (cid, t) = (sos[1 + 2 * i], sos[2 + 2 * i]);
        let ci = f.comps.iter().position(|c| c.id == cid)?;
        let dc = st.dc[(t >> 4) as usize & 3].as_ref()?;
        let ac = st.ac[(t & 15) as usize & 3].as_ref()?;
        comps.push((ci, Tbl::new(dc), Tbl::new(ac)));
    }
    // blocks per MCU and MCU count per iMCU row
    let (blocks, mcus_x, mcus_y, mcu_rows_per_imcu): (Vec<(&Tbl, &Tbl)>, usize, usize, usize) =
        if ns == 1 {
            let c = &f.comps[comps[0].0];
            (vec![(&comps[0].1, &comps[0].2)], c.wib, c.hib, c.v)
        } else {
            let mut b = Vec::new();
            for (ci, dc, ac) in &comps {
                for _ in 0..f.comps[*ci].h * f.comps[*ci].v {
                    b.push((dc, ac));
                }
            }
            (b, f.mcux, f.mcuy, 1)
        };
    if mcus_x == 0 {
        return None;
    }
    let mut sim = Sim {
        src: Src {
            d,
            pos: start,
            fake: None,
        },
        get_buffer: 0,
        bits_left: 0,
        unread_marker: 0,
        insufficient: false,
        warn: 0,
        discarded: 0,
        next_rst: 0,
    };
    let restart = st.restart;
    let mut to_go = restart;
    let mut first_row: Option<usize> = None;
    for m in 0..mcus_x * mcus_y {
        let row = m / mcus_x / mcu_rows_per_imcu;
        if first_row.is_some_and(|r| r != row) {
            break;
        }
        let mut usefast = true;
        if restart != 0 {
            if to_go == 0 {
                sim.process_restart();
                to_go = restart;
            }
            usefast = false;
        }
        if sim.src.bytes_in_buffer() < FAST_BUF * blocks.len()
            || sim.unread_marker != 0
            || sim.src.fake.is_some()
        {
            usefast = false;
        }
        if !sim.insufficient && !(usefast && sim.mcu_fast(&blocks)) {
            sim.mcu_slow(&blocks);
        }
        if restart != 0 {
            to_go -= 1;
        }
        if sim.warn > 0 && first_row.is_none() {
            first_row = Some(row);
        }
    }
    let r = first_row?;
    // context rows: h2v2 (dw > 2) or h1v2 "fancy" upsampling
    let context = f.comps.iter().any(|c| {
        let (hx, vx) = (f.hmax / c.h, f.vmax / c.v);
        (hx == 2 && vx == 2 && c.dw > 2) || (hx == 1 && vx == 2)
    });
    let line = if context && r > 0 {
        r * 8 * f.vmax - f.vmax
    } else {
        r * 8 * f.vmax
    };
    Some((line, sim.warn))
}

/// The first libjpeg warning written by `jpeg_finish_decompress` (after Leptonica's scanline loop) on a
/// successful single-scan read: if the file ends after the scan data without reaching EOI, "Premature end of JPEG
/// file". (Cases such as garbage bytes / another marker after the scan are not imitated: `None`.)
pub(crate) fn leptonica_finish_warning(d: &[u8]) -> Option<&'static str> {
    let mut st = State::new();
    st.stop_at_sos = true;
    st.parse(d, false).ok()?;
    let (start, sos) = st.first_sos.clone()?;
    let f = st.frame.as_ref()?;
    if f.progressive || (*sos.first()? as usize) < f.comps.len() {
        return None;
    }
    // skip the entropy data (including FF00 stuffing and RSTn) and find the first real marker
    let mut p = start;
    while p < d.len() {
        if d[p] != 0xff {
            p += 1;
            continue;
        }
        let mut q = p + 1;
        while q < d.len() && d[q] == 0xff {
            q += 1;
        }
        if q >= d.len() {
            break;
        }
        match d[q] {
            0x00 | 0xd0..=0xd7 => p = q + 1,
            0xd9 => return None,
            _ => return None,
        }
    }
    Some("Premature end of JPEG file")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// From the Tesseract 5.5.4 CLI stderr (Homebrew: Leptonica 1.87.0, libjpeg-turbo 3.2.1 at run time):
    /// truncation point -> "read error at scanline N; nwarn = M", `None` when stderr has no such line.
    /// Fixtures: synthetic 320x240 images from `scripts/gen_jpeg_fixtures.py` (`cjpeg -quality 85 -sample 2x2`;
    /// the second with `-restart 3B`); the script regenerates these tables with `--tesseract`. The points
    /// cover the 4096-byte source chunk boundaries, the fast/slow MCU paths, the restart-marker resync and the
    /// end of the file (EOI cut).
    #[test]
    fn truncated_jpeg_line_and_warning_count() {
        type Case<'a> = (&'a [u8], &'a [(usize, Option<(usize, u32)>)]);
        let cases: [Case; 2] = [
            (
                include_bytes!("testdata/synthetic_420.jpg"),
                &[
                    (700, Some((0, 2))),
                    (1313, Some((0, 2))),
                    (1926, Some((14, 2))),
                    (2539, Some((14, 2))),
                    (3152, Some((14, 2))),
                    (3765, Some((30, 2))),
                    (4095, Some((30, 2))),
                    (4096, Some((30, 2))),
                    (4097, Some((30, 2))),
                    (4378, Some((30, 2))),
                    (4991, Some((46, 2))),
                    (5604, Some((46, 2))),
                    (6217, Some((62, 2))),
                    (6830, Some((62, 2))),
                    (7443, Some((78, 2))),
                    (8056, Some((78, 2))),
                    (8192, Some((78, 2))),
                    (8669, Some((94, 2))),
                    (9282, Some((94, 2))),
                    (9895, Some((110, 2))),
                    (10508, Some((110, 2))),
                    (11121, Some((126, 2))),
                    (11734, Some((126, 2))),
                    (12288, Some((142, 2))),
                    (12347, Some((142, 2))),
                    (12960, Some((142, 2))),
                    (13573, Some((158, 2))),
                    (14186, Some((158, 2))),
                    (14799, Some((174, 2))),
                    (15412, Some((174, 2))),
                    (16025, Some((190, 2))),
                    (16384, Some((190, 2))),
                    (16638, Some((190, 2))),
                    (17251, Some((206, 2))),
                    (17864, Some((206, 2))),
                    (18477, Some((222, 2))),
                    (19090, Some((222, 2))),
                    (19666, Some((222, 2))),
                    (19669, Some((222, 2))),
                    (19672, Some((222, 2))),
                    (19673, Some((222, 1))),
                    (19674, Some((222, 1))),
                    (19675, None),
                ],
            ),
            (
                include_bytes!("testdata/synthetic_420_rst.jpg"),
                &[
                    (700, Some((0, 8))),
                    (1313, Some((0, 5))),
                    (1926, Some((14, 9))),
                    (2539, Some((14, 6))),
                    (3152, Some((14, 3))),
                    (3765, Some((30, 5))),
                    (4095, Some((30, 4))),
                    (4096, Some((30, 4))),
                    (4097, Some((30, 4))),
                    (4378, Some((30, 2))),
                    (4991, Some((46, 6))),
                    (5604, Some((46, 3))),
                    (6217, Some((62, 6))),
                    (6830, Some((62, 3))),
                    (7443, Some((78, 6))),
                    (8056, Some((78, 3))),
                    (8192, Some((78, 2))),
                    (8669, Some((94, 7))),
                    (9282, Some((94, 4))),
                    (9895, Some((110, 8))),
                    (10508, Some((110, 4))),
                    (11121, Some((126, 7))),
                    (11734, Some((126, 4))),
                    (12288, Some((142, 8))),
                    (12347, Some((142, 8))),
                    (12960, Some((142, 5))),
                    (13573, Some((158, 9))),
                    (14186, Some((158, 5))),
                    (14799, Some((174, 8))),
                    (15412, Some((174, 5))),
                    (16025, Some((174, 2))),
                    (16384, Some((190, 7))),
                    (16638, Some((190, 6))),
                    (17251, Some((190, 3))),
                    (17864, Some((206, 7))),
                    (18477, Some((206, 3))),
                    (19090, Some((222, 7))),
                    (19703, Some((222, 3))),
                    (20003, Some((222, 2))),
                    (20006, Some((222, 2))),
                    (20009, Some((222, 2))),
                    (20010, Some((222, 1))),
                    (20011, Some((222, 1))),
                    (20012, None),
                ],
            ),
        ];
        for (d, want) in cases {
            for &(off, w) in want {
                assert_eq!(leptonica_abort(&d[..off]), w, "truncated at {off}");
            }
        }
    }
}
