// Derived from Leptonica 1.87.0 (https://github.com/DanBloomberg/leptonica),
// BSD-2-Clause: src/jpegio.c
//   Copyright (C) 2001 Leptonica.  All rights reserved.
// Derived from libjpeg-turbo 3.2.0 (https://github.com/libjpeg-turbo/libjpeg-turbo),
// IJG License: src/jdhuff.c, src/jdphuff.c, src/jdarith.c, src/jdsample.c,
// src/jdmarker.c and related files listed in NOTICE
//   Copyright (C) 1991-1997, Thomas G. Lane.
//   Copyright (C) 1999, Ken Murchison.
//   Copyright (C) 2009-2011, 2016, 2018-2019, 2022, D. R. Commander.
//   Copyright (C) 2018, Matthias Räncker.
//   Copyright (C) 1995-1997, Thomas G. Lane.
//   Copyright (C) 2015-2016, 2018-2022, D. R. Commander.
//   Copyright (C) 2015-2020, 2022, D. R. Commander.
//   Copyright (C) 1991-1996, Thomas G. Lane.
//   Copyright 2009 Pierre Ossman <ossman@cendio.se> for Cendio AB
//   Copyright (C) 2010, 2015-2016, 2022, 2024-2026, D. R. Commander.
//   Copyright (C) 2015, Google, Inc.
//   Copyright (C) 2019-2020, Arm Limited.
//   Copyright (C) 1991-1998, Thomas G. Lane.
//   Copyright (C) 2012, 2015, 2022, 2024, 2026, D. R. Commander.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, sections 2 and 3.

//! JPEG decoder: produces bit-exactly the pixels libjpeg-turbo 3.x produces with Leptonica's settings
//! (`pixReadStreamJpeg`: default `JDCT_ISLOW`, `do_fancy_upsampling = TRUE`, no colour quantization).
//!
//! Ported parts (libjpeg-turbo): Huffman entropy decoding (baseline/extended sequential and progressive,
//! `jdhuff.c` / `jdphuff.c`), `jpeg_idct_islow` (`jidctint.c`), upsampling (`jdsample.c`:
//! `h2v1`/`h2v2`/`h1v2` "fancy", integer copy; edge rows repeated as in `jdmainct.c`),
//! colour conversion (`jdcolor.c` YCbCr->RGB, YCCK->CMYK) and colour space detection (`jdapimin.c`),
//! arithmetic-coded sequential/progressive scans (SOF9/SOF10, `jdarith.c`) and 8-bit lossless JPEG (SOF3,
//! `jdlhuff.c` / `jddiffct.c` / `jdlossls.c`). Hierarchical and arithmetic lossless frames (SOF5–7, SOF11,
//! SOF13–15) and 12/16 bit precision are not supported (returns an error).
//! In progressive files "block smoothing" only kicks in for files with incomplete scans; for files with all
//! coefficients present (the usual case produced by encoders) the result is identical.
use super::{Image, ImageFormat, err, unsupported};
use crate::error::Result;

#[path = "jpeg_color.rs"]
mod color;
#[path = "jpeg_idct.rs"]
mod idct;
#[path = "jpeg_lj.rs"]
mod lj;
pub(crate) use lj::{leptonica_abort, leptonica_finish_warning};

/// zigzag -> natural order (`jpeg_natural_order`, 16 extra entries for overrun)
const NATURAL: [usize; 80] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63, 63, 63, 63, 63, 63, 63, 63, 63, 63, 63,
    63, 63, 63, 63, 63, 63,
];

/// Output colour conversion selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMode {
    /// libjpeg default: gray -> gray, 3 components -> RGB (converted if YCbCr), 4 components -> CMYK
    Auto,
    /// libtiff `JPEGCOLORMODE_RGB`: 3 components are assumed YCbCr and converted to RGB
    YccToRgb,
    /// libtiff `JCS_UNKNOWN`: no colour conversion (upsampling only)
    None,
}

/// Decoded JPEG (libjpeg output buffer + the fields Leptonica uses from the header).
#[derive(Clone, Debug)]
pub struct Decoded {
    pub w: usize,
    pub h: usize,
    /// output component count (1, 3 or 4)
    pub ncomp: usize,
    /// line by line, components interleaved
    pub data: Vec<u8>,
    /// JFIF density unit (0 unknown, 1 inch, 2 cm) and its values
    pub density_unit: u8,
    pub x_density: u16,
    pub y_density: u16,
    pub saw_adobe: bool,
    /// source colour space: YCbCr for 3 components, YCCK for 4 components
    pub ycc: bool,
}

#[derive(Clone)]
struct HuffTable {
    /// largest code per length (+1 sentinel), -1 = none
    maxcode: [i32; 18],
    valoffset: [i32; 17],
    huffval: Vec<u8>,
    /// 9 bit fast table: (length << 8) | value; 0 = slow path
    look: [u16; 1 << LOOK],
    /// [`AC_BITS`]-bit AC table with the coefficient value folded in (codes whose code length + magnitude bits
    /// fit): `value << 16 | eob << 12 | run << 8 | total length`; 0 = not covered (use `look`). EOB (`eob` = 1)
    /// and ZRL (run 15, value 0) are included. Only a faster way of producing exactly what `look` + `get(s)` +
    /// `extend` produce.
    fast_ac: Box<[i32; 1 << AC_BITS]>,
}

const LOOK: u32 = 9;
/// lookahead bits of [`HuffTable::fast_ac`]
const AC_BITS: u32 = 11;

impl HuffTable {
    #[allow(clippy::needless_range_loop)] // bit-exact indexed port of jpeg_make_d_derived_tbl
    fn new(bits: &[u8; 17], huffval: Vec<u8>) -> Result<HuffTable> {
        // jpeg_make_d_derived_tbl
        let mut huffsize = Vec::new();
        for l in 1..=16usize {
            for _ in 0..bits[l] {
                huffsize.push(l as u8);
            }
        }
        if huffsize.len() > 256 || huffsize.len() > huffval.len() {
            return err("jpeg", "corrupt Huffman table");
        }
        let mut huffcode = Vec::with_capacity(huffsize.len());
        let mut code: u32 = 0;
        let mut si = huffsize.first().copied().unwrap_or(0);
        let mut p = 0;
        while p < huffsize.len() {
            while p < huffsize.len() && huffsize[p] == si {
                huffcode.push(code);
                code += 1;
                p += 1;
            }
            if code >= 1 << si {
                return err("jpeg", "corrupt Huffman table");
            }
            code <<= 1;
            si += 1;
        }
        let mut t = HuffTable {
            maxcode: [-1; 18],
            valoffset: [0; 17],
            huffval,
            look: [0; 1 << LOOK],
            fast_ac: Box::new([0; 1 << AC_BITS]),
        };
        let mut p = 0usize;
        for l in 1..=16usize {
            if bits[l] > 0 {
                t.valoffset[l] = p as i32 - huffcode[p] as i32;
                p += bits[l] as usize;
                t.maxcode[l] = huffcode[p - 1] as i32;
            } else {
                t.maxcode[l] = -1;
            }
        }
        t.maxcode[17] = 0x000F_FFFF;
        let mut p = 0usize;
        for l in 1..=LOOK as usize {
            for _ in 0..bits[l] {
                let lookbits = (huffcode[p] << (LOOK as usize - l)) as usize;
                for ctr in 0..1usize << (LOOK as usize - l) {
                    t.look[lookbits + ctr] = ((l as u16) << 8) | t.huffval[p] as u16;
                }
                p += 1;
            }
        }
        let mut p = 0usize;
        for l in 1..=AC_BITS as usize {
            for _ in 0..bits[l] {
                let sym = t.huffval[p] as u32;
                let (r, sz) = (sym >> 4, sym & 15);
                let base = (huffcode[p] << (AC_BITS as usize - l)) as usize;
                let fill = 1usize << (AC_BITS as usize - l);
                for (i, e) in t.fast_ac[base..base + fill].iter_mut().enumerate() {
                    let l = l as u32;
                    *e = if sz != 0 {
                        if l + sz > AC_BITS {
                            continue;
                        }
                        let v = ((i as u32) >> (AC_BITS - l - sz)) & ((1 << sz) - 1);
                        (extend(v, sz) << 16) | (r << 8) as i32 | (l + sz) as i32
                    } else if r == 15 {
                        (15 << 8) | l as i32
                    } else {
                        (1 << 12) | l as i32
                    };
                }
                p += 1;
            }
        }
        Ok(t)
    }
}

/// Bit reader (`jpeg_fill_bit_buffer`): 0xFF00 fill bytes; on reaching a marker it fills with zeroes
/// and if more than the real data is consumed it reports "insufficient data" (libjpeg warning -> Leptonica error).
struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
    acc: u64,
    n: u32,
    /// a marker was reached (the real data is over)
    hit_marker: bool,
    /// number of bits coming from zero fill (in acc, on the least significant side)
    pad: u32,
    insufficient: bool,
}

impl<'a> Bits<'a> {
    fn new(d: &'a [u8], pos: usize) -> Self {
        Bits {
            d,
            pos,
            acc: 0,
            n: 0,
            hit_marker: false,
            pad: 0,
            insufficient: false,
        }
    }
    #[inline]
    fn fill(&mut self) {
        // Fast path: if none of the k = (64 - n) / 8 bytes the byte loop would add is 0xFF (no fill /
        // marker), a single 8-byte read establishes the same state (acc, n, pos).
        if !self.hit_marker && self.n <= 56 && self.pos + 8 <= self.d.len() {
            let k = (64 - self.n) / 8;
            let x = u64::from_be_bytes(self.d[self.pos..self.pos + 8].try_into().expect("8 bytes"));
            let keep = if k == 8 {
                u64::MAX
            } else {
                !(u64::MAX >> (8 * k))
            };
            let x = x & keep;
            // is there a 0xFF byte: a zero byte in !x (only the k bytes taken; the rest are 0 via the mask -> !0 = FF)
            let nx = !x & keep;
            let has_ff =
                (nx.wrapping_sub(0x0101_0101_0101_0101) & !nx & 0x8080_8080_8080_8080) & keep != 0;
            if !has_ff {
                self.acc |= x >> self.n;
                self.n += 8 * k;
                self.pos += k as usize;
                return;
            }
        }
        while self.n <= 56 {
            let mut byte = 0u8;
            if !self.hit_marker {
                if self.pos >= self.d.len() {
                    self.hit_marker = true;
                } else {
                    let b = self.d[self.pos];
                    if b == 0xff {
                        // skip the fill bytes (0xFF 0xFF ...) — libjpeg: FFs count as fill
                        let mut q = self.pos + 1;
                        while q < self.d.len() && self.d[q] == 0xff {
                            q += 1;
                        }
                        if q < self.d.len() && self.d[q] == 0 {
                            self.pos = q + 1;
                            byte = 0xff;
                        } else {
                            self.hit_marker = true;
                        }
                    } else {
                        self.pos += 1;
                        byte = b;
                    }
                }
            }
            if self.hit_marker {
                self.pad += 8;
            }
            self.acc |= (byte as u64) << (56 - self.n);
            self.n += 8;
        }
    }
    #[inline]
    fn consume(&mut self, k: u32) {
        self.acc <<= k;
        self.n -= k;
        if self.pad > self.n {
            self.insufficient = true;
            self.pad = self.n;
        }
    }
    #[inline]
    fn peek(&mut self, k: u32) -> u32 {
        if self.n < k {
            self.fill();
        }
        (self.acc >> (64 - k)) as u32
    }
    #[inline]
    fn get(&mut self, k: u32) -> u32 {
        if k == 0 {
            return 0;
        }
        let v = self.peek(k);
        self.consume(k);
        v
    }
    #[inline]
    fn bit(&mut self) -> u32 {
        self.get(1)
    }
    #[inline]
    fn decode(&mut self, t: &HuffTable) -> Result<u8> {
        let look = t.look[self.peek(LOOK) as usize];
        if look != 0 {
            self.consume((look >> 8) as u32);
            return Ok(look as u8);
        }
        // slow path (jpeg_huff_decode)
        let mut l = LOOK as usize + 1;
        let mut code = self.peek(l as u32) as i32;
        while l <= 16 && code > t.maxcode[l] {
            l += 1;
            code = self.peek(l as u32) as i32;
        }
        if l > 16 {
            // libjpeg: JWRN_HUFF_BAD_CODE warning
            return err("jpeg", "corrupt Huffman code");
        }
        self.consume(l as u32);
        let idx = code + t.valoffset[l];
        t.huffval
            .get(idx as usize)
            .copied()
            .ok_or_else(|| err::<u8>("jpeg", "corrupt Huffman code").unwrap_err())
    }
    /// Discards the buffered bits and returns the position of the next marker.
    fn marker_pos(&self) -> usize {
        let mut p = self.pos;
        // if not hit_marker we expect the FF at the byte boundary read
        while p < self.d.len() && self.d[p] != 0xff {
            p += 1;
        }
        p
    }
}

/// Is there a real marker (FF + a byte other than 00/FF) after `pos`
fn marker_follows(d: &[u8], mut pos: usize) -> bool {
    while pos < d.len() {
        if d[pos] == 0xff {
            let mut q = pos + 1;
            while q < d.len() && d[q] == 0xff {
                q += 1;
            }
            if q < d.len() && d[q] != 0 {
                return true;
            }
            pos = q + 1;
        } else {
            pos += 1;
        }
    }
    false
}

