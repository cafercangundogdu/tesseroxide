// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/api/baseapi.cpp, src/ccmain/thresholder.cpp,
// src/ccmain/linerec.cpp
//   (C) Copyright 2006, Google Inc.
//   (C) Copyright 2008, Google Inc.
//   (C) Copyright 2013, Google Inc.
// Derived from Leptonica 1.87.0 (https://github.com/DanBloomberg/leptonica),
// BSD-2-Clause: src/pngio.c, src/pixconv.c, src/blend.c
//   Copyright (C) 2001 Leptonica.  All rights reserved.
//   Copyright (C) 2017 Milner Technologies, Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, sections 1 and 2.

//! Image input and PNG reading: the bit-exact equivalent of the Leptonica `pixRead` + Tesseract `SetImage` path.
//!
//! The general input type is [`Pix`] (`netinput::Pix`: 8 bpp gray or 24 bit RGB); [`Gray`] is the gray convenience type.
//! Tesseract sees a PNG like this (baseapi.cpp `SetImage`, thresholder.cpp, linerec.cpp `GetRectImage`):
//! - `pixReadStreamPng`: 16 bit -> high byte (`PNG_TRANSFORM_STRIP_16`); gray+alpha, RGBA and palettes with tRNS
//!   become 32 bpp RGBA; gray without palette but with tRNS is treated as "fully transparent"; 1 bpp without palette means 1=black.
//! - `SetImage`: for spp==4 PNG `pixRemoveAlpha` (blend onto white via `pixBlendWithGrayMask`), for 2/4 bpp
//!   `pixConvertTo8` (`graymap` if paletted, otherwise multiples of 85/17).
//! - LSTM input (`BestPix` = the original image): 1 bpp -> 8 bpp (black 0, white 255); a colour image
//!   is scaled **as colour** and converted to gray (`pixConvertRGBToLuminance`) AFTER scaling
//!   (`netinput` follows this order). That is why colour PNGs are kept as `Pix::Rgb`.
//! - 8 bpp colour palette: `pixScale` expands the palette to full colour -> `Rgb`; a colourless palette goes to gray via `graymap`.
//!
//! Colour images whose channels are all equal (r==g==b) are reduced to `Pix::Gray`: the per-channel operations are
//! identical to the gray operations and `lum(v,v,v) == v`, so the result is bit-identical (in colour nets the engine
//! rebuilds r=g=b with `pixConvertTo32`).
use crate::error::{Error, Result};
use crate::io::{check_converted, try_with_capacity, try_zeroed};
pub use crate::netinput::{Pix, Rgb};
use crate::preprocess::Gray;

/// Borrowed image view accepted by the engine; obtained from `&Gray` and `&Pix` via `into()`.
#[derive(Clone, Copy, Debug)]
pub enum ImageRef<'a> {
    Gray(&'a Gray),
    Pix(&'a Pix),
}

impl<'a> From<&'a Gray> for ImageRef<'a> {
    fn from(g: &'a Gray) -> Self {
        ImageRef::Gray(g)
    }
}
impl<'a> From<&'a Pix> for ImageRef<'a> {
    fn from(p: &'a Pix) -> Self {
        match p {
            Pix::Gray(g) => ImageRef::Gray(g),
            _ => ImageRef::Pix(p),
        }
    }
}

impl ImageRef<'_> {
    pub fn width(&self) -> usize {
        match self {
            ImageRef::Gray(g) => g.w,
            ImageRef::Pix(p) => p.w(),
        }
    }
    pub fn height(&self) -> usize {
        match self {
            ImageRef::Gray(g) => g.h,
            ImageRef::Pix(p) => p.h(),
        }
    }
    /// Channel planes: 1 for gray, 3 for colour (R, G, B) — Tesseract's Otsu runs per channel.
    pub(crate) fn planes(&self) -> Vec<std::borrow::Cow<'_, Gray>> {
        use std::borrow::Cow;
        match self {
            ImageRef::Gray(g) => vec![Cow::Borrowed(*g)],
            ImageRef::Pix(Pix::Gray(g)) => vec![Cow::Borrowed(g)],
            ImageRef::Pix(Pix::Rgb(c)) => (0..3)
                .map(|k| {
                    Cow::Owned(Gray {
                        w: c.w,
                        h: c.h,
                        data: c.data.iter().skip(k).step_by(3).copied().collect(),
                    })
                })
                .collect(),
        }
    }
    /// Copies the (x, y, w, h) region as an owned `Pix` (`pixClipRectangle`).
    pub(crate) fn crop_pix(&self, x0: usize, y0: usize, w: usize, h: usize) -> Pix {
        match *self {
            ImageRef::Gray(g) | ImageRef::Pix(Pix::Gray(g)) => Pix::Gray(g.crop(x0, y0, w, h)),
            ImageRef::Pix(Pix::Rgb(c)) => {
                let mut data = Vec::with_capacity(w * h * 3);
                for y in y0..y0 + h {
                    data.extend_from_slice(&c.data[(y * c.w + x0) * 3..(y * c.w + x0 + w) * 3]);
                }
                Pix::Rgb(Rgb { w, h, data })
            }
        }
    }
}

