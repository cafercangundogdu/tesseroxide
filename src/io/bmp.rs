// Derived from Leptonica 1.87.0 (https://github.com/DanBloomberg/leptonica),
// BSD-2-Clause: src/bmpio.c
//   Copyright (C) 2001 Leptonica.  All rights reserved.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 2.

//! BMP -> [`Image`] (Leptonica `pixReadMemBmp`): uncompressed only; 1/2/4/8/16/24/32 bit.
use super::{Image, ImageFormat, err};
use crate::error::Result;

const FH: usize = 14;
const IH: usize = 40;
const MAX_W: i64 = 1_000_000;
const MAX_H: i64 = 1_000_000;
const MAX_RES: i64 = 10_000_000;
const MAX_PIXELS: i64 = 400_000_000;

pub(super) fn decode(d: &[u8]) -> Result<Image> {
    if d.len() < FH + IH {
        return err("bmp", "file too short");
    }
    let u16le = |o: usize| u16::from_le_bytes([d[o], d[o + 1]]);
    let u32le = |o: usize| u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]);
    if u16le(0) != 0x4d42 {
        return err("bmp", "missing BM signature");
    }
    if u32le(FH + 16) != 0 {
        return err("bmp", "cannot read compressed BMP");
    }
    let offset = u32le(10) as i64;
    let ihbytes = u32le(FH) as i64;
    let width = u32le(FH + 4) as i32 as i64;
    let mut height = u32le(FH + 8) as i32 as i64;
    let depth = u16le(FH + 14) as i16 as i64;
    let imagebytes = u32le(FH + 20) as i32 as i64;
    let xres = u32le(FH + 24) as i32 as i64;
    let yres = u32le(FH + 28) as i32 as i64;
    if !(1..=MAX_W).contains(&width) {
        return err("bmp", "invalid width");
    }
    if height == 0 || !(-MAX_H..=MAX_H).contains(&height) {
        return err("bmp", "invalid height");
    }
    if !(0..=MAX_RES).contains(&xres) || !(0..=MAX_RES).contains(&yres) {
        return err("bmp", "invalid resolution");
    }
    let neg = height < 0;
    height = height.abs();
    if ihbytes != 40 && ihbytes != 108 && ihbytes != 124 {
        return err("bmp", format!("invalid info header size {ihbytes}"));
    }
    if width * height > MAX_PIXELS {
        return err("bmp", "too many pixels");
    }
    if ![1, 2, 4, 8, 16, 24, 32].contains(&depth) {
        return err("bmp", format!("invalid depth {depth}"));
    }
    let fdatabpl = 4 * ((width * depth + 31) / 32);
    let fdatabytes = fdatabpl * height;
    if imagebytes != 0 && imagebytes != fdatabytes {
        return err("bmp", "inconsistent image byte count");
    }
    let cmapbytes = offset - FH as i64 - ihbytes;
    let ncolors = cmapbytes / 4; // C integer division (toward zero)
    if ncolors < 0 || ncolors == 1 {
        return err("bmp", "invalid palette size");
    }
    if ncolors > 0 && depth > 8 {
        return err("bmp", "no palette for d > 8");
    }
    let maxcolors = if depth <= 8 { 1i64 << depth } else { 0 };
    if ncolors > maxcolors {
        return err("bmp", "palette too large for depth");
    }
    if d.len() as i64 != offset + fdatabytes {
        return err("bmp", "file size inconsistent with image data");
    }
    let (w, h) = (width as usize, height as usize);
    let pd = if depth == 24 { 32 } else { depth as u8 };
    super::check_pix_create("bmp", w, h, pd as u32)?;
    let mut img = Image::new(w, h, pd);
    img.xres = (xres as f32 as f64 / 39.37 + 0.5) as i32;
    img.yres = (yres as f32 as f64 / 39.37 + 0.5) as i32;
    img.format = ImageFormat::Bmp;
    img.spp = match depth {
        24 => 3,
        32 => 4,
        _ => 1,
    };
    if ncolors > 0 {
        let base = FH + ihbytes as usize;
        // RGBA_QUAD: blue, green, red, (alpha -> 255)
        img.cmap = Some(
            (0..ncolors.min(256) as usize)
                .map(|i| {
                    [
                        d[base + 4 * i + 2],
                        d[base + 4 * i + 1],
                        d[base + 4 * i],
                        255,
                    ]
                })
                .collect(),
        );
    }
    let bpl = fdatabpl as usize;
    let fdata = &d[offset as usize..];
    for fy in 0..h {
        // file is bottom-up
        let row = &fdata[fy * bpl..(fy + 1) * bpl];
        let y = h - 1 - fy;
        match depth {
            24 | 32 => {
                let n = (depth / 8) as usize;
                for (x, o) in img.word_row_mut(y).iter_mut().enumerate() {
                    let p = &row[n * x..];
                    let a = if depth == 24 { 255 } else { p[3] };
                    *o = (p[2] as u32) << 24 | (p[1] as u32) << 16 | (p[0] as u32) << 8 | a as u32;
                }
            }
            _ => {
                // 16 bpp: byte copy + pixEndianByteSwap = first byte high (the packed big-endian layout);
                // 1/2/4/8 bpp: MSB-first packed like the image rows (padding bits cleared)
                let out = img.row_mut(y);
                let n = out.len();
                out.copy_from_slice(&row[..n]);
                let tail = (w * depth as usize) % 8;
                if tail != 0 {
                    out[n - 1] &= !(0xffu8 >> tail);
                }
            }
        }
    }
    if neg {
        img.flip_tb();
    }
    if depth == 1 && img.cmap.is_some() {
        img = img.remove_colormap_based_on_src();
    }
    Ok(img)
}