#[inline]
fn extend(v: u32, s: u32) -> i32 {
    if s == 0 {
        return 0;
    }
    if v < 1 << (s - 1) {
        v as i32 - (1 << s) + 1
    } else {
        v as i32
    }
}

#[derive(Clone)]
struct Comp {
    id: u8,
    h: usize,
    v: usize,
    tq: usize,
    /// block grid (MCU padded)
    bw: usize,
    bh: usize,
    /// real block count (width_in_blocks)
    wib: usize,
    hib: usize,
    dw: usize,
    dh: usize,
    coefs: Vec<i16>,
    dc_pred: i32,
    /// progressive: lowest bit known per coefficient (coef_bits), -1 = none
    coef_bits: [i32; 64],
    quant: Option<[u16; 64]>,
    /// lossless mode: scaled samples (dw x dh)
    lsamp: Vec<u8>,
    /// block row held in `coefs[0..]` (single-scan streaming: `coefs` holds one MCU row; otherwise 0)
    coef_row0: usize,
    /// single-scan streaming: IDCT output appended MCU row by MCU row (`pstride` = `wib * 8`, `hib * 8` rows)
    streamed: bool,
    plane: Vec<u8>,
    pstride: usize,
}

impl Default for Comp {
    fn default() -> Self {
        Comp {
            id: 0,
            h: 1,
            v: 1,
            tq: 0,
            bw: 0,
            bh: 0,
            wib: 0,
            hib: 0,
            dw: 0,
            dh: 0,
            coefs: Vec::new(),
            dc_pred: 0,
            coef_bits: [-1; 64],
            quant: None,
            lsamp: Vec::new(),
            coef_row0: 0,
            streamed: false,
            plane: Vec::new(),
            pstride: 0,
        }
    }
}

struct Frame {
    progressive: bool,
    w: usize,
    h: usize,
    comps: Vec<Comp>,
    hmax: usize,
    vmax: usize,
    mcux: usize,
    mcuy: usize,
    lossless: bool,
}

struct State {
    qt: [Option<[u16; 64]>; 4],
    dc: [Option<HuffTable>; 4],
    ac: [Option<HuffTable>; 4],
    restart: usize,
    jfif: bool,
    density_unit: u8,
    xd: u16,
    yd: u16,
    adobe: bool,
    adobe_transform: u8,
    frame: Option<Frame>,
    eobrun: u32,
    /// arithmetic coding (SOF9/SOF10) and DAC conditioning values (L, U, Kx)
    arith: bool,
    dac_l: [u8; 16],
    dac_u: [u8; 16],
    dac_k: [u8; 16],
    /// stop at the first SOS (header parsing; [`leptonica_abort`]): (start of entropy data, SOS body)
    stop_at_sos: bool,
    first_sos: Option<(usize, Vec<u8>)>,
    /// EOI seen
    eoi: bool,
    /// a scan asked for more than the real data (libjpeg JWRN_HIT_MARKER)
    truncated: bool,
    /// the first scan does not contain all components, or it is progressive (libjpeg `has_multiple_scans`)
    multi_scan: Option<bool>,
    /// the entropy data of the last sequential scan ended at end of file instead of a marker
    scan_ran_to_eof: bool,
    /// decode a single-scan sequential file MCU row by MCU row (IDCT right after each row, no whole-image
    /// coefficient buffer), as libjpeg does
    stream: bool,
    /// a second scan followed a streamed one (libjpeg: "Didn't expect more than one scan"; our reader decodes it):
    /// the caller decodes again without streaming
    restart_plain: bool,
}

fn be16(d: &[u8], p: usize) -> Result<usize> {
    if p + 2 > d.len() {
        return err("jpeg", "unexpected end of file");
    }
    Ok(((d[p] as usize) << 8) | d[p + 1] as usize)
}

impl State {
    fn new() -> State {
        State {
            qt: [None; 4],
            dc: Default::default(),
            ac: Default::default(),
            restart: 0,
            jfif: false,
            density_unit: 0,
            xd: 1,
            yd: 1,
            adobe: false,
            adobe_transform: 0,
            frame: None,
            eobrun: 0,
            arith: false,
            dac_l: [0; 16],
            dac_u: [1; 16],
            dac_k: [5; 16],
            stop_at_sos: false,
            first_sos: None,
            eoi: false,
            truncated: false,
            multi_scan: None,
            scan_ran_to_eof: false,
            stream: false,
            restart_plain: false,
        }
    }

    /// Processes table/application markers; decodes the scan at SOS. Stops at `EOI` or when the data runs out.
    fn parse(&mut self, d: &[u8], tables_only: bool) -> Result<()> {
        if d.len() < 2 || d[0] != 0xff || d[1] != 0xd8 {
            return err("jpeg", "missing SOI");
        }
        let mut p = 2;
        loop {
            // the next marker (libjpeg next_marker: garbage bytes in between = warning)
            if p >= d.len() {
                if tables_only || self.frame.is_some() {
                    return Ok(());
                }
                return err("jpeg", "unexpected end of file");
            }
            if d[p] != 0xff {
                if self.frame.is_some() {
                    // extra bytes after a scan (JWRN_EXTRANEOUS_DATA) — harmless after the last scan
                    while p < d.len() && d[p] != 0xff {
                        p += 1;
                    }
                    continue;
                }
                return err("jpeg", "expected marker");
            }
            while p < d.len() && d[p] == 0xff {
                p += 1;
            }
            if p >= d.len() {
                return Ok(());
            }
            let m = d[p];
            p += 1;
            match m {
                0xd8 => return err("jpeg", "second SOI"),
                0xd9 => {
                    self.eoi = true;
                    return Ok(());
                }
                // RSTn, TEM and FF00 (fill sequence: next_marker skips them)
                0xd0..=0xd7 | 0x01 | 0x00 => {}
                _ => {
                    let len = be16(d, p)?;
                    if len < 2 || p + len > d.len() {
                        return err("jpeg", "corrupt marker length");
                    }
                    let seg = &d[p + 2..p + len];
                    match m {
                        0xdb => self.dqt(seg)?,
                        0xc4 => self.dht(seg)?,
                        0xdd => {
                            if seg.len() < 2 {
                                return err("jpeg", "corrupt DRI");
                            }
                            self.restart = ((seg[0] as usize) << 8) | seg[1] as usize;
                        }
                        0xe0 => {
                            if seg.len() >= 14 && &seg[0..5] == b"JFIF\0" {
                                self.jfif = true;
                                self.density_unit = seg[7];
                                self.xd = ((seg[8] as u16) << 8) | seg[9] as u16;
                                self.yd = ((seg[10] as u16) << 8) | seg[11] as u16;
                            }
                        }
                        0xee => {
                            if seg.len() >= 12 && &seg[0..5] == b"Adobe" {
                                self.adobe = true;
                                self.adobe_transform = seg[11];
                            }
                        }
                        0xc0..=0xc3 | 0xc9 | 0xca => {
                            if tables_only {
                                return err("jpeg", "SOF in table stream");
                            }
                            self.arith = m >= 0xc9;
                            self.sof(seg, m == 0xc2 || m == 0xca, m == 0xc3)?;
                        }
                        0xcc => {
                            // DAC (get_dac)
                            for c in seg.chunks(2) {
                                if c.len() < 2 {
                                    return err("jpeg", "corrupt DAC");
                                }
                                let (idx, val) = (c[0] as usize, c[1]);
                                if idx >= 32 {
                                    return err("jpeg", "corrupt DAC");
                                }
                                if idx >= 16 {
                                    self.dac_k[idx - 16] = val;
                                } else {
                                    let (l, u) = (val & 15, val >> 4);
                                    if l > u {
                                        return err("jpeg", "corrupt DAC");
                                    }
                                    self.dac_l[idx] = l;
                                    self.dac_u[idx] = u;
                                }
                            }
                        }
                        0xc5..=0xc7 | 0xcb | 0xcd..=0xcf => {
                            return unsupported(
                                "jpeg",
                                format!(
                                    "SOF{} (lossless/arithmetic/hierarchical) not supported",
                                    m - 0xc0
                                ),
                            );
                        }
                        0xda => {
                            if tables_only {
                                return err("jpeg", "SOS in table stream");
                            }
                            if self.stop_at_sos {
                                self.first_sos = Some((p + len, seg.to_vec()));
                                return Ok(());
                            }
                            p = self.sos(d, p + len, seg)?;
                            continue;
                        }
                        0xdc => return unsupported("jpeg", "DNL not supported"),
                        _ => {}
                    }
                    p += len;
                }
            }
        }
    }

    fn dqt(&mut self, mut s: &[u8]) -> Result<()> {
        while !s.is_empty() {
            let pq = s[0] >> 4;
            let tq = (s[0] & 15) as usize;
            if tq > 3 {
                return err("jpeg", "corrupt DQT");
            }
            let n = if pq == 0 { 64 } else { 128 };
            if s.len() < 1 + n {
                return err("jpeg", "corrupt DQT");
            }
            let mut q = [0u16; 64];
            for i in 0..64 {
                let v = if pq == 0 {
                    s[1 + i] as u16
                } else {
                    ((s[1 + 2 * i] as u16) << 8) | s[2 + 2 * i] as u16
                };
                q[NATURAL[i]] = v;
            }
            self.qt[tq] = Some(q);
            s = &s[1 + n..];
        }
        Ok(())
    }

    fn dht(&mut self, mut s: &[u8]) -> Result<()> {
        while !s.is_empty() {
            if s.len() < 17 {
                return err("jpeg", "corrupt DHT");
            }
            let tc = s[0] >> 4;
            let th = (s[0] & 15) as usize;
            let mut bits = [0u8; 17];
            bits[1..17].copy_from_slice(&s[1..17]);
            let count: usize = bits.iter().map(|&b| b as usize).sum();
            if count > 256 || s.len() < 17 + count || th > 3 || tc > 1 {
                return err("jpeg", "corrupt DHT");
            }
            let t = HuffTable::new(&bits, s[17..17 + count].to_vec())?;
            if tc == 0 {
                self.dc[th] = Some(t)
            } else {
                self.ac[th] = Some(t)
            }
            s = &s[17 + count..];
        }
        Ok(())
    }

    fn sof(&mut self, s: &[u8], progressive: bool, lossless: bool) -> Result<()> {
        if self.frame.is_some() {
            return err("jpeg", "multiple SOF");
        }
        if s.len() < 6 {
            return err("jpeg", "corrupt SOF");
        }
        if s[0] != 8 {
            return unsupported("jpeg", format!("{} bit precision", s[0]));
        }
        let h = ((s[1] as usize) << 8) | s[2] as usize;
        let w = ((s[3] as usize) << 8) | s[4] as usize;
        let nc = s[5] as usize;
        if h == 0 {
            return unsupported("jpeg", "height 0 (DNL)");
        }
        if w == 0 || nc == 0 || nc > 4 || s.len() < 6 + 3 * nc {
            return err("jpeg", "corrupt SOF");
        }
        // Before the coefficient buffers are allocated, the pixCreate(w, h, 8 or 32) limits of Leptonica
        // `pixReadStreamJpeg` (after jpeg_read_header, before jpeg_start_decompress)
        super::check_pix_create("jpeg", w, h, if nc == 1 { 8 } else { 32 })?;
        let mut comps = Vec::with_capacity(nc);
        for i in 0..nc {
            let c = &s[6 + 3 * i..];
            let (hs, vs) = ((c[1] >> 4) as usize, (c[1] & 15) as usize);
            if !(1..=4).contains(&hs) || !(1..=4).contains(&vs) || c[2] > 3 {
                return err("jpeg", "corrupt sampling factor");
            }
            comps.push(Comp {
                id: c[0],
                h: hs,
                v: vs,
                tq: c[2] as usize,
                coef_bits: [-1; 64],
                ..Default::default()
            });
        }
        let hmax = comps.iter().map(|c| c.h).max().unwrap();
        let vmax = comps.iter().map(|c| c.v).max().unwrap();
        let bs = if lossless { 1 } else { 8 };
        let mcux = w.div_ceil(bs * hmax);
        let mcuy = h.div_ceil(bs * vmax);
        for c in &mut comps {
            c.bw = mcux * c.h;
            c.bh = mcuy * c.v;
            c.wib = (w * c.h).div_ceil(bs * hmax);
            c.hib = (h * c.v).div_ceil(bs * vmax);
            c.dw = (w * c.h).div_ceil(hmax);
            c.dh = (h * c.v).div_ceil(vmax);
            if lossless {
                c.lsamp = super::try_zeroed("jpeg", c.dw * c.dh)?;
            }
        }
        self.frame = Some(Frame {
            progressive,
            w,
            h,
            comps,
            hmax,
            vmax,
            mcux,
            mcuy,
            lossless,
        });
        Ok(())
    }