// ------------------------------------------------------------------ Leptonica arithmetic
/// `pixConvertRGBToLuminance` (0.3f/0.5f/0.2f, float sum, +0.5 double, truncation) — same
/// formula as `Pix::to_gray`; bit-exact for all 2^24 colours against Homebrew Leptonica 1.87.
#[inline]
pub fn luminance(r: u8, g: u8, b: u8) -> u8 {
    Pix::Rgb(Rgb {
        w: 1,
        h: 1,
        data: vec![r, g, b],
    })
    .to_gray()
    .data[0]
}

/// `pixBlendWithGrayMask` (pixRemoveAlpha): blending with alpha onto a white (255) background, per channel.
/// C: `fract = (float)a / 255.;  d = (int)((1.0 - fract) * 255 + fract * s)` — `fract * s` is a float multiplication.
/// The whole 256x256 (alpha, value) table is bit-exact against Homebrew Leptonica 1.87.
#[inline]
pub fn blend_on_white(s: u8, a: u8) -> u8 {
    if a == 0 {
        return 255;
    }
    let fract = (a as f32 as f64 / 255.0) as f32;
    ((1.0 - fract as f64) * 255.0 + (fract * s as f32) as f64) as i32 as u8
}

fn check_len(w: usize, h: usize, ch: usize, len: usize) -> Result<()> {
    let need = w.checked_mul(h).and_then(|n| n.checked_mul(ch));
    if need != Some(len) {
        return Err(Error::InvalidInput(format!(
            "buffer of {len} bytes, expected {w}x{h}x{ch}"
        )));
    }
    Ok(())
}

fn rgb_to_gray(c: &Rgb) -> Gray {
    Pix::Rgb(c.clone()).to_gray()
}

fn blend_rgba(w: usize, h: usize, rgba: &[u8]) -> Result<Rgb> {
    let mut data = try_with_capacity("rgba", w * h * 3)?;
    for p in rgba.chunks_exact(4) {
        data.extend_from_slice(&[
            blend_on_white(p[0], p[3]),
            blend_on_white(p[1], p[3]),
            blend_on_white(p[2], p[3]),
        ]);
    }
    Ok(Rgb { w, h, data })
}

/// Reduces to a gray Pix if r==g==b (result bit-identical; see the module note).
fn collapse(c: Rgb) -> Pix {
    if c.data.chunks_exact(3).all(|p| p[0] == p[1] && p[1] == p[2]) {
        Pix::Gray(Gray {
            w: c.w,
            h: c.h,
            data: c.data.iter().step_by(3).copied().collect(),
        })
    } else {
        Pix::Rgb(c)
    }
}

impl Gray {
    /// Line by line from an 8 bit gray buffer.
    pub fn from_raw(w: usize, h: usize, data: Vec<u8>) -> Result<Gray> {
        check_len(w, h, 1, data.len())?;
        Ok(Gray { w, h, data })
    }
    /// Gray from an RGB buffer using Leptonica luminance (`GetPixRectGrey`). Tesseract scales a colour image
    /// as colour first, then converts to gray; use `Pix::from_rgb` for a bit-exact result.
    pub fn from_rgb(w: usize, h: usize, rgb: &[u8]) -> Result<Gray> {
        check_len(w, h, 3, rgb.len())?;
        Ok(rgb_to_gray(&Rgb {
            w,
            h,
            data: rgb.to_vec(),
        }))
    }
    /// From an RGBA buffer: blend onto white + luminance (see the `from_rgb` note).
    pub fn from_rgba(w: usize, h: usize, rgba: &[u8]) -> Result<Gray> {
        check_len(w, h, 4, rgba.len())?;
        Ok(rgb_to_gray(&blend_rgba(w, h, rgba)?))
    }
    /// Loads a PNG file as gray (luminance at full resolution if colour). For colour PNGs use `Pix::open`
    /// for a bit-identical result with Tesseract.
    pub fn load_png(path: &str) -> Result<Gray> {
        Ok(Pix::open(path)?.to_gray())
    }
}

