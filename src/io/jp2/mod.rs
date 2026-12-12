// Derived from Leptonica 1.87.0 (https://github.com/DanBloomberg/leptonica),
// BSD-2-Clause: src/jp2kio.c, src/jp2kheader.c
//   Copyright (C) 2001 Leptonica.  All rights reserved.
// Derived from OpenJPEG 2.5.4 (https://github.com/uclouvain/openjpeg),
// BSD-2-Clause: src/lib/openjp2/openjpeg.c
//   Copyright (c) 2005, Herve Drolon, FreeImage Team
//   Copyright (c) 2008, 2011-2012, Centre National d'Etudes Spatiales (CNES), FR
//   Copyright (c) 2012, CS Systemes d'Information, France
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, sections 2 and 6.

//! JPEG 2000 (.jp2 file format and raw .j2k codestream) -> [`Image`]: Leptonica 1.87 `pixReadMemJp2k`
//! (reduction = 1, box = NULL) + OpenJPEG 2.5.4 (Homebrew build) behaviour, ported to pure Rust.
//!
//! Leptonica layer (`jp2kio.c`, `jp2kheader.c`):
//! - `readHeaderMemJp2k`: reads the bit depth of the first component of SIZ in J2K, of the first `ihdr` box in JP2;
//!   **only 8 bit** (unsigned) is accepted (12/16 bit, signed or `bpc = 255` -> error). If the file
//!   is shorter than 120 bytes, the size exceeds 100000 or the component count is not 1/3/4, also an error.
//! - `readResolutionMemJp2k`: the first `resc` box in the file (exponents are read as unsigned; above 100000 ppi is ignored).
//! - Pixel: spp=1 -> 8 bpp (`SET_DATA_BYTE`, low byte), spp=2 -> gray+alpha, spp>=3 -> 32 bpp
//!   `composeRGB(A)Pixel` (if spp=4 the 4th component is the alpha byte; `pixCreate` leaves spp=3). All components are read with the
//!   w*h indices of the first component (with other subsampled components Leptonica reads past the buffer;
//!   here an error is returned).
//!
//! OpenJPEG layer: `boxes` (jp2.c), `j2k` (j2k.c), `tcd` (tcd.c + t2.c + pi.c), `t1` (t1.c + mqc.c),
//! `dwt` (dwt.c + mct.c). The 9/7 wavelet and ICT are computed bit by bit identically to the `fmadd` order
//! in Homebrew's `-ffast-math` arm64 build. HTJ2K (Part 15) code blocks: `ht` (ht_dec.c). Unsupported: Part 2
//! multiple-component transform markers (MCT/MCC/MCO; OpenJPEG also rejects `COD mct > 1`).
mod boxes;
mod dwt;
mod ht;
mod ht_tables;
mod j2k;
mod t1;
mod tables;
mod tcd;

use super::{Image, ImageFormat, err};
use crate::error::Result;

const MAX_JP2K_WIDTH: u32 = 100_000;
const MAX_JP2K_HEIGHT: u32 = 100_000;

fn find(d: &[u8], seq: &[u8]) -> Option<usize> {
    d.windows(seq.len()).position(|w| w == seq)
}

/// Header info for Leptonica `l_generateJp2kData` (embedding into PDF as JPX): if `readHeaderMemJp2k` succeeds,
/// (w, h, bps, spp, xres). w/h are SIZ `Xsiz`/`Ysiz` in J2K, the `ihdr` values in JP2 (not the decoded size).
pub fn pdf_header(d: &[u8]) -> Option<(u32, u32, u32, u32, i32)> {
    let (w, h, bps, spp, _) = read_header_full(d)?;
    Some((w, h, bps, spp, read_resolution(d).0))
}

/// `readHeaderMemJp2k`: (bps, whether it is a J2K codestream); bps 0 = error
fn read_header(d: &[u8]) -> (u32, bool) {
    match read_header_full(d) {
        Some((_, _, bps, _, j2k)) => (bps, j2k),
        None => (0, false),
    }
}

/// `readHeaderMemJp2k` full result: (w, h, bps, spp, whether J2K)
fn read_header_full(d: &[u8]) -> Option<(u32, u32, u32, u32, bool)> {
    if d.len() < 120 {
        return None;
    }
    let be32 = |o: usize| u32::from_be_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]);
    let be16 = |o: usize| u16::from_be_bytes([d[o], d[o + 1]]) as u32;
    let (w, h, spp, bps, j2k);
    if d.starts_with(&[0xff, 0x4f, 0xff, 0x51]) {
        let idx = 8;
        j2k = true;
        w = be32(idx);
        h = be32(idx + 4);
        spp = be16(idx + 32);
        bps = d[idx + 34] as u32 + 1;
    } else {
        let loc = find(d, b"ihdr")?;
        let idx = loc + 4;
        j2k = false;
        if d.len() < idx + 12 {
            return None;
        }
        h = be32(idx);
        w = be32(idx + 4);
        spp = be16(idx + 8);
        bps = d[idx + 10] as u32 + 1;
    }
    if w < 1 || h < 1 || w > MAX_JP2K_WIDTH || h > MAX_JP2K_HEIGHT {
        return None;
    }
    if spp != 1 && spp != 3 && spp != 4 {
        return None;
    }
    if bps != 8 && bps != 16 {
        return None;
    }
    Some((w, h, bps, spp, j2k))
}