    /// Decodes the scan; returns the position after the scan (of the next marker).
    fn sos(&mut self, d: &[u8], data_start: usize, s: &[u8]) -> Result<usize> {
        let Some(f) = self.frame.as_mut() else {
            return err("jpeg", "SOS before SOF");
        };
        if f.comps.iter().any(|c| c.streamed) {
            self.restart_plain = true;
            return err("jpeg", "second scan after a single-scan stream");
        }
        if s.is_empty() {
            return err("jpeg", "corrupt SOS");
        }
        let ns = s[0] as usize;
        if self.multi_scan.is_none() {
            self.multi_scan = Some(f.progressive || ns < f.comps.len());
        }
        if ns == 0 || ns > 4 || s.len() < 1 + 2 * ns + 3 {
            return err("jpeg", "corrupt SOS");
        }
        let mut sc = Vec::with_capacity(ns); // (component index, dc table, ac table)
        for i in 0..ns {
            let cid = s[1 + 2 * i];
            let t = s[2 + 2 * i];
            let Some(ci) = f.comps.iter().position(|c| c.id == cid) else {
                return err("jpeg", "SOS unknown component");
            };
            sc.push((ci, (t >> 4) as usize & 3, (t & 15) as usize & 3));
        }
        let ss = s[1 + 2 * ns] as usize;
        let se = s[2 + 2 * ns] as usize;
        let ah = (s[3 + 2 * ns] >> 4) as u32;
        let al = (s[3 + 2 * ns] & 15) as u32;
        if f.lossless {
            // Ss = predictor (1..7), Al = point transform
            if !(1..=7).contains(&ss) || ah != 0 || al >= 8 {
                return err("jpeg", "corrupt lossless scan parameters");
            }
            let (mcus_x, mcus_y) = if ns == 1 {
                let c = &f.comps[sc[0].0];
                (c.wib, c.hib)
            } else {
                (f.mcux, f.mcuy)
            };
            for &(_, td, _) in &sc {
                if self.dc[td].is_none() {
                    return err("jpeg", "missing Huffman table");
                }
            }
            let scan = Scan {
                sc: &sc,
                ss,
                se,
                ah,
                al,
                mcus_x,
                mcus_y,
                restart: self.restart,
            };
            return lossless_scan(d, data_start, f, &scan, &self.dc);
        }
        if f.progressive {
            if ss > se || se > 63 || (ss == 0 && se != 0) || (ss != 0 && ns != 1) || al > 13 {
                return err("jpeg", "corrupt progressive scan parameters");
            }
        } else if ss != 0 || se != 63 || ah != 0 || al != 0 {
            // libjpeg only warns in baseline mode; Leptonica aborts the read on a warning
            return err("jpeg", "corrupt sequential scan parameters");
        }
        // latch the quantization tables to the component at the first scan (latch_quant_tables)
        for &(ci, _, _) in &sc {
            let c = &mut f.comps[ci];
            if c.quant.is_none() {
                match self.qt[c.tq] {
                    Some(q) => c.quant = Some(q),
                    None => return err("jpeg", "missing quantization table"),
                }
            }
        }
        // progressive: update coef_bits (and consistency warnings -> error)
        if f.progressive {
            for &(ci, _, _) in &sc {
                let c = &mut f.comps[ci];
                if ss != 0 && c.coef_bits[0] < 0 {
                    return err("jpeg", "AC scan before DC");
                }
                for k in ss..=se {
                    let expected = if c.coef_bits[k] < 0 {
                        0
                    } else {
                        c.coef_bits[k]
                    };
                    if ah as i32 != expected {
                        return err("jpeg", "inconsistent progressive scan");
                    }
                    c.coef_bits[k] = al as i32;
                }
            }
        }
        // MCU layout
        let (mcus_x, mcus_y) = if ns == 1 {
            let c = &f.comps[sc[0].0];
            (c.wib, c.hib)
        } else {
            (f.mcux, f.mcuy)
        };
        // coefficient buffers (first scan): one MCU row when streaming a single-scan sequential file, else the
        // whole image
        if f.comps.iter().all(|c| c.coefs.is_empty()) {
            let stream = self.stream && !self.arith && !f.progressive && ns == f.comps.len();
            for c in &mut f.comps {
                if stream {
                    c.streamed = true;
                    c.coefs = vec![0; c.bw * c.v * 64];
                    c.pstride = c.wib * 8;
                    c.plane = super::try_with_capacity("jpeg", c.pstride * c.hib * 8)?;
                } else {
                    c.coefs = super::try_zeroed("jpeg", c.bw * c.bh * 64)?;
                }
            }
        }
        if self.arith {
            let scan = Scan {
                sc: &sc,
                ss,
                se,
                ah,
                al,
                mcus_x,
                mcus_y,
                restart: self.restart,
            };
            return arith_scan(
                d,
                data_start,
                f,
                &scan,
                (&self.dac_l, &self.dac_u, &self.dac_k),
            );
        }
        let dc_needed = !f.progressive || (ss == 0 && ah == 0);
        let ac_needed = !f.progressive || ss != 0;
        for &(_, td, ta) in &sc {
            if dc_needed && self.dc[td].is_none() {
                return err("jpeg", "missing DC Huffman table");
            }
            if ac_needed && (!f.progressive || ah == 0) && self.ac[ta].is_none() {
                return err("jpeg", "missing AC Huffman table");
            }
        }
        let stream = f.comps[sc[0].0].streamed;
        for &(ci, _, _) in &sc {
            f.comps[ci].dc_pred = 0;
        }
        self.eobrun = 0;
        let mut br = Bits::new(d, data_start);
        let total = mcus_x * mcus_y;
        let mut restarts_to_go = self.restart;
        let mut next_rst = 0u8;
        for mcu in 0..total {
            if self.restart != 0 {
                if restarts_to_go == 0 {
                    // process_restart: drop the remaining bits, wait for RSTn
                    let mp = br.marker_pos();
                    let mut q = mp;
                    while q < d.len() && d[q] == 0xff {
                        q += 1;
                    }
                    if mp >= d.len() || q >= d.len() || d[q] != 0xd0 + next_rst || br.insufficient {
                        return err("jpeg", "missing expected RST marker");
                    }
                    br = Bits::new(d, q + 1);
                    next_rst = (next_rst + 1) & 7;
                    for &(ci, _, _) in &sc {
                        f.comps[ci].dc_pred = 0;
                    }
                    self.eobrun = 0;
                    restarts_to_go = self.restart;
                }
                restarts_to_go -= 1;
            }
            let (mx, my) = (mcu % mcus_x, mcu / mcus_x);
            if stream && mx == 0 {
                for &(ci, _, _) in &sc {
                    let c = &mut f.comps[ci];
                    c.coef_row0 = my * if ns == 1 { 1 } else { c.v };
                }
            }
            let mut fast_done = false;
            if !f.progressive && !br.hit_marker && fast_mcu_enabled() {
                // libjpeg-turbo `decode_mcu_fast` analogue: decode from real data only; if a marker or the end
                // of the data comes within reach, roll back and decode the MCU on the general path below.
                let snap = (br.acc, br.n, br.pos);
                let preds: [i32; 4] =
                    std::array::from_fn(|i| sc.get(i).map_or(0, |&(ci, _, _)| f.comps[ci].dc_pred));
                fast_done = mcu_fast(&mut br, f, &sc, &self.dc, &self.ac, mx, my)?;
                if !fast_done {
                    (br.acc, br.n, br.pos) = snap;
                    for (i, &(ci, _, _)) in sc.iter().enumerate() {
                        f.comps[ci].dc_pred = preds[i];
                    }
                }
            } else if f.progressive
                && ss != 0
                && ah != 0
                && ns == 1
                && !br.hit_marker
                && fast_mcu_enabled()
            {
                // AC refinement scan (one block per MCU): the same register fast path; on a marker within
                // reach the block, EOB run and bit reader are restored and the general path decodes it
                let (ci, _, ta) = sc[0];
                let c = &mut f.comps[ci];
                let off = ((my - c.coef_row0) * c.bw + mx) * 64;
                let blk: &mut [i16; 64] = (&mut c.coefs[off..off + 64])
                    .try_into()
                    .expect("64 coefficients");
                let (snap, saved, eob) = ((br.acc, br.n, br.pos), *blk, self.eobrun);
                let mut b = FastBits {
                    d: br.d,
                    pos: br.pos,
                    acc: br.acc,
                    n: br.n,
                };
                fast_done = refine_fast(
                    &mut b,
                    self.ac[ta].as_ref(),
                    ss,
                    se,
                    al,
                    &mut self.eobrun,
                    blk,
                )?;
                if fast_done {
                    (br.pos, br.acc, br.n) = (b.pos, b.acc, b.n);
                } else {
                    (br.acc, br.n, br.pos) = snap;
                    *blk = saved;
                    self.eobrun = eob;
                }
            }
            for &(ci, td, ta) in sc.iter().filter(|_| !fast_done) {
                let (bh_, bv_) = if ns == 1 {
                    (1, 1)
                } else {
                    (f.comps[ci].h, f.comps[ci].v)
                };
                for by in 0..bv_ {
                    for bx in 0..bh_ {
                        let (x, y) = if ns == 1 {
                            (mx, my)
                        } else {
                            (mx * bh_ + bx, my * bv_ + by)
                        };
                        let c = &mut f.comps[ci];
                        let off = ((y - c.coef_row0) * c.bw + x) * 64;
                        let blk: &mut [i16] = &mut c.coefs[off..off + 64];
                        if !f.progressive {
                            decode_block_seq(
                                &mut br,
                                self.dc[td].as_ref().unwrap(),
                                self.ac[ta].as_ref().unwrap(),
                                &mut c.dc_pred,
                                blk,
                            )?;
                        } else if ss == 0 {
                            if ah == 0 {
                                let s = br.decode(self.dc[td].as_ref().unwrap())? as u32;
                                if s > 15 {
                                    return err("jpeg", "corrupt DC");
                                }
                                let diff = extend(br.get(s), s);
                                c.dc_pred = c.dc_pred.wrapping_add(diff);
                                blk[0] = (c.dc_pred << al) as i16;
                            } else if br.bit() != 0 {
                                blk[0] |= (1i32 << al) as i16;
                            }
                        } else if ah == 0 {
                            decode_ac_first(
                                &mut br,
                                self.ac[ta].as_ref().unwrap(),
                                ss,
                                se,
                                al,
                                &mut self.eobrun,
                                blk,
                            )?;
                        } else {
                            decode_ac_refine(
                                &mut br,
                                self.ac[ta].as_ref(),
                                ss,
                                se,
                                al,
                                &mut self.eobrun,
                                blk,
                            )?;
                        }
                    }
                }
            }
            if br.insufficient {
                self.truncated = true;
                return err("jpeg", "insufficient data (truncated file)");
            }
            if stream && mx == mcus_x - 1 {
                for &(ci, _, _) in &sc {
                    let c = &mut f.comps[ci];
                    let rpm = if ns == 1 { 1 } else { c.v };
                    stream_mcu_row(c, my * rpm, rpm);
                }
            }
        }
        let mp = br.marker_pos();
        self.scan_ran_to_eof = !marker_follows(d, br.pos);
        Ok(mp)
    }
}

// Test hook: decode with the general (slow) path only, to compare against the fast path.
#[cfg(test)]
thread_local!(static NO_FAST_MCU: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

#[inline(always)]
fn fast_mcu_enabled() -> bool {
    #[cfg(test)]
    return !NO_FAST_MCU.with(|c| c.get());
    #[cfg(not(test))]
    true
}

/// `jpeg_natural_order` padded to 128 entries (index `k & 127` needs no bounds check)
const NATURAL128: [u8; 128] = {
    let mut t = [63u8; 128];
    let mut i = 0;
    while i < 64 {
        t[i] = NATURAL[i] as u8;
        i += 1;
    }
    t
};

/// Bit buffer of the fast path (kept in registers): the same accumulator layout as [`Bits`] (MSB first, `n`
/// valid bits).
struct FastBits<'a> {
    d: &'a [u8],
    pos: usize,
    acc: u64,
    n: u32,
}

impl FastBits<'_> {
    /// Fills to at least 57 bits exactly like [`Bits::fill`] does without a marker; `false` when an `FF` that is
    /// not a stuffed `FF 00` (a marker or fill bytes) or the end of the data would be read.
    #[inline(always)]
    fn fill(&mut self) -> bool {
        if self.pos + 8 <= self.d.len() {
            let k = (64 - self.n) / 8;
            let x = u64::from_be_bytes(self.d[self.pos..self.pos + 8].try_into().expect("8 bytes"));
            let keep = if k == 8 {
                u64::MAX
            } else {
                !(u64::MAX >> (8 * k))
            };
            let x = x & keep;
            let nx = !x & keep;
            if (nx.wrapping_sub(0x0101_0101_0101_0101) & !nx & 0x8080_8080_8080_8080) & keep == 0 {
                self.acc |= x >> self.n;
                self.n += 8 * k;
                self.pos += k as usize;
                return true;
            }
        }
        while self.n <= 56 {
            let Some(&b) = self.d.get(self.pos) else {
                return false;
            };
            if b == 0xff {
                if self.d.get(self.pos + 1) != Some(&0) {
                    return false;
                }
                self.pos += 2;
            } else {
                self.pos += 1;
            }
            self.acc |= (b as u64) << (56 - self.n);
            self.n += 8;
        }
        true
    }
    #[inline(always)]
    fn consume(&mut self, k: u32) {
        self.acc <<= k;
        self.n -= k;
    }
    /// `k` bits (1..=16); the buffer holds at least `k`
    #[inline(always)]
    fn take(&mut self, k: u32) -> u32 {
        let v = (self.acc >> (64 - k)) as u32;
        self.consume(k);
        v
    }
    /// Huffman symbol; the buffer holds at least 16 bits. Same result and errors as [`Bits::decode`].
    #[inline(always)]
    fn decode(&mut self, t: &HuffTable) -> Result<u32> {
        let e = t.look[(self.acc >> (64 - LOOK)) as usize];
        if e != 0 {
            self.consume((e >> 8) as u32);
            return Ok((e & 0xff) as u32);
        }
        let mut l = LOOK as usize + 1;
        while l <= 16 && (self.acc >> (64 - l)) as i32 > t.maxcode[l] {
            l += 1;
        }
        if l > 16 {
            return err("jpeg", "corrupt Huffman code");
        }
        let code = (self.acc >> (64 - l)) as i32;
        self.consume(l as u32);
        match t.huffval.get((code + t.valoffset[l]) as usize) {
            Some(&v) => Ok(v as u32),
            None => err("jpeg", "corrupt Huffman code"),
        }
    }
}

