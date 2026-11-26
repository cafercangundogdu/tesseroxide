// Derived from Leptonica 1.87.0 (https://github.com/DanBloomberg/leptonica),
// BSD-2-Clause: src/pnmio.c
//   Copyright (C) 2001 Leptonica.  All rights reserved.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 2.

//! PNM/PAM -> [`Image`] (Leptonica `pixReadStreamPnm`, `freadHeaderPnm`): P1–P7.
//!
//! Leptonica's `fscanf`-based parsing and its quirks are preserved verbatim: values are not
//! scaled by maxval (depth is chosen from maxval), 16 bit P5 samples are read natively (little-endian), and the
//! first byte of 16 bit P6/P7 samples is taken.
use super::{Image, ImageFormat, err};
use crate::error::Result;

const MAX_W: i32 = 100_000;
const MAX_H: i32 = 100_000;

struct Cur<'a> {
    d: &'a [u8],
    i: usize,
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

impl Cur<'_> {
    fn peek(&self) -> Option<u8> {
        self.d.get(self.i).copied()
    }
    fn getc(&mut self) -> Option<u8> {
        let c = self.peek()?;
        self.i += 1;
        Some(c)
    }
    /// `fscanf(fp, " ")`: skips whitespace; `false` at end of file (EOF).
    fn skip_ws(&mut self) -> bool {
        while let Some(c) = self.peek() {
            if !is_space(c) {
                return true;
            }
            self.i += 1;
        }
        false
    }
    /// `fscanf(fp, "%d")`
    fn scan_int(&mut self) -> Option<i32> {
        if !self.skip_ws() {
            return None;
        }
        let start = self.i;
        if matches!(self.peek(), Some(b'+' | b'-')) {
            self.i += 1;
        }
        let ds = self.i;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.i += 1;
        }
        if self.i == ds {
            self.i = start;
            return None;
        }
        let s = std::str::from_utf8(&self.d[start..self.i]).ok()?;
        // saturation on overflow like strtol
        Some(
            s.parse::<i64>()
                .map(|v| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
                .unwrap_or(if s.starts_with('-') {
                    i32::MIN
                } else {
                    i32::MAX
                }),
        )
    }
    /// `pnmSkipCommentLines`; `false` at end of file.
    fn skip_comments(&mut self) -> bool {
        loop {
            match self.peek() {
                None => return false,
                Some(b'#') => {
                    self.i += 1;
                    loop {
                        match self.getc() {
                            None => return false,
                            Some(b'\n') => break,
                            _ => {}
                        }
                    }
                }
                _ => return true,
            }
        }
    }
    /// `pnmReadNextNumber`: digits followed by exactly one whitespace character (at most 8 characters).
    fn next_number(&mut self) -> Option<i32> {
        if !self.skip_ws() {
            return None;
        }
        let mut v: i32 = 0;
        for _ in 0..8 {
            let c = self.getc()?;
            if matches!(c, b' ' | b'\t' | b'\n' | b'\r') {
                return Some(v);
            }
            if !c.is_ascii_digit() {
                return None;
            }
            v = v.wrapping_mul(10).wrapping_add((c - b'0') as i32);
        }
        None
    }
    /// `pnmReadNextString` (%15s)
    fn next_string(&mut self, max: usize) -> Option<&[u8]> {
        if !self.skip_ws() || !self.skip_comments() {
            return None;
        }
        let s = self.i;
        while let Some(c) = self.peek() {
            if is_space(c) || self.i - s >= max {
                break;
            }
            self.i += 1;
        }
        if self.i == s {
            return None;
        }
        Some(&self.d[s..self.i])
    }
    fn read(&mut self, n: usize) -> Option<&[u8]> {
        if self.i + n > self.d.len() {
            self.i = self.d.len();
            return None;
        }
        self.i += n;
        Some(&self.d[self.i - n..self.i])
    }
}

struct Header {
    w: usize,
    h: usize,
    d: u8,
    ty: i32,
    bps: i32,
    spp: i32,
}

