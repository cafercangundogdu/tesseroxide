// Derived from Leptonica 1.87.0 (https://github.com/DanBloomberg/leptonica),
// BSD-2-Clause: src/pngio.c
//   Copyright (C) 2001 Leptonica.  All rights reserved.
//   Copyright (C) 2017 Milner Technologies, Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 2.

//! PNG -> [`Image`] (Leptonica `pixReadStreamPng`, `PNG_TRANSFORM_STRIP_16`).
use super::{Image, ImageFormat};
use crate::error::{Error, Result};
use std::borrow::Cow;

/// Byte limit of the PNG decoder (see `image.rs`).
const PNG_BYTE_LIMIT: usize = 1 << 30;

/// libpng default user limits (pnglibconf.h `PNG_USER_WIDTH_MAX` / `PNG_USER_HEIGHT_MAX`).
const PNG_USER_MAX: u32 = 1_000_000;

/// IHDR dimensions before the image buffer is allocated: libpng `png_check_IHDR` (31 bits and the user limit)
/// and Leptonica `pixReadStreamPng`'s `pixCreate(w, h, d)` limits (`d`: bit depth for a single channel —
/// 8 with STRIP_16 for 16 bit —, 32 for 2/3/4 channels and for a single channel with tRNS, which becomes RGBA).
/// Prevents a huge buffer allocation from a corrupt/fake header.
pub(crate) fn check_header(info: &png::Info) -> Result<()> {
    let (w, h) = (info.width, info.height);
    if w > 0x7fff_ffff || h > 0x7fff_ffff {
        return Err(Error::Png("PNG unsigned integer out of range".into()));
    }
    if w > PNG_USER_MAX {
        return Err(Error::Png("Image width exceeds user limit in IHDR".into()));
    }
    if h > PNG_USER_MAX {
        return Err(Error::Png("Image height exceeds user limit in IHDR".into()));
    }
    let d = match info.color_type {
        png::ColorType::Grayscale | png::ColorType::Indexed if info.trns.is_none() => {
            (info.bit_depth as u32).min(8)
        }
        _ => 32,
    };
    super::check_pix_create("png", w as usize, h as usize, d)
}