/// One sequential (baseline/extended) MCU on the fast path. `Ok(false)`: a marker or the end of the data came
/// within reach of the bit buffer; the caller restores the bit reader and DC predictors and decodes the MCU on
/// the general path (which then sees the same bits). Every error raised here is raised at the same bit position
/// by the general path too (no marker has been seen up to that point).
#[allow(clippy::too_many_arguments)]
fn mcu_fast(
    br: &mut Bits,
    f: &mut Frame,
    sc: &[(usize, usize, usize)],
    dct: &[Option<HuffTable>; 4],
    act: &[Option<HuffTable>; 4],
    mx: usize,
    my: usize,
) -> Result<bool> {
    let mut b = FastBits {
        d: br.d,
        pos: br.pos,
        acc: br.acc,
        n: br.n,
    };
    let ns = sc.len();
    for &(ci, td, ta) in sc {
        let (Some(dc), Some(ac)) = (dct[td].as_ref(), act[ta].as_ref()) else {
            return Ok(false);
        };
        let c = &mut f.comps[ci];
        let (bh_, bv_) = if ns == 1 { (1, 1) } else { (c.h, c.v) };
        for by in 0..bv_ {
            for bx in 0..bh_ {
                let (x, y) = if ns == 1 {
                    (mx, my)
                } else {
                    (mx * bh_ + bx, my * bv_ + by)
                };
                let off = ((y - c.coef_row0) * c.bw + x) * 64;
                let blk: &mut [i16; 64] = (&mut c.coefs[off..off + 64])
                    .try_into()
                    .expect("64 coefficients");
                if b.n < 32 && !b.fill() {
                    return Ok(false);
                }
                let s = b.decode(dc)?;
                if s > 15 {
                    return err("jpeg", "corrupt DC");
                }
                let diff = if s != 0 { extend(b.take(s), s) } else { 0 };
                c.dc_pred = c.dc_pred.wrapping_add(diff);
                blk[0] = c.dc_pred as i16;
                let mut k = 1usize;
                while k < 64 {
                    if b.n < 32 && !b.fill() {
                        return Ok(false);
                    }
                    let fe = ac.fast_ac[(b.acc >> (64 - AC_BITS)) as usize];
                    if fe != 0 {
                        b.consume((fe & 0xff) as u32);
                        if fe & (1 << 12) != 0 {
                            break;
                        }
                        // (ZRL writes a 0 at k + 15: a position not written before in this block)
                        k += ((fe >> 8) & 15) as usize;
                        blk[(NATURAL128[k & 127] & 63) as usize] = (fe >> 16) as i16;
                        k += 1;
                        continue;
                    }
                    let rs = b.decode(ac)?;
                    let (r, s) = (rs >> 4, rs & 15);
                    if s != 0 {
                        k += r as usize;
                        let v = extend(b.take(s), s);
                        blk[(NATURAL128[k & 127] & 63) as usize] = v as i16;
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
    }
    (br.pos, br.acc, br.n) = (b.pos, b.acc, b.n);
    Ok(true)
}

fn decode_block_seq(
    br: &mut Bits,
    dc: &HuffTable,
    ac: &HuffTable,
    pred: &mut i32,
    blk: &mut [i16],
) -> Result<()> {
    let s = br.decode(dc)? as u32;
    if s > 15 {
        return err("jpeg", "corrupt DC");
    }
    let diff = extend(br.get(s), s);
    *pred = pred.wrapping_add(diff);
    blk[0] = *pred as i16;
    let mut k = 1usize;
    while k < 64 {
        let rs = br.decode(ac)? as u32;
        let r = rs >> 4;
        let s = rs & 15;
        if s != 0 {
            k += r as usize;
            let v = extend(br.get(s), s);
            blk[NATURAL[k]] = v as i16;
        } else {
            if r != 15 {
                break;
            }
            k += 15;
        }
        k += 1;
    }
    Ok(())
}

fn decode_ac_first(
    br: &mut Bits,
    ac: &HuffTable,
    ss: usize,
    se: usize,
    al: u32,
    eobrun: &mut u32,
    blk: &mut [i16],
) -> Result<()> {
    if *eobrun > 0 {
        *eobrun -= 1;
        return Ok(());
    }
    let mut k = ss;
    while k <= se {
        let rs = br.decode(ac)? as u32;
        let r = rs >> 4;
        let s = rs & 15;
        if s != 0 {
            k += r as usize;
            let v = extend(br.get(s), s);
            blk[NATURAL[k]] = (v << al) as i16;
        } else if r == 15 {
            k += 15;
        } else {
            *eobrun = 1 << r;
            if r != 0 {
                *eobrun += br.get(r);
            }
            *eobrun -= 1;
            break;
        }
        k += 1;
    }
    Ok(())
}

/// [`decode_ac_refine`] on [`FastBits`] (libjpeg-turbo `decode_mcu_AC_refine`). `Ok(false)`: a marker or the
/// end of the data came within reach (the caller restores and uses the general path, which sees the same bits).
/// Same results and errors as [`decode_ac_refine`] otherwise.
fn refine_fast(
    b: &mut FastBits,
    ac: Option<&HuffTable>,
    ss: usize,
    se: usize,
    al: u32,
    eobrun: &mut u32,
    blk: &mut [i16; 64],
) -> Result<bool> {
    let p1: i16 = (1i32 << al) as i16;
    let m1: i16 = ((-1i32) << al) as i16;
    let mut k = ss;
    macro_rules! need {
        () => {
            if b.n < 32 && !b.fill() {
                return Ok(false);
            }
        };
    }
    // one correction bit for a nonzero coefficient
    macro_rules! refine {
        ($c:expr) => {{
            let c: &mut i16 = $c;
            if *c != 0 {
                need!();
                if b.take(1) != 0 && (*c & p1) == 0 {
                    *c = if *c >= 0 {
                        c.wrapping_add(p1)
                    } else {
                        c.wrapping_add(m1)
                    };
                }
            }
        }};
    }
    if *eobrun == 0 {
        let Some(ac) = ac else {
            return err("jpeg", "missing AC Huffman table");
        };
        while k <= se {
            need!();
            let rs = b.decode(ac)?;
            let mut r = (rs >> 4) as i32;
            let mut s = (rs & 15) as i32;
            if s != 0 {
                if s != 1 {
                    return err("jpeg", "corrupt AC refinement");
                }
                s = if b.take(1) != 0 { p1 as i32 } else { m1 as i32 };
            } else if r != 15 {
                let mut run = 1u32 << r;
                if r != 0 {
                    run += b.take(r as u32);
                }
                *eobrun = run;
                break;
            }
            loop {
                let c = &mut blk[(NATURAL128[k & 127] & 63) as usize];
                if *c != 0 {
                    refine!(c);
                } else {
                    r -= 1;
                    if r < 0 {
                        break;
                    }
                }
                k += 1;
                if k > se {
                    break;
                }
            }
            if s != 0 {
                blk[(NATURAL128[k & 127] & 63) as usize] = s as i16;
            }
            k += 1;
        }
    }
    if *eobrun > 0 {
        while k <= se {
            refine!(&mut blk[(NATURAL128[k & 127] & 63) as usize]);
            k += 1;
        }
        *eobrun -= 1;
    }
    Ok(true)
}

fn decode_ac_refine(
    br: &mut Bits,
    ac: Option<&HuffTable>,
    ss: usize,
    se: usize,
    al: u32,
    eobrun: &mut u32,
    blk: &mut [i16],
) -> Result<()> {
    let p1: i16 = (1i32 << al) as i16;
    let m1: i16 = ((-1i32) << al) as i16;
    let mut k = ss;
    let refine = |br: &mut Bits, c: &mut i16| {
        if *c != 0 && br.bit() != 0 && (*c & p1) == 0 {
            if *c >= 0 {
                *c = c.wrapping_add(p1);
            } else {
                *c = c.wrapping_add(m1);
            }
        }
    };
    if *eobrun == 0 {
        let Some(ac) = ac else {
            return err("jpeg", "missing AC Huffman table");
        };
        while k <= se {
            let rs = br.decode(ac)? as u32;
            let mut r = (rs >> 4) as i32;
            let mut s = (rs & 15) as i32;
            if s != 0 {
                if s != 1 {
                    return err("jpeg", "corrupt AC refinement");
                }
                s = if br.bit() != 0 { p1 as i32 } else { m1 as i32 };
            } else if r != 15 {
                *eobrun = 1 << r;
                if r != 0 {
                    *eobrun += br.get(r as u32);
                }
                break;
            }
            loop {
                let c = &mut blk[NATURAL[k]];
                if *c != 0 {
                    refine(br, c);
                } else {
                    r -= 1;
                    if r < 0 {
                        break;
                    }
                }
                k += 1;
                if k > se {
                    break;
                }
            }
            if s != 0 {
                blk[NATURAL[k]] = s as i16;
            }
            k += 1;
        }
    }
    if *eobrun > 0 {
        while k <= se {
            refine(br, &mut blk[NATURAL[k]]);
            k += 1;
        }
        *eobrun -= 1;
    }
    Ok(())
}

// ------------------------------------------------------------------ arithmetic coding (jdarith.c)
/// libjpeg-turbo `jpeg_aritab` (QM coder probability table, T.81 Table D.2):
/// `Qe << 16 | Next_Index_MPS << 8 | Switch_MPS << 7 | Next_Index_LPS` (dumped from the installed library).
const ARITAB: [u32; 114] = [
    0x5a1d0181, 0x2586020e, 0x11140310, 0x080b0412, 0x03d80514, 0x01da0617, 0x00e50719, 0x006f081c,
    0x0036091e, 0x001a0a21, 0x000d0b23, 0x00060c09, 0x00030d0a, 0x00010d0c, 0x5a7f0f8f, 0x3f251024,
    0x2cf21126, 0x207c1227, 0x17b91328, 0x1182142a, 0x0cef152b, 0x09a1162d, 0x072f172e, 0x055c1830,
    0x04061931, 0x03031a33, 0x02401b34, 0x01b11c36, 0x01441d38, 0x00f51e39, 0x00b71f3b, 0x008a203c,
    0x0068213e, 0x004e223f, 0x003b2320, 0x002c0921, 0x5ae125a5, 0x484c2640, 0x3a0d2741, 0x2ef12843,
    0x261f2944, 0x1f332a45, 0x19a82b46, 0x15182c48, 0x11772d49, 0x0e742e4a, 0x0bfb2f4b, 0x09f8304d,
    0x0861314e, 0x0706324f, 0x05cd3330, 0x04de3432, 0x040f3532, 0x03633633, 0x02d43734, 0x025c3835,
    0x01f83936, 0x01a43a37, 0x01603b38, 0x01253c39, 0x00f63d3a, 0x00cb3e3b, 0x00ab3f3d, 0x008f203d,
    0x5b1241c1, 0x4d044250, 0x412c4351, 0x37d84452, 0x2fe84553, 0x293c4654, 0x23794756, 0x1edf4857,
    0x1aa94957, 0x174e4a48, 0x14244b48, 0x119c4c4a, 0x0f6b4d4a, 0x0d514e4b, 0x0bb64f4d, 0x0a40304d,
    0x583251d0, 0x4d1c5258, 0x438e5359, 0x3bdd545a, 0x34ee555b, 0x2eae565c, 0x299a575d, 0x25164756,
    0x557059d8, 0x4ca95a5f, 0x44d95b60, 0x3e225c61, 0x38245d63, 0x32b45e63, 0x2e17565d, 0x56a860df,
    0x4f466165, 0x47e56266, 0x41cf6367, 0x3c3d6468, 0x375e5d63, 0x52316669, 0x4c0f676a, 0x4639686b,
    0x415e6367, 0x56276ae9, 0x50e76b6c, 0x4b85676d, 0x55976d6e, 0x504f6b6f, 0x5a106fee, 0x55226d70,
    0x59eb6ff0, 0x5a1d7171,
];

struct Scan<'a> {
    sc: &'a [(usize, usize, usize)],
    ss: usize,
    se: usize,
    ah: u32,
    al: u32,
    mcus_x: usize,
    mcus_y: usize,
    restart: usize,
}

struct Arith<'a> {
    d: &'a [u8],
    pos: usize,
    c: i64,
    a: i64,
    ct: i32,
    /// position of the FF byte of the marker read (but not processed)
    marker: Option<usize>,
    eof: bool,
}

impl Arith<'_> {
    fn reset(&mut self) {
        self.c = 0;
        self.a = 0;
        self.ct = -16;
    }
    fn byte(&mut self) -> i64 {
        if self.pos >= self.d.len() {
            self.eof = true; // libjpeg: sahte EOI + JWRN_JPEG_EOF
            return 0;
        }
        self.pos += 1;
        self.d[self.pos - 1] as i64
    }
    /// `arith_decode`
    fn decode(&mut self, st: &mut u8) -> u32 {
        while self.a < 0x8000 {
            self.ct -= 1;
            if self.ct < 0 {
                let data = if self.marker.is_some() || self.eof {
                    0
                } else {
                    let start = self.pos;
                    let mut data = self.byte();
                    if data == 0xff {
                        loop {
                            data = self.byte();
                            if data != 0xff || self.eof {
                                break;
                            }
                        }
                        if data == 0 && !self.eof {
                            data = 0xff;
                        } else {
                            self.marker = Some(start);
                            data = 0;
                        }
                    }
                    data
                };
                self.c = (self.c << 8) | data;
                self.ct += 8;
                if self.ct < 0 {
                    self.ct += 1;
                    if self.ct == 0 {
                        self.a = 0x8000;
                    }
                }
            }
            self.a <<= 1;
        }
        let sv = *st as u32;
        let mut qe = ARITAB[(sv & 0x7f) as usize] as i64;
        let nl = (qe & 0xff) as u32;
        qe >>= 8;
        let nm = (qe & 0xff) as u32;
        qe >>= 8;
        let mut sv = sv;
        let temp = self.a - qe;
        self.a = temp;
        let temp = temp << self.ct;
        if self.c >= temp {
            self.c -= temp;
            if self.a < qe {
                self.a = qe;
                *st = ((sv & 0x80) ^ nm) as u8;
            } else {
                self.a = qe;
                *st = ((sv & 0x80) ^ nl) as u8;
                sv ^= 0x80;
            }
        } else if self.a < 0x8000 {
            if self.a < qe {
                *st = ((sv & 0x80) ^ nl) as u8;
                sv ^= 0x80;
            } else {
                *st = ((sv & 0x80) ^ nm) as u8;
            }
        }
        sv >> 7
    }
    /// Position of the marker after the scan (if not read, it is searched for ahead, skipping FF00).
    fn marker_pos(&self) -> usize {
        if let Some(p) = self.marker {
            return p;
        }
        let mut p = self.pos;
        while p + 1 < self.d.len() {
            if self.d[p] == 0xff && self.d[p + 1] != 0 && self.d[p + 1] != 0xff {
                return p;
            }
            p += 1;
        }
        self.d.len()
    }
}

/// Magnitude category + magnitude bits (Figure F.23/F.24); `None` on overflow (JWRN_ARITH_BAD_CODE).
fn arith_magnitude(
    ar: &mut Arith,
    stats: &mut [u8],
    mut st: usize,
    first: usize,
    big: usize,
    ac: bool,
) -> Option<i32> {
    let mut m: i32 = ar.decode(&mut stats[st]) as i32;
    if m != 0 {
        let enter = if ac {
            ar.decode(&mut stats[st]) != 0
        } else {
            true
        };
        if enter {
            if ac {
                m <<= 1;
                st = big;
            } else {
                st = first;
            }
            while ar.decode(&mut stats[st]) != 0 {
                m <<= 1;
                if m == 0x8000 {
                    return None;
                }
                st += 1;
            }
        }
    }
    let mut v = m;
    st += 14;
    let mut mm = m;
    loop {
        mm >>= 1;
        if mm == 0 {
            break;
        }
        if ar.decode(&mut stats[st]) != 0 {
            v |= mm;
        }
    }
    Some(v)
}

fn arith_scan(
    d: &[u8],
    start: usize,
    f: &mut Frame,
    s: &Scan,
    dac: (&[u8; 16], &[u8; 16], &[u8; 16]),
) -> Result<usize> {
    let (dac_l, dac_u, dac_k) = dac;
    let bad = || err::<usize>("jpeg", "corrupt arithmetic code");
    let mut ar = Arith {
        d,
        pos: start,
        c: 0,
        a: 0,
        ct: -16,
        marker: None,
        eof: false,
    };
    let mut dc_stats = vec![[0u8; 64]; 16];
    let mut ac_stats = vec![[0u8; 256]; 16];
    let mut fixed = 113u8;
    let nsc = s.sc.len();
    let mut last_dc = [0i32; 4];
    let mut dc_ctx = [0usize; 4];
    let dc_scan = !f.progressive || (s.ss == 0 && s.ah == 0);
    let ac_scan = !f.progressive || s.ss != 0;
    let reset_stats = |dc_stats: &mut Vec<[u8; 64]>,
                       ac_stats: &mut Vec<[u8; 256]>,
                       last_dc: &mut [i32; 4],
                       dc_ctx: &mut [usize; 4]| {
        for (i, &(_, td, ta)) in s.sc.iter().enumerate() {
            if dc_scan {
                dc_stats[td] = [0; 64];
                last_dc[i] = 0;
                dc_ctx[i] = 0;
            }
            if ac_scan {
                ac_stats[ta] = [0; 256];
            }
        }
    };
    reset_stats(&mut dc_stats, &mut ac_stats, &mut last_dc, &mut dc_ctx);
    let mut restarts_to_go = s.restart;
    let mut next_rst = 0u8;
    let (p1, m1): (i16, i16) = ((1i32 << s.al) as i16, ((-1i32) << s.al) as i16);
    for mcu in 0..s.mcus_x * s.mcus_y {
        if s.restart != 0 {
            if restarts_to_go == 0 {
                // process_restart: RSTn (garbage bytes in between = warning -> Leptonica error)
                let mp = ar.marker_pos();
                if ar.marker.is_none() && mp != ar.pos {
                    return err("jpeg", "extra byte before RST");
                }
                let mut q = mp;
                while q < d.len() && d[q] == 0xff {
                    q += 1;
                }
                if q >= d.len() || d[q] != 0xd0 + next_rst {
                    return err("jpeg", "missing expected RST marker");
                }
                ar = Arith {
                    d,
                    pos: q + 1,
                    c: 0,
                    a: 0,
                    ct: -16,
                    marker: None,
                    eof: false,
                };
                ar.reset();
                next_rst = (next_rst + 1) & 7;
                reset_stats(&mut dc_stats, &mut ac_stats, &mut last_dc, &mut dc_ctx);
                restarts_to_go = s.restart;
            }
            restarts_to_go -= 1;
        }
        let (mx, my) = (mcu % s.mcus_x, mcu / s.mcus_x);
        for (si, &(ci, td, ta)) in s.sc.iter().enumerate() {
            let (bh_, bv_) = if nsc == 1 {
                (1, 1)
            } else {
                (f.comps[ci].h, f.comps[ci].v)
            };
            for by in 0..bv_ {
                for bx in 0..bh_ {
                    let (x, y) = if nsc == 1 {
                        (mx, my)
                    } else {
                        (mx * bh_ + bx, my * bv_ + by)
                    };
                    let c = &mut f.comps[ci];
                    let off = (y * c.bw + x) * 64;
                    let blk: &mut [i16] = &mut c.coefs[off..off + 64];
                    if dc_scan {
                        // DC (sequential and the first progressive scan)
                        let stats = &mut dc_stats[td];
                        let st0 = dc_ctx[si];
                        if ar.decode(&mut stats[st0]) == 0 {
                            dc_ctx[si] = 0;
                        } else {
                            let sign = ar.decode(&mut stats[st0 + 1]) as usize;
                            let st = st0 + 2 + sign;
                            let Some(mut v) = arith_magnitude(&mut ar, stats, st, 20, 0, false)
                            else {
                                return bad();
                            };
                            // dc_context conditioning category (m = the highest bit of v)
                            let m = if v == 0 {
                                0
                            } else {
                                1 << (31 - (v as u32).leading_zeros())
                            };
                            dc_ctx[si] = if m < (1i32 << dac_l[td]) >> 1 {
                                0
                            } else if m > (1i32 << dac_u[td]) >> 1 {
                                12 + sign * 4
                            } else {
                                4 + sign * 4
                            };
                            v += 1;
                            if sign != 0 {
                                v = -v;
                            }
                            last_dc[si] = (last_dc[si] + v) & 0xffff;
                        }
                        if f.progressive {
                            blk[0] = ((last_dc[si] as u32) << s.al) as i16;
                        } else {
                            blk[0] = last_dc[si] as i16;
                        }
                    } else if f.progressive && s.ss == 0 {
                        // DC refinement
                        if ar.decode(&mut fixed) != 0 {
                            blk[0] |= p1;
                        }
                    }
                    if !f.progressive {
                        // sequential AC
                        let stats = &mut ac_stats[ta];
                        let mut k = 0usize;
                        loop {
                            let mut st = 3 * k;
                            if ar.decode(&mut stats[st]) != 0 {
                                break;
                            }
                            loop {
                                k += 1;
                                if ar.decode(&mut stats[st + 1]) != 0 {
                                    break;
                                }
                                st += 3;
                                if k >= 63 {
                                    return bad();
                                }
                            }
                            let sign = ar.decode(&mut fixed);
                            let big = if k <= dac_k[ta] as usize { 189 } else { 217 };
                            let Some(mut v) = arith_magnitude(&mut ar, stats, st + 2, 0, big, true)
                            else {
                                return bad();
                            };
                            v += 1;
                            if sign != 0 {
                                v = -v;
                            }
                            blk[NATURAL[k]] = v as i16;
                            if k >= 63 {
                                break;
                            }
                        }
                    } else if s.ss != 0 && s.ah == 0 {
                        // first AC scan
                        let stats = &mut ac_stats[ta];
                        let mut k = s.ss;
                        while k <= s.se {
                            let mut st = 3 * (k - 1);
                            if ar.decode(&mut stats[st]) != 0 {
                                break;
                            }
                            while ar.decode(&mut stats[st + 1]) == 0 {
                                st += 3;
                                k += 1;
                                if k > s.se {
                                    return bad();
                                }
                            }
                            let sign = ar.decode(&mut fixed);
                            let big = if k <= dac_k[ta] as usize { 189 } else { 217 };
                            let Some(mut v) = arith_magnitude(&mut ar, stats, st + 2, 0, big, true)
                            else {
                                return bad();
                            };
                            v += 1;
                            if sign != 0 {
                                v = -v;
                            }
                            blk[NATURAL[k]] = ((v as u32) << s.al) as i16;
                            k += 1;
                        }
                    } else if s.ss != 0 {
                        // AC refinement
                        let stats = &mut ac_stats[ta];
                        let mut kex = s.se;
                        while kex > 0 && blk[NATURAL[kex]] == 0 {
                            kex -= 1;
                        }
                        let mut k = s.ss;
                        while k <= s.se {
                            let mut st = 3 * (k - 1);
                            if k > kex && ar.decode(&mut stats[st]) != 0 {
                                break;
                            }
                            loop {
                                let c = &mut blk[NATURAL[k]];
                                if *c != 0 {
                                    if ar.decode(&mut stats[st + 2]) != 0 {
                                        *c = if *c < 0 {
                                            c.wrapping_add(m1)
                                        } else {
                                            c.wrapping_add(p1)
                                        };
                                    }
                                    break;
                                }
                                if ar.decode(&mut stats[st + 1]) != 0 {
                                    *c = if ar.decode(&mut fixed) != 0 { m1 } else { p1 };
                                    break;
                                }
                                st += 3;
                                k += 1;
                                if k > s.se {
                                    return bad();
                                }
                            }
                            k += 1;
                        }
                    }
                }
            }
        }
        if ar.eof {
            return err("jpeg", "insufficient data (truncated file)");
        }
    }
    Ok(ar.marker_pos())
}

// ------------------------------------------------------------------ lossless JPEG (jdlhuff.c, jddiffct.c, jdlossls.c)
/// Lossless Huffman scan: decodes the differences, reconstructs them with the predictor per iMCU row
/// (jddiffct `decompress_data`) and shifts left by `Al`, truncating to 8 bits. At the start of a scan and after every
/// restart (RSTn) the first row uses the "first row" predictor (2^(P-Pt-1), then horizontal).
fn lossless_scan(
    d: &[u8],
    start: usize,
    f: &mut Frame,
    s: &Scan,
    dc: &[Option<HuffTable>; 4],
) -> Result<usize> {
    let nsc = s.sc.len();
    // per-component difference plane (MCU padded)
    let mut diffs: Vec<(usize, Vec<i32>)> = Vec::with_capacity(nsc);
    for &(ci, _, _) in s.sc {
        let c = &f.comps[ci];
        let bw = if nsc == 1 { c.wib } else { f.mcux * c.h };
        let bh = if nsc == 1 { c.hib } else { f.mcuy * c.v };
        diffs.push((bw, super::try_zeroed("jpeg", bw * bh)?));
    }
    let mut restart_row = vec![false; s.mcus_y];
    let mut br = Bits::new(d, start);
    let mut restarts_to_go = s.restart;
    let mut next_rst = 0u8;
    for mcu in 0..s.mcus_x * s.mcus_y {
        let (mx, my) = (mcu % s.mcus_x, mcu / s.mcus_x);
        if s.restart != 0 {
            if restarts_to_go == 0 {
                let mp = br.marker_pos();
                let mut q = mp;
                while q < d.len() && d[q] == 0xff {
                    q += 1;
                }
                if mp >= d.len() || q >= d.len() || d[q] != 0xd0 + next_rst || br.insufficient {
                    return err("jpeg", "missing expected RST marker");
                }
                br = Bits::new(d, q + 1);
                next_rst = (next_rst + 1) & 7;
                restarts_to_go = s.restart;
                restart_row[my] = true;
            }
            restarts_to_go -= 1;
        }
        for (si, &(ci, td, _)) in s.sc.iter().enumerate() {
            let (bh_, bv_) = if nsc == 1 {
                (1, 1)
            } else {
                (f.comps[ci].h, f.comps[ci].v)
            };
            let t = dc[td].as_ref().unwrap();
            let (bw, plane) = &mut diffs[si];
            for by in 0..bv_ {
                for bx in 0..bh_ {
                    let (x, y) = if nsc == 1 {
                        (mx, my)
                    } else {
                        (mx * bh_ + bx, my * bv_ + by)
                    };
                    let sz = br.decode(t)? as u32;
                    let diff = match sz {
                        0 => 0,
                        16 => 32768,
                        1..=15 => extend(br.get(sz), sz),
                        _ => return err("jpeg", "corrupt lossless difference"),
                    };
                    plane[y * *bw + x] = diff;
                }
            }
        }
        if br.insufficient {
            return err("jpeg", "insufficient data (truncated file)");
        }
    }
    // undoing the differencing
    let initial = 1i32 << (8 - s.al - 1);
    for (si, &(ci, _, _)) in s.sc.iter().enumerate() {
        let c = &mut f.comps[ci];
        let (bw, plane) = &diffs[si];
        let (dw, dh) = (c.dw, c.dh);
        // iMCU row: 1 MCU row in a multi-scan (v sample rows), v MCU rows in a single scan
        let group = c.v;
        let mut undiff: Vec<i32> = super::try_zeroed("jpeg", dw * dh)?;
        let mut first_pending = true;
        for g in 0..dh.div_ceil(group) {
            let rows_mcu = if nsc == 1 {
                g * group..((g + 1) * group).min(s.mcus_y)
            } else {
                g..g + 1
            };
            if rows_mcu
                .clone()
                .any(|r| r < restart_row.len() && restart_row[r])
            {
                first_pending = true;
            }
            for r in g * group..((g + 1) * group).min(dh) {
                let dr = &plane[r * bw..r * bw + dw];
                let (prev, cur) = undiff.split_at_mut(r * dw);
                let cur = &mut cur[..dw];
                if first_pending {
                    let mut ra = (dr[0] + initial) & 0xffff;
                    cur[0] = ra;
                    for x in 1..dw {
                        ra = (dr[x] + ra) & 0xffff;
                        cur[x] = ra;
                    }
                    first_pending = false;
                } else {
                    let pr = &prev[(r - 1) * dw..r * dw];
                    let mut rb = pr[0];
                    let mut ra = (dr[0] + rb) & 0xffff;
                    cur[0] = ra;
                    for x in 1..dw {
                        let rc = rb;
                        rb = pr[x];
                        let p = match s.ss {
                            1 => ra,
                            2 => rb,
                            3 => rc,
                            4 => ra + rb - rc,
                            5 => ra + ((rb - rc) >> 1),
                            6 => rb + ((ra - rc) >> 1),
                            _ => (ra + rb) >> 1,
                        };
                        ra = (dr[x] + p) & 0xffff;
                        cur[x] = ra;
                    }
                }
            }
        }
        for (o, &v) in c.lsamp.iter_mut().zip(&undiff) {
            *o = (v << s.al) as u8;
        }
        c.quant = Some([1; 64]); // "scanned" flag
    }
    Ok(br.marker_pos())
}

// ------------------------------------------------------------------ IDCT (jidctint.c jpeg_idct_islow)
/// The C `jpeg_idct_islow` (other targets; on aarch64/x86-64 the reference for the SIMD ports' tests)
#[cfg_attr(any(target_arch = "aarch64", target_arch = "x86_64"), allow(dead_code))]
mod c_idct {
    const CONST_BITS: i32 = 13;
    const PASS1_BITS: i32 = 2;
    const FIX_0_298631336: i64 = 2446;
    const FIX_0_390180644: i64 = 3196;
    const FIX_0_541196100: i64 = 4433;
    const FIX_0_765366865: i64 = 6270;
    const FIX_0_899976223: i64 = 7373;
    const FIX_1_175875602: i64 = 9633;
    const FIX_1_501321110: i64 = 12299;
    const FIX_1_847759065: i64 = 15137;
    const FIX_1_961570560: i64 = 16069;
    const FIX_2_053119869: i64 = 16819;
    const FIX_2_562915447: i64 = 20995;
    const FIX_3_072711026: i64 = 25172;

    #[inline]
    fn descale(x: i64, n: i32) -> i64 {
        (x + (1i64 << (n - 1))) >> n
    }

    /// Post-IDCT range limiting (`IDCT_range_limit` table, `& RANGE_MASK`).
    #[inline]
    fn idct_limit(x: i64) -> u8 {
        let i = (x & 1023) as i32;
        if i < 128 {
            (i + 128) as u8
        } else if i < 512 {
            255
        } else if i < 896 {
            0
        } else {
            (i - 896) as u8
        }
    }

    pub(super) fn idct_islow(coef: &[i16], q: &[u16; 64], out: &mut [u8], stride: usize) {
        let mut ws = [0i32; 64];
        for c in 0..8 {
            let inp = |k: usize| coef[k * 8 + c] as i64 * q[k * 8 + c] as i64;
            if (1..8).all(|k| coef[k * 8 + c] == 0) {
                let dc = (inp(0) << PASS1_BITS) as i32;
                for k in 0..8 {
                    ws[k * 8 + c] = dc;
                }
                continue;
            }
            let z2 = inp(2);
            let z3 = inp(6);
            let z1 = (z2 + z3) * FIX_0_541196100;
            let tmp2 = z1 + z3 * -FIX_1_847759065;
            let tmp3 = z1 + z2 * FIX_0_765366865;
            let z2 = inp(0);
            let z3 = inp(4);
            let tmp0 = (z2 + z3) << CONST_BITS;
            let tmp1 = (z2 - z3) << CONST_BITS;
            let tmp10 = tmp0 + tmp3;
            let tmp13 = tmp0 - tmp3;
            let tmp11 = tmp1 + tmp2;
            let tmp12 = tmp1 - tmp2;
            let (mut t0, mut t1, mut t2, mut t3) = (inp(7), inp(5), inp(3), inp(1));
            let z1 = t0 + t3;
            let z2 = t1 + t2;
            let z3 = t0 + t2;
            let z4 = t1 + t3;
            let z5 = (z3 + z4) * FIX_1_175875602;
            t0 *= FIX_0_298631336;
            t1 *= FIX_2_053119869;
            t2 *= FIX_3_072711026;
            t3 *= FIX_1_501321110;
            let z1 = z1 * -FIX_0_899976223;
            let z2 = z2 * -FIX_2_562915447;
            let z3 = z3 * -FIX_1_961570560 + z5;
            let z4 = z4 * -FIX_0_390180644 + z5;
            t0 += z1 + z3;
            t1 += z2 + z4;
            t2 += z2 + z3;
            t3 += z1 + z4;
            let n = CONST_BITS - PASS1_BITS;
            ws[c] = descale(tmp10 + t3, n) as i32;
            ws[7 * 8 + c] = descale(tmp10 - t3, n) as i32;
            ws[8 + c] = descale(tmp11 + t2, n) as i32;
            ws[6 * 8 + c] = descale(tmp11 - t2, n) as i32;
            ws[2 * 8 + c] = descale(tmp12 + t1, n) as i32;
            ws[5 * 8 + c] = descale(tmp12 - t1, n) as i32;
            ws[3 * 8 + c] = descale(tmp13 + t0, n) as i32;
            ws[4 * 8 + c] = descale(tmp13 - t0, n) as i32;
        }
        let n = CONST_BITS + PASS1_BITS + 3;
        for r in 0..8 {
            let w = &ws[r * 8..r * 8 + 8];
            let o = &mut out[r * stride..r * stride + 8];
            if w[1..].iter().all(|&v| v == 0) {
                let v = idct_limit(descale(w[0] as i64, PASS1_BITS + 3));
                o.fill(v);
                continue;
            }
            let z2 = w[2] as i64;
            let z3 = w[6] as i64;
            let z1 = (z2 + z3) * FIX_0_541196100;
            let tmp2 = z1 + z3 * -FIX_1_847759065;
            let tmp3 = z1 + z2 * FIX_0_765366865;
            let tmp0 = (w[0] as i64 + w[4] as i64) << CONST_BITS;
            let tmp1 = (w[0] as i64 - w[4] as i64) << CONST_BITS;
            let tmp10 = tmp0 + tmp3;
            let tmp13 = tmp0 - tmp3;
            let tmp11 = tmp1 + tmp2;
            let tmp12 = tmp1 - tmp2;
            let (mut t0, mut t1, mut t2, mut t3) =
                (w[7] as i64, w[5] as i64, w[3] as i64, w[1] as i64);
            let z1 = t0 + t3;
            let z2 = t1 + t2;
            let z3 = t0 + t2;
            let z4 = t1 + t3;
            let z5 = (z3 + z4) * FIX_1_175875602;
            t0 *= FIX_0_298631336;
            t1 *= FIX_2_053119869;
            t2 *= FIX_3_072711026;
            t3 *= FIX_1_501321110;
            let z1 = z1 * -FIX_0_899976223;
            let z2 = z2 * -FIX_2_562915447;
            let z3 = z3 * -FIX_1_961570560 + z5;
            let z4 = z4 * -FIX_0_390180644 + z5;
            t0 += z1 + z3;
            t1 += z2 + z4;
            t2 += z2 + z3;
            t3 += z1 + z4;
            o[0] = idct_limit(descale(tmp10 + t3, n));
            o[7] = idct_limit(descale(tmp10 - t3, n));
            o[1] = idct_limit(descale(tmp11 + t2, n));
            o[6] = idct_limit(descale(tmp11 - t2, n));
            o[2] = idct_limit(descale(tmp12 + t1, n));
            o[5] = idct_limit(descale(tmp12 - t1, n));
            o[3] = idct_limit(descale(tmp13 + t0, n));
            o[4] = idct_limit(descale(tmp13 - t0, n));
        }
    }
}
#[cfg_attr(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    allow(unused_imports)
)]
use c_idct::idct_islow;