/// Byte limit of the PNG decoder (the png crate default is 64 MB; raised for large scans).
const PNG_BYTE_LIMIT: usize = 1 << 30;

impl Pix {
    /// Loads a PNG file as Tesseract sees it (see the module note).
    pub fn open(path: &str) -> Result<Pix> {
        let bytes = std::fs::read(path).map_err(|e| Error::io(path, e))?;
        Pix::decode_png(&bytes)
    }
    /// Line by line from an r,g,b buffer.
    pub fn from_rgb(w: usize, h: usize, data: Vec<u8>) -> Result<Pix> {
        check_len(w, h, 3, data.len())?;
        Ok(Pix::Rgb(Rgb { w, h, data }))
    }
    /// From an RGBA buffer; alpha is blended onto a white background as in Tesseract's PNG path.
    pub fn from_rgba(w: usize, h: usize, rgba: &[u8]) -> Result<Pix> {
        check_len(w, h, 4, rgba.len())?;
        Ok(Pix::Rgb(blend_rgba(w, h, rgba)?))
    }
    /// Decodes in-memory PNG data (Leptonica `pixReadMemPng` + Tesseract `SetImage` conversions).
    pub fn decode_png(bytes: &[u8]) -> Result<Pix> {
        let pe = |e: png::DecodingError| Error::Png(e.to_string());
        let mut dec = png::Decoder::new_with_limits(
            bytes,
            png::Limits {
                bytes: PNG_BYTE_LIMIT,
            },
        );
        dec.set_transformations(png::Transformations::STRIP_16);
        // not used, and it would be decompressed up to the byte limit
        dec.set_ignore_iccp_chunk(true);
        let mut rd = dec.read_info().map_err(pe)?;
        // libpng + Leptonica size limits, before the output buffer is allocated
        crate::io::png::check_header(rd.info())?;
        let palette = rd.info().palette.as_ref().map(|p| p.to_vec());
        let trns: Option<Vec<u8>> = rd.info().trns.as_ref().map(|t| t.to_vec());
        let mut buf = try_zeroed("png", rd.output_buffer_size())?;
        let fi = rd.next_frame(&mut buf).map_err(pe)?;
        let (w, h) = (fi.width as usize, fi.height as usize);
        let depth = fi.bit_depth as u8 as usize;
        let ls = fi.line_size;
        // the result can be up to 24 times as large as the image in the file (1 bpp with a colour palette)
        let gray = || -> Result<Gray> {
            check_converted(w, h, 1)?;
            let data = try_zeroed("png", w * h)?;
            Ok(Gray { w, h, data })
        };
        // sub-byte pixel read (MSB first)
        let sub = |y: usize, x: usize| -> usize {
            let row = &buf[y * ls..];
            if depth == 8 {
                return row[x] as usize;
            }
            let per = 8 / depth;
            let shift = 8 - depth * (x % per + 1);
            ((row[x / per] >> shift) & ((1u8 << depth) - 1)) as usize
        };
        let pix = match fi.color_type {
            png::ColorType::Grayscale => {
                if trns.is_some() {
                    // Leptonica: 1-channel without palette but with tRNS = "fully transparent" RGBA -> pixRemoveAlpha -> white
                    let mut g = gray()?;
                    g.data.fill(255);
                    Pix::Gray(g)
                } else {
                    let k = match depth {
                        1 => 255, // 1 bpp: png 0 = black -> 8 bpp 0; 1 -> 255
                        2 => 85,  // pixConvert2To8(0,85,170,255)
                        4 => 17,  // pixConvert4To8
                        _ => 1,
                    };
                    let mut g = gray()?;
                    for y in 0..h {
                        for x in 0..w {
                            g.data[y * w + x] = (sub(y, x) * k) as u8;
                        }
                    }
                    Pix::Gray(g)
                }
            }
            png::ColorType::GrayscaleAlpha => {
                let mut g = gray()?;
                for y in 0..h {
                    let row = &buf[y * ls..];
                    for x in 0..w {
                        g.data[y * w + x] = blend_on_white(row[2 * x], row[2 * x + 1]);
                    }
                }
                Pix::Gray(g)
            }
            png::ColorType::Rgb => {
                let mut data = try_with_capacity("png", w * h * 3)?;
                for y in 0..h {
                    data.extend_from_slice(&buf[y * ls..y * ls + w * 3]);
                }
                collapse(Rgb { w, h, data })
            }
            png::ColorType::Rgba => {
                let mut rgba = try_with_capacity("png", w * h * 4)?;
                for y in 0..h {
                    rgba.extend_from_slice(&buf[y * ls..y * ls + w * 4]);
                }
                collapse(blend_rgba(w, h, &rgba)?)
            }
            png::ColorType::Indexed => {
                let pal =
                    palette.ok_or_else(|| Error::Png("indexed PNG without a palette".into()))?;
                let ncol = pal.len() / 3;
                let color = |i: usize| -> [u8; 3] {
                    if i < ncol {
                        [pal[3 * i], pal[3 * i + 1], pal[3 * i + 2]]
                    } else {
                        [0, 0, 0]
                    }
                };
                let has_color = (0..ncol).any(|i| {
                    let c = color(i);
                    c[0] != c[1] || c[1] != c[2]
                }); // pixcmapHasColor
                if let Some(tr) = &trns {
                    // palette with tRNS -> RGBA (missing alpha entries opaque) -> blend onto white
                    let mut rgba = try_with_capacity("png", w * h * 4)?;
                    for y in 0..h {
                        for x in 0..w {
                            let i = sub(y, x);
                            let c = color(i);
                            rgba.extend_from_slice(&[
                                c[0],
                                c[1],
                                c[2],
                                tr.get(i).copied().unwrap_or(255),
                            ]);
                        }
                    }
                    collapse(blend_rgba(w, h, &rgba)?)
                } else if has_color && (depth == 8 || depth == 1) {
                    // 8 bpp: pixScale expands the palette to full colour; 1 bpp: REMOVE_CMAP_BASED_ON_SRC at read time
                    check_converted(w, h, 3)?;
                    let mut data = try_with_capacity("png", w * h * 3)?;
                    for y in 0..h {
                        for x in 0..w {
                            data.extend_from_slice(&color(sub(y, x)));
                        }
                    }
                    Pix::Rgb(Rgb { w, h, data })
                } else {
                    // colourless palette or 2/4 bpp (SetImage: REMOVE_CMAP_TO_GRAYSCALE): graymap
                    let pal_rgb = Rgb {
                        w: 1 << depth,
                        h: 1,
                        data: (0..1usize << depth).flat_map(color).collect(),
                    };
                    let mut gm = rgb_to_gray(&pal_rgb).data;
                    for v in gm.iter_mut().skip(ncol) {
                        *v = 0; // graymap calloc: indices outside the palette are 0
                    }
                    let mut g = gray()?;
                    for y in 0..h {
                        for x in 0..w {
                            g.data[y * w + x] = gm[sub(y, x)];
                        }
                    }
                    Pix::Gray(g)
                }
            }
        };
        Ok(pix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(p: &Pix) -> Option<&Gray> {
        match p {
            Pix::Gray(g) => Some(g),
            _ => None,
        }
    }
    fn rgb(p: &Pix) -> Option<&Rgb> {
        match p {
            Pix::Rgb(c) => Some(c),
            _ => None,
        }
    }

    #[test]
    fn lum_gray_identity() {
        // r==g==b means lum(v,v,v)==v: reducing the gray-equivalent RGB to Gray relies on this equality
        for v in 0..=255u8 {
            assert_eq!(luminance(v, v, v), v);
        }
    }

    #[test]
    fn lum_known_values() {
        // Leptonica 1.87 (pixConvertRGBToLuminance) outputs
        assert_eq!(luminance(255, 0, 0), 77);
        assert_eq!(luminance(0, 255, 0), 128);
        assert_eq!(luminance(0, 0, 255), 51);
        assert_eq!(luminance(255, 255, 255), 255);
        assert_eq!(luminance(10, 20, 30), 19);
    }

    #[test]
    fn blend_known_values() {
        // pixRemoveAlpha outputs (produced with Leptonica 1.87)
        assert_eq!(blend_on_white(0, 0), 255);
        assert_eq!(blend_on_white(0, 255), 0);
        assert_eq!(blend_on_white(200, 255), 200);
        assert_eq!(blend_on_white(0, 1), 253);
        assert_eq!(blend_on_white(255, 1), 254);
        assert_eq!(blend_on_white(0, 128), 126);
        assert_eq!(blend_on_white(170, 9), 252);
    }

    #[test]
    fn raw_constructors_validate() {
        assert!(Gray::from_raw(2, 2, vec![0; 3]).is_err());
        assert!(Gray::from_rgb(2, 2, &[0; 11]).is_err());
        assert!(Pix::from_rgba(1, 1, &[0; 3]).is_err());
        assert!(Pix::from_rgb(1, 1, vec![0; 4]).is_err());
        assert!(Gray::from_raw(usize::MAX, 2, vec![]).is_err());
        let g = Gray::from_rgba(2, 1, &[0, 0, 0, 0, 0, 0, 0, 255]).unwrap();
        assert_eq!(g.data, vec![255, 0]);
        let g = Gray::from_rgb(1, 1, &[255, 0, 0]).unwrap();
        assert_eq!(g.data, vec![77]);
    }

    /// Produces a test image with the png crate.
    fn encode(
        w: u32,
        h: u32,
        ct: png::ColorType,
        bd: png::BitDepth,
        data: &[u8],
        pal: Option<&[u8]>,
        trns: Option<&[u8]>,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut e = png::Encoder::new(&mut out, w, h);
            e.set_color(ct);
            e.set_depth(bd);
            if let Some(p) = pal {
                e.set_palette(p.to_vec());
            }
            if let Some(t) = trns {
                e.set_trns(t.to_vec());
            }
            let mut wr = e.write_header().unwrap();
            wr.write_image_data(data).unwrap();
        }
        out
    }

    #[test]
    fn png_variants() {
        use png::{BitDepth as B, ColorType as C};
        let dec = |b: Vec<u8>| Pix::decode_png(&b).unwrap();
        // 1 bit gray: 0 black, 1 white
        let p = dec(encode(
            8,
            1,
            C::Grayscale,
            B::One,
            &[0b1010_0000],
            None,
            None,
        ));
        assert_eq!(gray(&p).unwrap().data, vec![255, 0, 255, 0, 0, 0, 0, 0]);
        // 2 bit gray: multiples of 85; 4 bit: multiples of 17; 16 bit: high byte
        assert_eq!(
            dec(encode(
                4,
                1,
                C::Grayscale,
                B::Two,
                &[0b00_01_10_11],
                None,
                None
            ))
            .to_gray()
            .data,
            vec![0, 85, 170, 255]
        );
        assert_eq!(
            dec(encode(2, 1, C::Grayscale, B::Four, &[0x3f], None, None))
                .to_gray()
                .data,
            vec![51, 255]
        );
        assert_eq!(
            dec(encode(
                2,
                1,
                C::Grayscale,
                B::Sixteen,
                &[0x12, 0xff, 0xab, 0x01],
                None,
                None
            ))
            .to_gray()
            .data,
            vec![0x12, 0xab]
        );
        // gray with tRNS: Leptonica "fully transparent" -> white
        assert_eq!(
            dec(encode(
                2,
                1,
                C::Grayscale,
                B::Eight,
                &[0, 10],
                None,
                Some(&[0, 0])
            ))
            .to_gray()
            .data,
            vec![255, 255]
        );
        // gray+alpha -> blend onto white
        let p = dec(encode(
            2,
            1,
            C::GrayscaleAlpha,
            B::Eight,
            &[0, 128, 50, 255],
            None,
            None,
        ));
        assert_eq!(gray(&p).unwrap().data, vec![126, 50]);
        // RGB stays colour; a gray-equivalent RGB reduces to Gray
        let p = dec(encode(1, 1, C::Rgb, B::Eight, &[255, 0, 0], None, None));
        assert_eq!(rgb(&p).unwrap().data, vec![255, 0, 0]);
        let p = dec(encode(1, 1, C::Rgb, B::Eight, &[7, 7, 7], None, None));
        assert_eq!(gray(&p).unwrap().data, vec![7]);
        // RGBA: transparent -> white
        assert_eq!(
            dec(encode(1, 1, C::Rgba, B::Eight, &[0, 0, 0, 0], None, None))
                .to_gray()
                .data,
            vec![255]
        );
        // 8 bit colour palette -> Rgb; colourless palette -> graymap
        let pal = [255, 0, 0, 0, 0, 255];
        let p = dec(encode(
            2,
            1,
            C::Indexed,
            B::Eight,
            &[0, 1],
            Some(&pal),
            None,
        ));
        assert_eq!(rgb(&p).unwrap().data, vec![255, 0, 0, 0, 0, 255]);
        let p = dec(encode(
            2,
            1,
            C::Indexed,
            B::Eight,
            &[1, 0],
            Some(&[9, 9, 9, 200, 200, 200]),
            None,
        ));
        assert_eq!(gray(&p).unwrap().data, vec![200, 9]);
        // 4 bit colour palette: SetImage graymap (luminance)
        let p = dec(encode(2, 1, C::Indexed, B::Four, &[0x01], Some(&pal), None));
        assert_eq!(gray(&p).unwrap().data, vec![77, 51]);
        // corrupt data / nonexistent file
        assert!(matches!(Pix::decode_png(b"not a png"), Err(Error::Png(_))));
        assert!(matches!(
            Pix::open("/nonexistent/x.png"),
            Err(Error::Io { .. })
        ));
    }
}