/// CRC of a chunk (over its type and data).
pub(crate) fn crc32(d: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in d {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

/// The file without the optional chunks before the image data that the readers do not use (texts, colour profile,
/// ...), and without a pHYs or tRNS chunk that libpng ignores after a warning (damaged, repeated or in the wrong
/// place): the png crate refuses the whole file because of them, and it decompresses the colour profile.
pub(crate) fn used_chunks(bytes: &[u8]) -> Cow<'_, [u8]> {
    let color_type = bytes.get(25).copied().unwrap_or(0);
    let (mut palette, mut phys, mut trns) = (0, false, false);
    let mut kept: Vec<&[u8]> = vec![];
    let (mut from, mut pos) = (0, 8);
    while let Some(&[a, b, c, d, ref name @ ..]) =
        bytes.get(pos..).and_then(<[u8]>::first_chunk::<8>)
    {
        let len = u32::from_be_bytes([a, b, c, d]) as usize;
        let Some(end) = len.checked_add(pos + 12).filter(|&e| e <= bytes.len()) else {
            break;
        };
        let (body, crc) = bytes[pos + 4..end].split_at(4 + len);
        let intact = || crc32(body).to_be_bytes() == crc;
        let used = match name {
            b"IDAT" => break,
            b"PLTE" => {
                palette = len / 3;
                true
            }
            // the last byte is the unit: none (0) or metre (1)
            b"pHYs" => len == 9 && intact() && !std::mem::replace(&mut phys, true) && body[12] < 2,
            b"tRNS" => {
                let fits = match color_type {
                    0 => len == 2,
                    2 => len == 6,
                    3 => (1..=palette).contains(&len),
                    _ => false,
                };
                fits && intact() && !std::mem::replace(&mut trns, true)
            }
            _ => !name[0].is_ascii_lowercase(),
        };
        if !used {
            kept.push(&bytes[from..pos]);
            from = end;
        }
        pos = end;
    }
    if kept.is_empty() {
        return Cow::Borrowed(bytes);
    }
    kept.push(&bytes[from..]);
    Cow::Owned(kept.concat())
}

pub(super) fn decode(bytes: &[u8]) -> Result<Image> {
    let bytes = &used_chunks(bytes)[..];
    let pe = |e: png::DecodingError| Error::Png(e.to_string());
    let mut dec = png::Decoder::new_with_limits(
        bytes,
        png::Limits {
            bytes: PNG_BYTE_LIMIT,
        },
    );
    dec.set_transformations(png::Transformations::STRIP_16);
    let mut rd = dec.read_info().map_err(pe)?;
    check_header(rd.info())?;
    let info = rd.info();
    let palette = info.palette.as_ref().map(|p| p.to_vec());
    let trns: Option<Vec<u8>> = info.trns.as_ref().map(|t| t.to_vec());
    // png_get_x_pixels_per_meter: only if the unit is metre
    let (xppm, yppm) = match info.pixel_dims {
        Some(d) if d.unit == png::Unit::Meter => (d.xppu, d.yppu),
        _ => (0, 0),
    };
    let mut buf = super::try_zeroed("png", rd.output_buffer_size())?;
    let fi = rd.next_frame(&mut buf).map_err(pe)?;
    let (w, h) = (fi.width as usize, fi.height as usize);
    let depth = fi.bit_depth as u8;
    let ls = fi.line_size;
    let sub = |buf: &[u8], y: usize, x: usize| -> u32 {
        let row = &buf[y * ls..];
        if depth == 8 {
            return row[x] as u32;
        }
        let per = 8 / depth as usize;
        let shift = 8 - depth as usize * (x % per + 1);
        ((row[x / per] >> shift) & ((1u8 << depth) - 1)) as u32
    };
    let rgba = |r: u8, g: u8, b: u8, a: u8| {
        (r as u32) << 24 | (g as u32) << 16 | (b as u32) << 8 | a as u32
    };
    let mut img = match fi.color_type {
        png::ColorType::Grayscale | png::ColorType::Indexed => {
            let cmap: Option<Vec<[u8; 4]>> = if fi.color_type == png::ColorType::Indexed {
                let pal =
                    palette.ok_or_else(|| Error::Png("indexed PNG without a palette".into()))?;
                Some(
                    pal.chunks_exact(3)
                        .map(|c| [c[0], c[1], c[2], 255])
                        .collect(),
                )
            } else {
                None
            };
            if let Some(tr) = &trns {
                let mut img = Image::try_new("png", w, h, 32)?;
                img.spp = 4;
                if let Some(cmap) = &cmap {
                    // palette with tRNS -> RGBA (missing alpha entries are opaque)
                    for y in 0..h {
                        for (x, o) in img.word_row_mut(y).iter_mut().enumerate() {
                            let i = sub(&buf, y, x) as usize;
                            let c = cmap.get(i).copied().unwrap_or([0; 4]);
                            *o = rgba(c[0], c[1], c[2], tr.get(i).copied().unwrap_or(255));
                        }
                    }
                }
                // palette-less gray + tRNS: "fully transparent" RGBA (zeros)
                img
            } else {
                // the decoded rows are already the packed layout (MSB first): take the buffer, clear the
                // row padding bits (unspecified in PNG)
                debug_assert_eq!(ls, super::bytes_per_line(w, depth));
                buf.truncate(ls * h);
                let tail = (w * depth as usize) % 8;
                if tail != 0 {
                    let mask = !(0xffu8 >> tail);
                    for row in buf.chunks_exact_mut(ls) {
                        row[ls - 1] &= mask;
                    }
                }
                let mut img = Image::from_raster(w, h, depth, buf);
                img.cmap = cmap;
                if depth == 1 {
                    if img.cmap.is_none() {
                        img.invert(); // png 0 = black
                    } else {
                        img = img.remove_colormap_based_on_src("png")?;
                    }
                }
                img
            }
        }
        png::ColorType::GrayscaleAlpha => {
            let mut img = Image::try_new("png", w, h, 32)?;
            img.spp = 4;
            for (row, out) in buf.chunks(ls).zip(img.words_mut().chunks_exact_mut(w)) {
                for (o, p) in out.iter_mut().zip(row.chunks_exact(2)) {
                    *o = rgba(p[0], p[0], p[0], p[1]);
                }
            }
            img
        }
        png::ColorType::Rgb | png::ColorType::Rgba => {
            let n = if fi.color_type == png::ColorType::Rgb {
                3
            } else {
                4
            };
            let mut img = Image::try_new("png", w, h, 32)?;
            img.spp = n as u8;
            for (row, out) in buf.chunks(ls).zip(img.words_mut().chunks_exact_mut(w)) {
                if n == 3 {
                    for (o, p) in out.iter_mut().zip(row.chunks_exact(3)) {
                        *o = rgba(p[0], p[1], p[2], 255);
                    }
                } else {
                    for (o, p) in out.iter_mut().zip(row.chunks_exact(4)) {
                        *o = u32::from_be_bytes([p[0], p[1], p[2], p[3]]);
                    }
                }
            }
            img
        }
    };
    img.xres = (xppm as f32 as f64 / 39.37 + 0.5) as i32;
    img.yres = (yppm as f32 as f64 / 39.37 + 0.5) as i32;
    img.format = ImageFormat::Png;
    Ok(img)
}