// ---------------------------------------------------------- IDCT: platform dispatch
//
// libjpeg-turbo runs its SIMD `jpeg_idct_islow` on aarch64 (Neon) and x86-64 (SSE2/AVX2); `jpeg_idct.rs`
// ports those kernels (bit-identical to the C code for valid data, differing from it only for extreme
// coefficients — see there). Other targets use the C version above.

/// IDCT of `n` consecutive blocks (`coefs`, 64 each) into 8 rows at `out` (`stride` apart), 8 columns per block.
///
/// # Safety
/// `out` must be valid for writes of 8 rows of `8 * n` bytes at `stride`.
unsafe fn idct_block_row(
    coefs: &[i16],
    qs: &[i16; 64],
    q: &[u16; 64],
    out: *mut u8,
    stride: usize,
    n: usize,
) {
    let _ = (qs, q);
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        #[target_feature(enable = "avx2")]
        unsafe fn row_avx2(coefs: &[i16], qs: &[i16; 64], out: *mut u8, stride: usize, n: usize) {
            for (bx, blk) in coefs[..n * 64].chunks_exact(64).enumerate() {
                // SAFETY: caller contract of `idct_block_row`; AVX2 verified
                unsafe { idct::avx2::idct(blk.as_ptr(), qs.as_ptr(), out.add(bx * 8), stride) };
            }
        }
        // SAFETY: AVX2 verified at runtime; the rest is the caller's contract
        return unsafe { row_avx2(coefs, qs, out, stride, n) };
    }
    for (bx, blk) in coefs[..n * 64].chunks_exact(64).enumerate() {
        #[cfg(target_arch = "aarch64")]
        // SAFETY: 64 coefficients and quantizers; `out` per the contract
        unsafe {
            idct::neon::idct(blk.as_ptr(), qs.as_ptr(), out.add(bx * 8), stride)
        };
        #[cfg(target_arch = "x86_64")]
        // SAFETY: as above; SSE2 is part of the x86-64 baseline
        unsafe {
            idct::sse2::idct(blk.as_ptr(), qs.as_ptr(), out.add(bx * 8), stride)
        };
        #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
        {
            let mut tmp = [0u8; 64];
            idct_islow(blk, q, &mut tmp, 8);
            for r in 0..8 {
                // SAFETY: `out` per the contract
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        tmp.as_ptr().add(r * 8),
                        out.add(r * stride + bx * 8),
                        8,
                    )
                };
            }
        }
    }
}