fn header(c: &mut Cur) -> Result<Header> {
    let bad = |m: &str| err::<Header>("pnm", m.to_string());
    if c.getc() != Some(b'P') {
        return bad("P missing");
    }
    let Some(ty) = c.scan_int() else {
        return bad("type could not be read");
    };
    c.skip_ws();
    if !(1..=7).contains(&ty) {
        return bad("invalid pnm type");
    }
    if !c.skip_comments() {
        return bad("missing data");
    }
    let (w, h, d, bps, spp);
    if ty == 7 {
        let (mut ww, mut hh, mut sp, mut maxval) = (0, 0, 0, 0);
        for _ in 0..10 {
            let Some(tag) = c.next_string(15).map(|s| s.to_vec()) else {
                return bad("missing tag");
            };
            match &tag[..] {
                b"WIDTH" => {
                    ww = match c.next_number() {
                        Some(v) => v,
                        None => return bad("width"),
                    }
                }
                b"HEIGHT" => {
                    hh = match c.next_number() {
                        Some(v) => v,
                        None => return bad("height"),
                    }
                }
                b"DEPTH" => {
                    sp = match c.next_number() {
                        Some(v) => v,
                        None => return bad("depth"),
                    }
                }
                b"MAXVAL" => {
                    maxval = match c.next_number() {
                        Some(v) => v,
                        None => return bad("maxval"),
                    }
                }
                b"TUPLTYPE" => {
                    if c.next_string(31).is_none() {
                        return bad("tuple type");
                    }
                }
                b"ENDHDR" => {
                    if c.getc() != Some(b'\n') {
                        return bad("missing LF after ENDHDR");
                    }
                    break;
                }
                _ => {}
            }
        }
        if ww <= 0 || hh <= 0 || ww > MAX_W || hh > MAX_H {
            return bad("invalid size");
        }
        let b = match maxval {
            1 => 1,
            3 => 2,
            15 => 4,
            255 => 8,
            0xffff => 16,
            _ => return bad("invalid maxval"),
        };
        bps = b;
        d = match sp {
            1 => b as u8,
            2..=4 => 32,
            _ => return bad("invalid depth"),
        };
        (w, h, spp) = (ww, hh, sp);
    } else {
        let (Some(ww), Some(hh)) = (c.scan_int(), c.scan_int()) else {
            return bad("w,h could not be read");
        };
        c.skip_ws();
        if ww <= 0 || hh <= 0 || ww > MAX_W || hh > MAX_H {
            return bad("invalid size");
        }
        (w, h) = (ww, hh);
        match ty {
            1 | 4 => (d, bps, spp) = (1, 1, 1),
            2 | 5 => {
                let Some(maxval) = c.next_number() else {
                    return bad("maxval could not be read");
                };
                d = match maxval {
                    3 => 2,
                    15 => 4,
                    255 => 8,
                    0xffff => 16,
                    _ => return bad("invalid maxval"),
                };
                (bps, spp) = (d as i32, 1);
            }
            _ => {
                let Some(maxval) = c.next_number() else {
                    return bad("maxval could not be read");
                };
                if maxval != 255 && maxval != 0xffff {
                    return bad("unexpected maxval");
                }
                (d, bps, spp) = (32, if maxval == 255 { 8 } else { 16 }, 3);
            }
        }
    }
    Ok(Header {
        w: w as usize,
        h: h as usize,
        d,
        ty,
        bps,
        spp,
    })
}

pub(super) fn decode(data: &[u8]) -> Result<Image> {
    let mut c = Cur { d: data, i: 0 };
    let hd = header(&mut c)?;
    let (w, h) = (hd.w, hd.h);
    super::check_pix_create("pnm", w, h, hd.d as u32)?;
    let mut img = Image::new(w, h, hd.d);
    img.format = ImageFormat::Pnm;
    let mask = if hd.d == 32 {
        u32::MAX
    } else {
        (1u32 << hd.d) - 1
    };
    let short = || err::<Image>("pnm", "incomplete data");
    let rgb = |r: u32, g: u32, b: u32| (r << 24) | (g << 16) | (b << 8);
    let mut ty = hd.ty;
    if ty == 6 && hd.bps == 16 {
        ty = 7;
    }
    // one row of pixel values at a time, written into the packed image
    let mut vals = vec![0u32; w];
    for y in 0..h {
        match ty {
            1 | 2 => {
                for v in vals.iter_mut() {
                    let Some(n) = c.scan_int() else {
                        return short();
                    };
                    *v = n as u32 & mask;
                }
            }
            3 => {
                for v in vals.iter_mut() {
                    let (Some(r), Some(g), Some(b)) = (c.scan_int(), c.scan_int(), c.scan_int())
                    else {
                        return short();
                    };
                    *v = (r as u32).wrapping_shl(24)
                        | (g as u32).wrapping_shl(16)
                        | (b as u32).wrapping_shl(8);
                }
            }
            4 => {
                let bpl = w.div_ceil(8);
                let Some(row) = c.read(bpl) else {
                    return short();
                };
                for (x, v) in vals.iter_mut().enumerate() {
                    *v = ((row[x / 8] >> (7 - x % 8)) & 1) as u32;
                }
            }
            5 => {
                for v in vals.iter_mut() {
                    if hd.d != 16 {
                        let Some(b) = c.read(1) else { return short() };
                        *v = b[0] as u32 & mask;
                    } else {
                        let Some(b) = c.read(2) else { return short() };
                        *v = u16::from_le_bytes([b[0], b[1]]) as u32;
                    }
                }
            }
            6 => {
                for v in vals.iter_mut() {
                    let Some(p) = c.read(3) else { return short() };
                    *v = rgb(p[0] as u32, p[1] as u32, p[2] as u32);
                }
            }
            _ => {
                // type 7 (and 16 bit P6)
                let spp = hd.spp as usize;
                let (n, m8) = if hd.bps != 16 {
                    (1, (1u32 << hd.bps) - 1)
                } else {
                    (2, 0xff)
                };
                for v in vals.iter_mut() {
                    let Some(p) = c.read(n * spp) else {
                        return short();
                    };
                    // 16 bit: the low byte of the natively (LE) read u16 = the first byte in the file
                    let s = |k: usize| p[k * n] as u32 & m8;
                    *v = match spp {
                        1 => {
                            let v = s(0);
                            if hd.bps == 1 { v ^ 1 } else { v }
                        }
                        2 => rgb(s(0), s(0), s(0)) | s(1),
                        3 => rgb(s(0), s(1), s(2)),
                        _ => rgb(s(0), s(1), s(2)) | s(3),
                    };
                }
                if spp == 2 || spp == 4 {
                    img.spp = 4;
                }
            }
        }
        img.set_row_values(y, &vals);
    }
    Ok(img)
}