/// `readResolutionMemJp2k`
fn read_resolution(d: &[u8]) -> (i32, i32) {
    let Some(loc) = find(d, b"resc") else {
        return (0, 0);
    };
    if d.len() < 80 || loc >= d.len() - 13 {
        return (0, 0);
    }
    let rd = |o: usize| ((d[loc + o] as u16) << 8 | d[loc + o + 1] as u16) as f64;
    let (ynum, ydenom, xnum, xdenom) = (rd(4), rd(6), rd(8), rd(10));
    if ydenom == 0.0 || xdenom == 0.0 {
        return (0, 0);
    }
    let yexp = d[loc + 12] as f64;
    let xexp = d[loc + 13] as f64;
    let mut yres = (ynum / ydenom) * 10f64.powf(yexp);
    let mut xres = (xnum / xdenom) * 10f64.powf(xexp);
    yres *= 300.0 / 11811.0;
    xres *= 300.0 / 11811.0;
    if xres > 100000.0 || yres > 100000.0 {
        return (0, 0);
    }
    ((xres + 0.5) as i32, (yres + 0.5) as i32)
}

/// `n` zero samples, or an error if the memory is not available (see [`super::try_zeroed`]).
fn zero_samples(n: usize) -> std::result::Result<Vec<i32>, String> {
    super::try_zeroed("jp2", n).map_err(|_| format!("cannot allocate {n} samples"))
}

/// Components decoded with OpenJPEG (`opj_image_t`).
pub(super) fn opj_decode(
    d: &[u8],
    j2k_codec: bool,
) -> std::result::Result<Vec<tcd::ImageComp>, String> {
    let mut s = j2k::Stream { d, pos: 0 };
    let mut dec = j2k::J2k::new();
    let mut jp2 = boxes::Jp2::default();
    if !j2k_codec {
        jp2.read_header_procedure(&mut s)?;
        jp2.check_header()?;
        dec.ihdr_w = jp2.w;
        dec.ihdr_h = jp2.h;
    }
    dec.read_header(&mut s)?;
    // Leptonica finally calls pixCreate(w, h, 8|32); before large buffers the loosest form (8 bpp) is checked
    if let Some(c) = dec.image.comps.first() {
        super::check_pix_create("jp2", c.w as usize, c.h as usize, 8).map_err(|e| e.to_string())?;
    }
    dec.decode(&mut s)?;
    let mut comps = std::mem::take(&mut dec.image.comps);
    if !j2k_codec {
        jp2.postprocess(&mut comps)?;
        // opj_jp2_end_decompress: the remaining boxes
        jp2.read_header_procedure(&mut s)?;
    }
    Ok(comps)
}

/// `pixReadMemJp2k(data, size, 1, NULL, 0, 0)`
pub(super) fn decode(d: &[u8]) -> Result<Image> {
    let (xres, yres) = read_resolution(d);
    let (bps, j2k_codec) = read_header(d);
    if bps != 8 {
        return err(
            "jp2",
            format!("cannot read {bps} bits/sample (Leptonica reads only 8-bit)"),
        );
    }
    let comps = match opj_decode(d, j2k_codec) {
        Ok(c) => c,
        Err(e) => return err("jp2", e),
    };
    let spp = comps.len();
    let Some(c0) = comps.first() else {
        return err("jp2", "no components");
    };
    let (w, h) = (c0.w as usize, c0.h as usize);
    if w == 0 || h == 0 {
        return err("jp2", "empty image");
    }
    let n = w * h;
    let get = |i: usize| -> std::result::Result<&[i32], String> {
        let d = comps[i].data.as_deref().ok_or("no component data")?;
        if d.len() < n {
            return Err("subsampled component (Leptonica reads out of bounds)".into());
        }
        Ok(&d[..n])
    };
    let depth = if spp == 1 { 8 } else { 32 };
    super::check_pix_create("jp2", w, h, depth as u32)?;
    for i in 0..spp.min(4) {
        if let Err(e) = get(i) {
            return err("jp2", e);
        }
    }
    // The pixel words are written into the first component's buffer (each output word only depends on the
    // inputs at the same index), which then becomes the image data: no extra full-size allocation and copy.
    let mut comps = comps;
    let mut buf = comps[0].data.take().expect("checked above");
    buf.truncate(n);
    let comp = |i: usize| &comps[i].data.as_deref().expect("checked above")[..n];
    if spp == 1 {
        // 8 bpp gray: one byte per pixel
        let data: Vec<u8> = buf.iter().map(|&v| v as u8).collect();
        let mut img = Image::from_raster(w, h, 8, data);
        img.format = ImageFormat::Jp2;
        img.xres = xres;
        img.yres = yres;
        return Ok(img);
    }
    match spp {
        2 => {
            for (v, &a) in buf.iter_mut().zip(comp(1)) {
                let g = *v as u32;
                *v = ((g << 24) | (g << 16) | (g << 8) | a as u32) as i32;
            }
        }
        3 => {
            for ((v, &g), &b) in buf.iter_mut().zip(comp(1)).zip(comp(2)) {
                *v = (((*v as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8)) as i32;
            }
        }
        _ => {
            for (((v, &g), &b), &a) in buf.iter_mut().zip(comp(1)).zip(comp(2)).zip(comp(3)) {
                *v = (((*v as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | a as u32)
                    as i32;
            }
        }
    }
    // i32 -> u32 bit for bit, same length (the in-place `collect` reuses the allocation)
    let mut img = Image::from_words(w, h, buf.into_iter().map(|v| v as u32).collect());
    img.format = ImageFormat::Jp2;
    img.xres = xres;
    img.yres = yres;
    Ok(img)
}

#[cfg(test)]
mod tests;