/// IDCT of the real blocks `by0..by1` of one component; `plane` is the band starting at block row `by0`.
fn idct_rows(c: &Comp, q: &[u16; 64], plane: &mut [u8], stride: usize, by0: usize, by1: usize) {
    // ISLOW_MULT_TYPE is `short` in SIMD builds of libjpeg-turbo
    let qs: [i16; 64] = q.map(|v| v as i16);
    for by in by0..by1 {
        let out = &mut plane[(by - by0) * 8 * stride..];
        assert!(out.len() >= 7 * stride + c.wib * 8 && stride >= c.wib * 8);
        let row = &c.coefs[by * c.bw * 64..];
        // SAFETY: 8 rows of `wib * 8` bytes at `stride` (asserted above)
        unsafe { idct_block_row(row, &qs, q, out.as_mut_ptr(), stride, c.wib) };
    }
}

/// Single-scan streaming: IDCT of block rows `r0..r0 + rpm` (those below `hib`) held in `coefs`, appended to
/// `plane`; the row buffer is cleared for the next MCU row (libjpeg zeroes each MCU before decoding it).
fn stream_mcu_row(c: &mut Comp, r0: usize, rpm: usize) {
    let q = c
        .quant
        .expect("quantization table latched at the scan start");
    let qs: [i16; 64] = q.map(|v| v as i16);
    let (stride, wib) = (c.pstride, c.wib);
    for by in r0..(r0 + rpm).min(c.hib) {
        c.plane.reserve(8 * stride);
        let len = c.plane.len();
        let spare = c.plane.spare_capacity_mut();
        assert!(spare.len() >= 8 * stride && stride == wib * 8);
        // SAFETY: 8 rows of `wib * 8 == stride` bytes = the first `8 * stride` bytes of the spare capacity, all of
        // which the kernels write before `set_len`
        unsafe {
            idct_block_row(
                &c.coefs[(by - r0) * c.bw * 64..],
                &qs,
                &q,
                spare.as_mut_ptr() as *mut u8,
                stride,
                wib,
            );
            c.plane.set_len(len + 8 * stride);
        }
    }
    c.coefs[..rpm * c.bw * 64].fill(0);
}

/// Component IDCT. Block rows are independent of each other: large planes are split into horizontal bands
/// across threads (each band writes its own rows; the result is identical to sequential execution). The thread
/// count follows the page policy (`compat::adapter::page_threads`: `TESSEROXIDE_THREADS` / `OMP_THREAD_LIMIT` /
/// core count).
fn idct_component(c: &Comp, q: &[u16; 64], plane: &mut [u8], stride: usize) {
    let rows = c.hib;
    let threads = if rows * c.wib >= 8192 {
        crate::compat::adapter::page_threads().min(rows / 16).max(1)
    } else {
        1
    };
    if threads <= 1 {
        return idct_rows(c, q, plane, stride, 0, rows);
    }
    let per = rows.div_ceil(threads);
    std::thread::scope(|sc| {
        for (i, band) in plane.chunks_mut(per * 8 * stride).enumerate() {
            let by0 = i * per;
            if by0 >= rows {
                break;
            }
            let by1 = (by0 + per).min(rows);
            sc.spawn(move || {
                crate::platform::worker_qos();
                idct_rows(c, q, band, stride, by0, by1)
            });
        }
    });
}

// ------------------------------------------------------------------ upsampling (jdsample.c)
/// One component after IDCT at its own resolution, and how `jdsample.c` enlarges its valid region
/// (`dw` x `dh`) to the output size (`dw*hx` x `dh*vx`); upsampled one output row at a time.
struct CompPlane {
    data: Vec<u8>,
    stride: usize,
    dw: usize,
    dh: usize,
    hx: usize,
    vx: usize,
    /// `do_fancy_upsampling && min_DCT_scaled_size > 1` (false in lossless mode: copy only)
    fancy: bool,
}

impl CompPlane {
    /// Output row `y` (`dw * hx` samples). `buf` holds the upsampled row, `cs` is scratch.
    fn row<'a>(&'a self, y: usize, buf: &'a mut Vec<u8>, cs: &mut Vec<u16>) -> &'a [u8] {
        let (dw, dh, hx, vx) = (self.dw, self.dh, self.hx, self.vx);
        let row = |y: usize| &self.data[y * self.stride..y * self.stride + dw];
        // context row: repeated at the edges (jdmainct.c)
        let rowc = |y: isize| row(y.clamp(0, dh as isize - 1) as usize);
        if hx == 1 && vx == 1 {
            return row(y);
        }
        let ow = dw * hx;
        buf.resize(ow, 0);
        let out = &mut buf[..ow];
        let fancy_h = self.fancy && dw > 2;
        if hx == 2 && vx == 1 && fancy_h {
            h2v1_fancy(row(y), out);
        } else if hx == 1 && vx == 2 && self.fancy {
            // h1v2_fancy_upsample (libjpeg-turbo; no width condition)
            let (yy, v) = (y / 2, y % 2);
            let (near, bias) = if v == 0 {
                (rowc(yy as isize - 1), 1)
            } else {
                (rowc(yy as isize + 1), 2)
            };
            for ((o, &a), &b) in out.iter_mut().zip(row(yy)).zip(near) {
                *o = ((a as u16 * 3 + b as u16 + bias) >> 2) as u8;
            }
        } else if hx == 2 && vx == 2 && fancy_h {
            let (yy, v) = (y / 2, y % 2);
            let near = if v == 0 {
                rowc(yy as isize - 1)
            } else {
                rowc(yy as isize + 1)
            };
            h2v2_fancy_row(row(yy), near, out, cs);
        } else {
            // int_upsample / h2v1_upsample / h2v2_upsample: copy
            for (o, &v) in out.chunks_exact_mut(hx).zip(row(y / vx)) {
                o.fill(v);
            }
        }
        &buf[..ow]
    }
}

/// `h2v1_fancy_upsample`. The inner loop reads neighbours but the loop is overflow-free: written with slices so the
/// compiler vectorizes it to NEON/SSE2 (u16 intermediates; `3·255 + 255 + 2` does not overflow). Edge pixels are handled separately as in C.
fn h2v1_fancy(inp: &[u8], out: &mut [u8]) {
    let n = inp.len();
    let v = inp[0] as i32;
    out[0] = v as u8;
    out[1] = ((v * 3 + inp[1] as i32 + 2) >> 2) as u8;
    let (prev, cur, next) = (&inp[..n - 2], &inp[1..n - 1], &inp[2..]);
    for (((o, &p), &c), &nx) in out[2..2 * n - 2]
        .chunks_exact_mut(2)
        .zip(prev)
        .zip(cur)
        .zip(next)
    {
        let c3 = c as u16 * 3;
        o[0] = ((c3 + p as u16 + 1) >> 2) as u8;
        o[1] = ((c3 + nx as u16 + 2) >> 2) as u8;
    }
    let v = inp[n - 1] as i32;
    out[2 * n - 2] = ((v * 3 + inp[n - 2] as i32 + 1) >> 2) as u8;
    out[2 * n - 1] = v as u8;
}

#[cfg(test)]
fn h2v1_fancy_ref(inp: &[u8], out: &mut [u8]) {
    let n = inp.len();
    let v = inp[0] as i32;
    out[0] = v as u8;
    out[1] = ((v * 3 + inp[1] as i32 + 2) >> 2) as u8;
    for i in 1..n - 1 {
        let v = inp[i] as i32 * 3;
        out[2 * i] = ((v + inp[i - 1] as i32 + 1) >> 2) as u8;
        out[2 * i + 1] = ((v + inp[i + 1] as i32 + 2) >> 2) as u8;
    }
    let v = inp[n - 1] as i32;
    out[2 * n - 2] = ((v * 3 + inp[n - 2] as i32 + 1) >> 2) as u8;
    out[2 * n - 1] = v as u8;
}

/// `h2v2_fancy_upsample` single output row: first the column sums `cs = 3·in0 + in1` (u16), then the
/// even/odd outputs with neighbour sums — both loops are overflow-free and vectorize (`3·1020 + 1020 + 8` does not overflow).
fn h2v2_fancy_row(in0: &[u8], in1: &[u8], out: &mut [u8], cs: &mut Vec<u16>) {
    let n = in0.len();
    cs.clear();
    cs.extend(
        in0.iter()
            .zip(&in1[..n])
            .map(|(&a, &b)| a as u16 * 3 + b as u16),
    );
    let cs = &cs[..n];
    out[0] = ((cs[0] as i32 * 4 + 8) >> 4) as u8;
    out[1] = ((cs[0] as i32 * 3 + cs[1] as i32 + 7) >> 4) as u8;
    let (last, this, next) = (&cs[..n - 2], &cs[1..n - 1], &cs[2..]);
    for (((o, &l), &t), &nx) in out[2..2 * n - 2]
        .chunks_exact_mut(2)
        .zip(last)
        .zip(this)
        .zip(next)
    {
        let t3 = t * 3;
        o[0] = ((t3 + l + 8) >> 4) as u8;
        o[1] = ((t3 + nx + 7) >> 4) as u8;
    }
    let (this, last) = (cs[n - 1] as i32, cs[n - 2] as i32);
    out[2 * n - 2] = ((this * 3 + last + 8) >> 4) as u8;
    out[2 * n - 1] = ((this * 4 + 7) >> 4) as u8;
}

#[cfg(test)]
fn h2v2_fancy_row_ref(in0: &[u8], in1: &[u8], out: &mut [u8]) {
    let n = in0.len();
    let cs = |i: usize| in0[i] as i32 * 3 + in1[i] as i32;
    let mut this = cs(0);
    let mut next = cs(1);
    out[0] = ((this * 4 + 8) >> 4) as u8;
    out[1] = ((this * 3 + next + 7) >> 4) as u8;
    let mut last = this;
    this = next;
    for i in 1..n - 1 {
        next = cs(i + 1);
        out[2 * i] = ((this * 3 + last + 8) >> 4) as u8;
        out[2 * i + 1] = ((this * 3 + next + 7) >> 4) as u8;
        last = this;
        this = next;
    }
    out[2 * n - 2] = ((this * 3 + last + 8) >> 4) as u8;
    out[2 * n - 1] = ((this * 4 + 7) >> 4) as u8;
}

// ------------------------------------------------------------------ colour conversion: jpeg_color.rs

/// Component planes after IDCT (before upsampling and colour conversion)
struct Planar {
    w: usize,
    h: usize,
    ycc: bool,
    planes: Vec<CompPlane>,
    density_unit: u8,
    xd: u16,
    yd: u16,
    adobe: bool,
    /// libjpeg `has_multiple_scans` (the whole input is read in `jpeg_start_decompress`)
    multi_scan: bool,
    /// EOI seen
    eoi: bool,
    /// (in a single scan) the entropy data extends to end of file without a marker
    scan_ran_to_eof: bool,
}

/// Decodes a JPEG. `tables`: a abbreviated table stream to be preloaded, such as TIFF `JPEGTables`.
pub fn decode_raw(bytes: &[u8], tables: Option<&[u8]>, mode: ColorMode) -> Result<Decoded> {
    decode_planar(bytes, tables, mode)?.interleave()
}

/// Whether the headers of a JPEG strip in a TIFF (`tables`: `JPEGTables`) can be read up to the first scan. If not,
/// libtiff does not start to decode the strip.
pub(super) fn has_scan(bytes: &[u8], tables: Option<&[u8]>) -> bool {
    let mut st = State::new();
    st.stop_at_sos = true;
    tables.is_none_or(|t| st.parse(t, true).is_ok())
        && st.parse(bytes, false).is_ok()
        && st.first_sos.is_some()
        && st.frame.is_some()
}

// Test hook: decode without single-scan streaming, to compare against the streaming path.
#[cfg(test)]
thread_local!(static NO_STREAM: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

fn decode_planar(bytes: &[u8], tables: Option<&[u8]>, mode: ColorMode) -> Result<Planar> {
    #[cfg(test)]
    let stream = !NO_STREAM.with(|c| c.get());
    #[cfg(not(test))]
    let stream = true;
    decode_planar_with(bytes, tables, mode, stream)
}

fn decode_planar_with(
    bytes: &[u8],
    tables: Option<&[u8]>,
    mode: ColorMode,
    stream: bool,
) -> Result<Planar> {
    let mut st = State::new();
    st.stream = stream;
    if let Some(t) = tables {
        st.parse(t, true)?;
    }
    if let Err(e) = st.parse(bytes, false) {
        if st.restart_plain {
            return decode_planar_with(bytes, tables, mode, false);
        }
        return Err(e);
    }
    let Some(f) = st.frame.take() else {
        return err("jpeg", "missing SOF");
    };
    if f.comps.iter().any(|c| c.coef_bits[0] < 0 && f.progressive) {
        return err("jpeg", "no DC scan for component");
    }
    let nc = f.comps.len();
    // colour space (default_decompress_parms)
    let ycc = match nc {
        3 => match mode {
            ColorMode::YccToRgb => true,
            ColorMode::None => false,
            ColorMode::Auto => {
                if st.jfif {
                    true
                } else if st.adobe {
                    st.adobe_transform != 0
                } else {
                    let ids: Vec<u8> = f.comps.iter().map(|c| c.id).collect();
                    ids != [82, 71, 66]
                }
            }
        },
        4 => mode == ColorMode::Auto && st.adobe && st.adobe_transform != 0,
        _ => false,
    };
    if nc == 2 && mode == ColorMode::Auto {
        return unsupported("jpeg", "2-component JPEG");
    }
    // IDCT (unless streamed during the scan); upsampling happens per output row
    let (w, h) = (f.w, f.h);
    let (hmax, vmax, lossless) = (f.hmax, f.vmax, f.lossless);
    let mut planes: Vec<CompPlane> = Vec::with_capacity(nc);
    for mut c in f.comps {
        let q = c
            .quant
            .ok_or_else(|| err::<()>("jpeg", "component never scanned").unwrap_err())?;
        if hmax % c.h != 0 || vmax % c.v != 0 {
            return unsupported("jpeg", "non-integer sampling ratio");
        }
        let (hx, vx) = (hmax / c.h, vmax / c.v);
        if lossless {
            let data = std::mem::take(&mut c.lsamp);
            planes.push(CompPlane {
                data,
                stride: c.dw,
                dw: c.dw,
                dh: c.dh,
                hx,
                vx,
                fancy: false,
            });
            continue;
        }
        let (data, stride) = if c.streamed {
            (std::mem::take(&mut c.plane), c.pstride)
        } else {
            let stride = c.bw * 8;
            let mut plane = super::try_zeroed("jpeg", stride * c.bh * 8)?;
            // converting only the real blocks (width_in_blocks x height_in_blocks) is enough
            idct_component(&c, &q, &mut plane, stride);
            (plane, stride)
        };
        planes.push(CompPlane {
            data,
            stride,
            dw: c.dw,
            dh: c.dh,
            hx,
            vx,
            fancy: true,
        });
    }
    Ok(Planar {
        w,
        h,
        ycc,
        planes,
        density_unit: st.density_unit,
        xd: st.xd,
        yd: st.yd,
        adobe: st.adobe,
        multi_scan: st.multi_scan.unwrap_or(false),
        eoi: st.eoi,
        scan_ran_to_eof: st.scan_ran_to_eof,
    })
}

impl Planar {
    /// libjpeg output buffer: line by line, components interleaved (including colour conversion)
    #[allow(clippy::needless_range_loop)] // per-pixel component gather
    fn interleave(self) -> Result<Decoded> {
        let (w, h, nc, ycc) = (self.w, self.h, self.planes.len(), self.ycc);
        let mut data = super::try_with_capacity("jpeg", w * h * nc)?;
        let t = color::ycc_tables();
        let mut bufs = vec![Vec::new(); nc];
        let mut cs = Vec::new();
        for y in 0..h {
            let rows: Vec<&[u8]> = self
                .planes
                .iter()
                .zip(bufs.iter_mut())
                .map(|(p, b)| &p.row(y, b, &mut cs)[..w])
                .collect();
            if nc == 1 {
                data.extend_from_slice(rows[0]);
            } else if ycc {
                for x in 0..w {
                    let (r, g, b) = t.rgb(rows[0][x], rows[1][x], rows[2][x]);
                    if nc == 3 {
                        data.extend_from_slice(&[r, g, b]);
                    } else {
                        // ycck_cmyk_convert
                        data.extend_from_slice(&[255 - r, 255 - g, 255 - b, rows[3][x]]);
                    }
                }
            } else {
                for x in 0..w {
                    data.extend(rows.iter().map(|r| r[x]));
                }
            }
        }
        Ok(Decoded {
            w,
            h,
            ncomp: nc,
            data,
            density_unit: self.density_unit,
            x_density: self.xd,
            y_density: self.yd,
            saw_adobe: self.adobe,
            ycc,
        })
    }
}

/// `pixReadStreamJpeg(fp, cmapflag=0, reduction=1, ..., hint=0)`
pub(crate) fn decode_leptonica(bytes: &[u8]) -> Result<Image> {
    let pl = decode_planar(bytes, None, ColorMode::Auto)?;
    // Leptonica (hint 0) aborts the read on every libjpeg warning emitted while reading scan lines: end of file
    // without EOI in a multi-scan (JWRN_JPEG_EOF), or in a single scan the entropy data extends to end of file and
    // libjpeg's lookahead runs past the end. (Row/warning count message: `leptonica_abort`.)
    if (pl.multi_scan && !pl.eoi)
        || (!pl.multi_scan && pl.scan_ran_to_eof && leptonica_abort(bytes).is_some())
    {
        return err("jpeg", "libjpeg warning: end of file (truncated data)");
    }
    let (w, h) = (pl.w, pl.h);
    let (density_unit, xd, yd) = (pl.density_unit, pl.xd, pl.yd);
    // common paths: gray and 3-component YCbCr/RGB directly from the planes (no intermediate interleaved buffer)
    let mut img = if pl.planes.len() == 1 {
        let p = &pl.planes[0];
        let mut data = super::try_with_capacity("jpeg", w * h)?;
        let (mut b, mut cs) = (Vec::new(), Vec::new());
        for y in 0..h {
            data.extend_from_slice(&p.row(y, &mut b, &mut cs)[..w]);
        }
        Image::from_raster(w, h, 8, data)
    } else if pl.planes.len() == 3 {
        let mut data: Vec<u32> = super::try_with_capacity("jpeg", w * h)?;
        let planes = &pl.planes;
        let ycc = pl.ycc;
        let t = color::ycc_tables();
        let conv = |y0: usize, rows: &mut [std::mem::MaybeUninit<u32>]| {
            let (mut b0, mut b1, mut b2, mut cs) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            for (k, orow) in rows.chunks_exact_mut(w.max(1)).enumerate() {
                let y = y0 + k;
                let r0 = planes[0].row(y, &mut b0, &mut cs);
                let r1 = planes[1].row(y, &mut b1, &mut cs);
                let r2 = planes[2].row(y, &mut b2, &mut cs);
                if ycc {
                    color::ycc_row(&t, r0, r1, r2, orow);
                } else {
                    for (((o, &r), &g), &b) in orow.iter_mut().zip(r0).zip(r1).zip(r2) {
                        o.write((r as u32) << 24 | (g as u32) << 16 | (b as u32) << 8);
                    }
                }
            }
        };
        // rows are independent: split across threads in bands for large images (same result)
        let threads = if w * h >= 1 << 20 {
            crate::compat::adapter::page_threads().min(h / 64).max(1)
        } else {
            1
        };
        let out = &mut data.spare_capacity_mut()[..w * h];
        if threads <= 1 || w == 0 {
            conv(0, out);
        } else {
            let per = h.div_ceil(threads);
            std::thread::scope(|sc| {
                for (i, band) in out.chunks_mut(per * w).enumerate() {
                    let conv = &conv;
                    sc.spawn(move || {
                        crate::platform::worker_qos();
                        conv(i * per, band)
                    });
                }
            });
        }
        // SAFETY: every row chunk (all `w * h` pixels) was written by `conv`
        unsafe { data.set_len(w * h) };
        Image::from_words(w, h, data)
    } else {
        let d = pl.interleave()?;
        let mut img = Image::try_new("jpeg", w, h, 32)?;
        for (o, p) in img.words_mut().iter_mut().zip(d.data.chunks_exact(d.ncomp)) {
            let (r, g, b) = if d.ncomp == 3 {
                (p[0] as i32, p[1] as i32, p[2] as i32)
            } else {
                let (c, m, y, k) = (p[0] as i32, p[1] as i32, p[2] as i32, p[3] as i32);
                if d.saw_adobe {
                    (k * c / 255, k * m / 255, k * y / 255)
                } else {
                    (
                        k * (255 - c) / 255,
                        k * (255 - m) / 255,
                        k * (255 - y) / 255,
                    )
                }
            };
            // composeRGBPixel / SET_DATA_BYTE: the alpha byte is 0
            let cl = |v: i32| v.clamp(0, 255) as u32;
            *o = cl(r) << 24 | cl(g) << 16 | cl(b) << 8;
        }
        img
    };
    match density_unit {
        1 => {
            img.xres = xd as i32;
            img.yres = yd as i32;
        }
        2 => {
            img.xres = (xd as f32 as f64 * 2.54 + 0.5) as i32;
            img.yres = (yd as f32 as f64 * 2.54 + 0.5) as i32;
        }
        _ => {}
    }
    img.format = ImageFormat::Jpeg;
    Ok(img)
}

#[cfg(test)]
mod simd_tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    #[test]
    fn upsampling_matches_reference() {
        let mut rng = Rng(77);
        let mut cs = Vec::new();
        for n in 3..90 {
            for it in 0..50 {
                let ext = it % 5 == 0;
                let a: Vec<u8> = (0..n)
                    .map(|_| {
                        if ext {
                            [0, 255][rng.next() as usize & 1]
                        } else {
                            rng.next() as u8
                        }
                    })
                    .collect();
                let b: Vec<u8> = (0..n)
                    .map(|_| {
                        if ext {
                            [0, 255][rng.next() as usize & 1]
                        } else {
                            rng.next() as u8
                        }
                    })
                    .collect();
                let (mut o1, mut o2) = (vec![0u8; 2 * n], vec![0u8; 2 * n]);
                h2v1_fancy(&a, &mut o1);
                h2v1_fancy_ref(&a, &mut o2);
                assert_eq!(o1, o2, "h2v1 n={n}");
                h2v2_fancy_row(&a, &b, &mut o1, &mut cs);
                h2v2_fancy_row_ref(&a, &b, &mut o2);
                assert_eq!(o1, o2, "h2v2 n={n}");
            }
        }
    }

    /// Everything observable of a decode: error text or planes + the flags used by the Leptonica emulation
    fn digest(r: Result<Planar>) -> String {
        match r {
            Err(e) => format!("err {e}"),
            Ok(p) => {
                let flags = format!(
                    "eoi={} eof={} ms={}",
                    p.eoi, p.scan_ran_to_eof, p.multi_scan
                );
                let d = p.interleave().unwrap();
                let mut h: u64 = 0xcbf2_9ce4_8422_2325;
                for &b in &d.data {
                    h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
                }
                format!("ok {}x{}x{} {h:016x} {flags}", d.w, d.h, d.ncomp)
            }
        }
    }

    fn jpeg_corpus() -> Vec<(String, Vec<u8>)> {
        let mut v = Vec::new();
        let root = std::env::var("TESSEROXIDE_IO_REF")
            .ok()
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .ancestors()
                    .map(|a| a.join("ref/io"))
                    .find(|p| p.join("files").is_dir())
            });
        if let Some(root) = root {
            for sub in ["files", "files2"] {
                let Ok(rd) = std::fs::read_dir(root.join(sub)) else {
                    continue;
                };
                let mut names: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
                names.sort();
                for p in names {
                    let Ok(d) = std::fs::read(&p) else { continue };
                    // small and medium JPEGs (the large A4/photo files only make the mutation loop slow)
                    if d.len() >= 4 && d[0] == 0xff && d[1] == 0xd8 && d.len() < 400_000 {
                        v.push((p.file_name().unwrap().to_string_lossy().into_owned(), d));
                    }
                }
            }
        }
        // always available: our own encoder's output (gray + 4:2:0 colour), with and without content
        let mut rng = Rng(5);
        for (w, h, depth) in [(37, 29, 8u8), (64, 48, 32), (123, 77, 32), (200, 31, 8)] {
            let vals: Vec<u32> = (0..w * h)
                .map(|i| {
                    let n = rng.next() as u32;
                    if depth == 8 {
                        (i as u32 * 7 + (n & 31)) & 255
                    } else {
                        n & 0xffff_ff00
                    }
                })
                .collect();
            let img = Image::from_values(w, h, depth, &vals);
            v.push((
                format!("enc{w}x{h}x{depth}"),
                crate::render::jpegenc::encode_pix(&img, 90).0,
            ));
        }
        v
    }

    /// The fast MCU path must be indistinguishable from the general path, and single-scan streaming from decoding
    /// into a whole-image coefficient buffer: identical output or the same error on valid files and on truncated /
    /// bit-flipped / marker-injected variants.
    #[test]
    fn fast_and_streaming_paths_match_general_path() {
        let corpus = jpeg_corpus();
        assert!(!corpus.is_empty());
        let mut rng = Rng(0x5eed);
        let mut n = 0;
        for (name, d) in &corpus {
            let mut variants = vec![d.clone()];
            // the first scan repeated before EOI (a second scan in a single-scan file)
            if let (Some(sos), Some(eoi)) = (
                d.windows(2).position(|w| w == [0xff, 0xda]),
                d.windows(2).rposition(|w| w == [0xff, 0xd9]),
            ) && sos < eoi
            {
                variants.push([&d[..eoi], &d[sos..eoi], &[0xff, 0xd9]].concat());
            }
            for _ in 0..12 {
                let cut = 2 + (rng.next() as usize) % (d.len() - 1);
                variants.push(d[..cut].to_vec());
                let mut m = d.clone();
                let at = (rng.next() as usize) % m.len();
                m[at] ^= 1 << (rng.next() % 8);
                variants.push(m);
                let mut m = d.clone();
                let at = (rng.next() as usize) % m.len();
                m[at] = 0xff;
                variants.push(m);
                let mut m = d.clone();
                let at = (rng.next() as usize) % m.len();
                let mk = [
                    0xff,
                    [0xd0, 0xd3, 0xd9, 0x00, 0xff, 0xc4][(rng.next() % 6) as usize],
                ];
                m.splice(at..at, mk);
                variants.push(m);
            }
            for v in &variants {
                let fast = digest(decode_planar(v, None, ColorMode::Auto));
                NO_FAST_MCU.with(|c| c.set(true));
                let slow = digest(decode_planar(v, None, ColorMode::Auto));
                NO_STREAM.with(|c| c.set(true));
                let plain = digest(decode_planar(v, None, ColorMode::Auto));
                NO_FAST_MCU.with(|c| c.set(false));
                let plain_fast = digest(decode_planar(v, None, ColorMode::Auto));
                NO_STREAM.with(|c| c.set(false));
                assert_eq!(fast, slow, "{name} (variant len {})", v.len());
                assert_eq!(fast, plain, "{name} (variant len {}) stream", v.len());
                assert_eq!(fast, plain_fast, "{name} (variant len {}) stream", v.len());
                n += 1;
            }
        }
        eprintln!(
            "fast/general MCU path: {n} decodes identical ({} files)",
            corpus.len()
        );
    }
}
