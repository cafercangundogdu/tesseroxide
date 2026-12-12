// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/api/baseapi.cpp, src/ccmain/thresholder.cpp
//   (C) Copyright 2006, Google Inc.
//   (C) Copyright 2008, Google Inc.
// Derived from Leptonica 1.87.0 (https://github.com/DanBloomberg/leptonica),
// BSD-2-Clause: src/readfile.c, src/pix1.c, src/pixconv.c, src/rotateorth.c,
// src/tiffio.c and related files listed in NOTICE
//   Copyright (C) 2001 Leptonica.  All rights reserved.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, sections 1 and 2.

//! Image file readers: bit-exact equivalent of Leptonica `pixRead` (1.87) + the Tesseract `SetImage` path.
//!
//! There are two layers:
//! - [`Image`]: Leptonica `PIX` after `pixRead` (depth, spp, palette, resolution, input format,
//!   pixel values). Places that need the "original image", such as PDF output, use this.
//! - [`Image::to_pix`]: the image Tesseract sees for recognition from this PIX ([`crate::Pix`]: 8 bpp gray or
//!   RGB). The rules are identical to the `image.rs` module note (bit-exact with `Pix::decode_png` for PNG).
//!
//! Supported formats (pixel-for-pixel identical to the libraries Leptonica uses):
//! PNG, JPEG (8 bit: sequential/progressive Huffman or arithmetic, lossless; libjpeg-turbo `JDCT_ISLOW` +
//! "fancy" upsampling bit-exact port), TIFF (multipage, BigTIFF; uncompressed, LZW, Deflate, PackBits,
//! CCITT RLE/G3/G4, JPEG, ZSTD, LZMA), BMP, PNM (P1–P7),
//! GIF (single frame), WebP, JPEG 2000 (JP2 + raw J2K; OpenJPEG 2.5.4 + Leptonica bit-exact, 8 bit only). EXIF orientation is ignored as in Leptonica;
//! the TIFF `Orientation` tag, however, is applied as in Leptonica.
use crate::error::{Error, Result};
use crate::image::blend_on_white;
use crate::netinput::{Pix, Rgb};
use crate::preprocess::Gray;

mod bmp;
mod ccitt;
#[cfg(test)]
mod ccitt_ref;
mod gif;
pub(crate) mod inflate;
mod jp2;
mod lzw;
pub use jp2::pdf_header as jp2_pdf_header;
pub mod jpeg;
pub(crate) mod png;
mod pnm;
mod tiff;
mod webp;

/// TIFF compression type (Leptonica `IFF_TIFF_*` distinction).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TiffCompression {
    /// uncompressed or a type other than the following ones (`IFF_TIFF`)
    None,
    PackBits,
    /// CCITT modified Huffman (compression 2, `IFF_TIFF_RLE`)
    Rle,
    G3,
    G4,
    Lzw,
    /// Adobe Deflate (8); old Deflate (32946) counts as `IFF_TIFF` in Leptonica
    Zip,
    Jpeg,
}

/// File format (Leptonica `IFF_*` equivalent).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageFormat {
    Unknown,
    Bmp,
    Jpeg,
    Png,
    Tiff { compression: TiffCompression },
    Pnm,
    Ps,
    Gif,
    Jp2,
    WebP,
    Pdf,
    Spix,
}

impl ImageFormat {
    /// Leptonica `IFF_*` numeric code (imageio.h).
    pub fn iff(&self) -> i32 {
        match self {
            ImageFormat::Unknown => 0,
            ImageFormat::Bmp => 1,
            ImageFormat::Jpeg => 2,
            ImageFormat::Png => 3,
            ImageFormat::Tiff { compression } => match compression {
                TiffCompression::None => 4,
                TiffCompression::PackBits => 5,
                TiffCompression::Rle => 6,
                TiffCompression::G3 => 7,
                TiffCompression::G4 => 8,
                TiffCompression::Lzw => 9,
                TiffCompression::Zip => 10,
                TiffCompression::Jpeg => 17,
            },
            ImageFormat::Pnm => 11,
            ImageFormat::Ps => 12,
            ImageFormat::Gif => 13,
            ImageFormat::Jp2 => 14,
            ImageFormat::WebP => 15,
            ImageFormat::Pdf => 16,
            ImageFormat::Spix => 19,
        }
    }
    /// Is it TIFF (any compression)? Tesseract reads multipage in that case.
    pub fn is_tiff(&self) -> bool {
        matches!(self, ImageFormat::Tiff { .. })
    }
}

/// Format of the in-memory data (`findFileFormatBuffer`; for TIFF the compression is also determined
/// with `findTiffCompression`, as in `findFileFormat(filename)`).
pub fn detect_format(bytes: &[u8]) -> ImageFormat {
    let b = |i: usize| bytes.get(i).copied().unwrap_or(0);
    if bytes.len() < 2 {
        return ImageFormat::Unknown;
    }
    if b(0) == b'B' && b(1) == b'M' {
        return ImageFormat::Bmp;
    }
    if (b(0) == b'I' && b(1) == b'I') || (b(0) == b'M' && b(1) == b'M') {
        return ImageFormat::Tiff {
            compression: tiff::first_compression(bytes),
        };
    }
    if b(0) == b'P' && (b'1'..=b'7').contains(&b(1)) {
        return ImageFormat::Pnm;
    }
    if b(0) == 0xff && b(1) == 0xd8 {
        return ImageFormat::Jpeg;
    }
    if bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) {
        return ImageFormat::Png;
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return ImageFormat::Gif;
    }
    if bytes.starts_with(&[0xff, 0x4f, 0xff, 0x51])
        || bytes.starts_with(&[
            0, 0, 0, 0x0c, 0x6a, 0x50, 0x20, 0x20, 0x0d, 0x0a, 0x87, 0x0a,
        ])
    {
        return ImageFormat::Jp2;
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return ImageFormat::WebP;
    }
    if bytes.starts_with(b"%!PS-Adobe") {
        return ImageFormat::Ps;
    }
    if bytes.starts_with(b"%PDF-1") {
        return ImageFormat::Pdf;
    }
    if bytes.starts_with(b"spix") {
        return ImageFormat::Spix;
    }
    ImageFormat::Unknown
}

/// Leptonica `PIX` equivalent (`pixRead` output).
///
/// Pixels are stored at their native depth (as in Leptonica, so a 1 bpp A4 page takes ~1 MB, not 35 MB):
/// - depth 1, 2, 4, 8, 16: rows of [`Image::bpl`] bytes, top to bottom; sub-byte pixels packed MSB first
///   (Leptonica / PNG / TIFF order), 16 bpp big-endian; the padding bits at the end of a row are always 0.
///   Leptonica values: at 1 bpp 1 = black; palette index if palettized.
/// - depth 32: one `0xRRGGBBAA` word per pixel (identical to `pixGetPixel`; the alpha byte may be 0 or 255
///   depending on the reader).
///
/// [`Image::get`] / [`Image::set`] read and write one pixel value at any depth; [`Image::row`] /
/// [`Image::raster`] (depth ≤ 16) and [`Image::words`] (depth 32) give the storage itself. `w`, `h` and
/// `depth` describe the storage: change them only through the constructors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    /// 1, 2, 4, 8, 16 or 32
    pub depth: u8,
    /// samples/pixel: 1, 3 or 4 (3/4 only at 32 bpp)
    pub spp: u8,
    /// palette (r, g, b, a)
    pub cmap: Option<Vec<[u8; 4]>>,
    /// resolution (ppi; 0 if unknown), with Leptonica's rounding
    pub xres: i32,
    pub yres: i32,
    pub format: ImageFormat,
    raster: Raster,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Raster {
    /// depth ≤ 16: packed rows
    Bytes(Vec<u8>),
    /// depth 32: one word per pixel
    Words(Vec<u32>),
}

/// Bytes per row of a packed image (`w` pixels at `depth` bpp; 4 bytes per pixel at 32 bpp).
#[inline]
pub fn bytes_per_line(w: usize, depth: u8) -> usize {
    match depth {
        32 => 4 * w,
        d => (w * d as usize).div_ceil(8),
    }
}

/// Reads pixel `x` of a packed row (depth ≤ 16).
#[inline]
fn get_packed(row: &[u8], x: usize, depth: u8) -> u32 {
    match depth {
        8 => row[x] as u32,
        16 => (row[2 * x] as u32) << 8 | row[2 * x + 1] as u32,
        d => {
            let d = d as usize;
            let bit = x * d;
            ((row[bit / 8] >> (8 - d - bit % 8)) as u32) & ((1 << d) - 1)
        }
    }
}

/// Writes pixel `x` of a packed row (depth ≤ 16; `v` is masked to the depth).
#[inline]
fn set_packed(row: &mut [u8], x: usize, depth: u8, v: u32) {
    match depth {
        8 => row[x] = v as u8,
        16 => {
            row[2 * x] = (v >> 8) as u8;
            row[2 * x + 1] = v as u8;
        }
        d => {
            let d = d as usize;
            let bit = x * d;
            let shift = 8 - d - bit % 8;
            let mask = (((1u32 << d) - 1) as u8) << shift;
            row[bit / 8] = (row[bit / 8] & !mask) | (((v as u8) << shift) & mask);
        }
    }
}

impl Image {
    /// Image filled with zeros (`pixCreate`; spp=3 at 32 bpp), of any size. Panics if the memory is not
    /// available.
    pub fn new(w: usize, h: usize, depth: u8) -> Image {
        Image::zeros("image", w, h, depth).unwrap_or_else(|e| panic!("Image::new: {e}"))
    }

    /// `pixCreate` for a size that comes from a file: an error (`fmt`: its prefix) if the size is over Leptonica's
    /// limits ([`check_pix_create`]) or the memory is not available.
    pub(crate) fn try_new(fmt: &str, w: usize, h: usize, depth: u8) -> Result<Image> {
        check_pix_create(fmt, w, h, depth as u32)?;
        Image::zeros(fmt, w, h, depth)
    }

    fn zeros(fmt: &str, w: usize, h: usize, depth: u8) -> Result<Image> {
        let raster = if depth == 32 {
            Raster::Words(try_zeroed(fmt, w * h)?)
        } else {
            Raster::Bytes(try_zeroed(fmt, bytes_per_line(w, depth) * h)?)
        };
        Ok(Image::with_raster(w, h, depth, raster))
    }

    fn with_raster(w: usize, h: usize, depth: u8, raster: Raster) -> Image {
        Image {
            w,
            h,
            depth,
            spp: if depth == 32 { 3 } else { 1 },
            cmap: None,
            xres: 0,
            yres: 0,
            format: ImageFormat::Unknown,
            raster,
        }
    }

    /// From packed rows (depth 1/2/4/8/16; `data.len() == bytes_per_line(w, depth) * h`, row padding bits 0).
    pub fn from_raster(w: usize, h: usize, depth: u8, data: Vec<u8>) -> Image {
        assert!(
            depth != 32 && data.len() == bytes_per_line(w, depth) * h,
            "from_raster: {w}x{h}x{depth} with {} bytes",
            data.len()
        );
        Image::with_raster(w, h, depth, Raster::Bytes(data))
    }

    /// From one `0xRRGGBBAA` word per pixel (32 bpp, spp=3).
    pub fn from_words(w: usize, h: usize, data: Vec<u32>) -> Image {
        assert_eq!(data.len(), w * h, "from_words: {w}x{h}");
        Image::with_raster(w, h, 32, Raster::Words(data))
    }

    /// From one value per pixel at any depth (the pre-packing representation; values are masked to the depth).
    pub fn from_values(w: usize, h: usize, depth: u8, values: &[u32]) -> Image {
        assert_eq!(values.len(), w * h, "from_values: {w}x{h}");
        if depth == 32 {
            return Image::from_words(w, h, values.to_vec());
        }
        let mut img = Image::new(w, h, depth);
        for y in 0..h {
            img.set_row_values(y, &values[y * w..(y + 1) * w]);
        }
        img
    }

    /// Bytes per row of the storage ([`bytes_per_line`]).
    #[inline]
    pub fn bpl(&self) -> usize {
        bytes_per_line(self.w, self.depth)
    }

    /// The packed rows (depth ≤ 16). Panics at 32 bpp (use [`Image::words`]).
    #[inline]
    pub fn raster(&self) -> &[u8] {
        match &self.raster {
            Raster::Bytes(b) => b,
            Raster::Words(_) => panic!("Image::raster on a 32 bpp image"),
        }
    }
    #[inline]
    pub fn raster_mut(&mut self) -> &mut [u8] {
        match &mut self.raster {
            Raster::Bytes(b) => b,
            Raster::Words(_) => panic!("Image::raster_mut on a 32 bpp image"),
        }
    }
    /// The pixel words (32 bpp). Panics at other depths (use [`Image::raster`]).
    #[inline]
    pub fn words(&self) -> &[u32] {
        match &self.raster {
            Raster::Words(w) => w,
            Raster::Bytes(_) => panic!("Image::words on a {} bpp image", self.depth),
        }
    }
    #[inline]
    pub fn words_mut(&mut self) -> &mut [u32] {
        match &mut self.raster {
            Raster::Words(w) => w,
            Raster::Bytes(_) => panic!("Image::words_mut on a packed image"),
        }
    }
    /// Packed row `y` (depth ≤ 16).
    #[inline]
    pub fn row(&self, y: usize) -> &[u8] {
        let bpl = self.bpl();
        &self.raster()[y * bpl..(y + 1) * bpl]
    }
    #[inline]
    pub fn row_mut(&mut self, y: usize) -> &mut [u8] {
        let bpl = self.bpl();
        &mut self.raster_mut()[y * bpl..(y + 1) * bpl]
    }
    /// Word row `y` (32 bpp).
    #[inline]
    pub fn word_row(&self, y: usize) -> &[u32] {
        &self.words()[y * self.w..(y + 1) * self.w]
    }
    #[inline]
    pub fn word_row_mut(&mut self, y: usize) -> &mut [u32] {
        let w = self.w;
        &mut self.words_mut()[y * w..(y + 1) * w]
    }

    /// Pixel value (`pixGetPixel`).
    #[inline]
    pub fn get(&self, x: usize, y: usize) -> u32 {
        match &self.raster {
            Raster::Words(d) => d[y * self.w + x],
            Raster::Bytes(b) => get_packed(&b[y * self.bpl()..], x, self.depth),
        }
    }
    /// Sets a pixel value (`pixSetPixel`; masked to the depth).
    #[inline]
    pub fn set(&mut self, x: usize, y: usize, v: u32) {
        let (w, bpl, depth) = (self.w, self.bpl(), self.depth);
        match &mut self.raster {
            Raster::Words(d) => d[y * w + x] = v,
            Raster::Bytes(b) => set_packed(&mut b[y * bpl..], x, depth, v),
        }
    }
    /// Sets row `y` from one value per pixel (`vals.len() == w`).
    pub fn set_row_values(&mut self, y: usize, vals: &[u32]) {
        match self.depth {
            32 => self.word_row_mut(y).copy_from_slice(vals),
            8 => {
                for (o, &v) in self.row_mut(y).iter_mut().zip(vals) {
                    *o = v as u8;
                }
            }
            d => {
                let row = self.row_mut(y);
                row.fill(0);
                for (x, &v) in vals.iter().enumerate() {
                    set_packed(row, x, d, v);
                }
            }
        }
    }
    /// Row `y` as one value per pixel.
    pub fn row_values(&self, y: usize) -> Vec<u32> {
        if self.depth == 32 {
            return self.word_row(y).to_vec();
        }
        let row = self.row(y);
        (0..self.w)
            .map(|x| get_packed(row, x, self.depth))
            .collect()
    }
    /// All pixels as one value per pixel, row by row (the pre-packing representation).
    pub fn values(&self) -> Vec<u32> {
        if self.depth == 32 {
            return self.words().to_vec();
        }
        let mut v = Vec::with_capacity(self.w * self.h);
        for y in 0..self.h {
            v.extend(self.row_values(y));
        }
        v
    }
    /// Heap bytes held by the pixels.
    pub fn pixel_bytes(&self) -> usize {
        match &self.raster {
            Raster::Bytes(b) => b.len(),
            Raster::Words(w) => 4 * w.len(),
        }
    }

    /// Is this Tesseract's binary (1 bpp) path? (`ImageThresholder::IsBinary`: no thresholding is done.)
    pub fn is_binary(&self) -> bool {
        self.depth == 1
    }

    /// `pixInvert` (used for 1 and 8 bpp; the row padding stays 0).
    pub(crate) fn invert(&mut self) {
        let (w, h, depth) = (self.w, self.h, self.depth);
        match &mut self.raster {
            Raster::Words(d) => d.iter_mut().for_each(|v| *v = !*v),
            Raster::Bytes(b) => {
                let bpl = bytes_per_line(w, depth);
                let tail_bits = (w * depth as usize) % 8;
                let last_mask: u8 = if tail_bits == 0 {
                    0xff
                } else {
                    !(0xffu8 >> tail_bits)
                };
                for row in b.chunks_exact_mut(bpl.max(1)).take(h) {
                    row.iter_mut().for_each(|v| *v = !*v);
                    if let Some(l) = row.last_mut() {
                        *l &= last_mask;
                    }
                }
            }
        }
    }
    /// `pixFlipTB`
    pub(crate) fn flip_tb(&mut self) {
        let h = self.h;
        let unit = if self.depth == 32 { self.w } else { self.bpl() };
        fn flip<T>(d: &mut [T], unit: usize, h: usize) {
            for y in 0..h / 2 {
                let (a, b) = d.split_at_mut((h - 1 - y) * unit);
                a[y * unit..y * unit + unit].swap_with_slice(&mut b[..unit]);
            }
        }
        match &mut self.raster {
            Raster::Words(d) => flip(d, unit, h),
            Raster::Bytes(b) => flip(b, unit, h),
        }
    }
    /// `pixFlipLR`
    pub(crate) fn flip_lr(&mut self) {
        match self.depth {
            32 => {
                let w = self.w.max(1);
                for row in self.words_mut().chunks_exact_mut(w) {
                    row.reverse();
                }
            }
            8 => {
                let bpl = self.bpl().max(1);
                for row in self.raster_mut().chunks_exact_mut(bpl) {
                    row.reverse();
                }
            }
            _ => {
                for y in 0..self.h {
                    let mut v = self.row_values(y);
                    v.reverse();
                    self.set_row_values(y, &v);
                }
            }
        }
    }
    /// `pixRotate90`: `dir` = 1 clockwise, -1 counterclockwise (`fmt`: see [`Image::try_new`]).
    pub(crate) fn rotate90(&self, fmt: &str, dir: i32) -> Result<Image> {
        let (w, h) = (self.w, self.h);
        let mut d = Image::try_new(fmt, h, w, self.depth)?;
        (d.spp, d.cmap, d.xres, d.yres, d.format) = (
            self.spp,
            self.cmap.clone(),
            self.xres,
            self.yres,
            self.format,
        );
        for y in 0..h {
            for x in 0..w {
                // clockwise: (x, y) -> (h-1-y, x); reverse: (x, y) -> (y, w-1-x)
                let (nx, ny) = if dir == 1 {
                    (h - 1 - y, x)
                } else {
                    (y, w - 1 - x)
                };
                d.set(nx, ny, self.get(x, y));
            }
        }
        Ok(d)
    }

    /// `out` (a new image of the same size) with the resolution and format of this one, spp `spp` and the pixels
    /// `f(value)`. Fast paths for 1/8 bpp sources through a lookup table.
    fn map_pixels(&self, mut out: Image, spp: u8, f: impl Fn(u32) -> u32) -> Image {
        let depth = out.depth;
        (out.spp, out.xres, out.yres, out.format) = (spp, self.xres, self.yres, self.format);
        if self.depth <= 8 && (depth == 8 || depth == 32) {
            let lut: Vec<u32> = (0..1u32 << self.depth).map(&f).collect();
            for y in 0..self.h {
                let src = self.row(y);
                if depth == 8 {
                    let o = out.row_mut(y);
                    for (x, ov) in o.iter_mut().enumerate().take(self.w) {
                        *ov = lut[get_packed(src, x, self.depth) as usize] as u8;
                    }
                } else {
                    let o = out.word_row_mut(y);
                    for (x, ov) in o.iter_mut().enumerate() {
                        *ov = lut[get_packed(src, x, self.depth) as usize];
                    }
                }
            }
            return out;
        }
        for y in 0..self.h {
            let v: Vec<u32> = self.row_values(y).into_iter().map(&f).collect();
            out.set_row_values(y, &v);
        }
        out
    }

    /// `pixRemoveColormap(pixs, REMOVE_CMAP_BASED_ON_SRC)` (`fmt`: see [`Image::try_new`]; the new image can be up
    /// to 32 times as large).
    pub(crate) fn remove_colormap_based_on_src(self, fmt: &str) -> Result<Image> {
        let Some(cmap) = self.cmap.clone() else {
            return Ok(self);
        };
        let opaque = cmap.iter().all(|c| c[3] == 255);
        let color = cmap.iter().any(|c| c[0] != c[1] || c[0] != c[2]);
        let bw = cmap.len() == 2
            && !color
            && ((cmap[0][0] == 0 && cmap[1][0] == 255) || (cmap[0][0] == 255 && cmap[1][0] == 0));
        if !opaque || color {
            let lut: Vec<u32> = cmap
                .iter()
                .map(|c| {
                    let rgb = (c[0] as u32) << 24 | (c[1] as u32) << 16 | (c[2] as u32) << 8;
                    if opaque { rgb } else { rgb | c[3] as u32 }
                })
                .collect();
            let out = Image::try_new(fmt, self.w, self.h, 32)?;
            return Ok(self.map_pixels(out, if opaque { 3 } else { 4 }, |v| {
                lut.get(v as usize).copied().unwrap_or(0)
            }));
        }
        if self.depth == 1 && bw {
            let mut d = Image { cmap: None, ..self };
            let v0 = cmap[0][0] as u32 * 3;
            let v1 = cmap[1][0] as u32 * 3;
            if v0 < v1 {
                d.invert();
            }
            return Ok(d);
        }
        let gm = graymap(&cmap, self.depth);
        let out = Image::try_new(fmt, self.w, self.h, 8)?;
        Ok(self.map_pixels(out, 1, |v| gm[v as usize] as u32))
    }

    /// The Leptonica image Tesseract keeps after `SetImage` (`GetInputImage()`; 5.5.4, unchanged since 5.5.3):
    /// - `TessBaseAPI::SetImage`: if spp=4 **and PNG**, `pixRemoveAlpha` (blending onto white; result
    ///   32 bpp, spp=3, alpha byte 0 — `composeRGBPixel`); for other formats alpha stays as is.
    /// - `ImageThresholder::SetImage`: 2/4 bpp -> `pixConvertTo8(.., false)` (with a palette
    ///   `graymap` via `REMOVE_CMAP_TO_GRAYSCALE`, otherwise multiples of 85/17); everything else is copied
    ///   (in 5.5.4 `SetImage` does NOT remove the palette: 8 bpp palettized and 1/16/32 bpp stay as is).
    ///
    /// The input format (`format`) and resolution are preserved (`pixCopy` / `pixCreateTemplate`).
    pub fn tesseract_input(&self) -> Image {
        self.tesseract_input_cow().into_owned()
    }

    /// [`Image::tesseract_input`] without copying when Tesseract keeps the image as is.
    pub fn tesseract_input_cow(&self) -> std::borrow::Cow<'_, Image> {
        use std::borrow::Cow;
        if self.depth == 32 && self.spp == 4 && self.format == ImageFormat::Png {
            let data = self
                .words()
                .iter()
                .map(|&v| {
                    let a = v as u8;
                    let c = |s: u32| blend_on_white((v >> s) as u8, a) as u32;
                    (c(24) << 24) | (c(16) << 16) | (c(8) << 8)
                })
                .collect();
            return Cow::Owned(Image {
                spp: 3,
                ..self.header(Raster::Words(data))
            });
        }
        if self.depth == 2 || self.depth == 4 {
            let out = Image::new(self.w, self.h, 8);
            return Cow::Owned(match &self.cmap {
                Some(cmap) => {
                    let gm = graymap(cmap, self.depth);
                    self.map_pixels(out, 1, |v| gm[v as usize] as u32)
                }
                None => {
                    let k = if self.depth == 2 { 85 } else { 17 };
                    self.map_pixels(out, 1, |v| v * k)
                }
            });
        }
        Cow::Borrowed(self)
    }

    /// The image fields with the given pixels and without the palette (to build derived images).
    fn header(&self, raster: Raster) -> Image {
        Image {
            w: self.w,
            h: self.h,
            depth: self.depth,
            spp: self.spp,
            cmap: None,
            xres: self.xres,
            yres: self.yres,
            format: self.format,
            raster,
        }
    }

    /// The image without its pixels: same header and palette, 0x0 storage-less pixels (`w`, `h` and `depth`
    /// keep their values for the callers that only need them; the pixel accessors must not be used).
    pub fn header_only(&self) -> Image {
        let raster = if self.depth == 32 {
            Raster::Words(Vec::new())
        } else {
            Raster::Bytes(Vec::new())
        };
        Image {
            cmap: self.cmap.clone(),
            ..self.header(raster)
        }
    }

    /// The image Tesseract uses for recognition from this image (built on [`Image::tesseract_input`]):
    ///
    /// - 1 bpp: Tesseract uses the raw bits even with a palette (binary path and `pixConvert1To8(255, 0)`):
    ///   1 -> 0 (black), 0 -> 255.
    /// - 8 bpp palettized: full color if colored (`pixScale` expands the palette), otherwise `graymap`.
    /// - 16 bpp: Tesseract does not handle this depth consistently (Otsu sees 2 "channels"); the
    ///   `pixConvertTo8` (most significant byte) from the LSTM path is assumed.
    /// - 32 bpp: RGB (alpha ignored for non-PNG formats); if all pixels are r==g==b it is reduced to
    ///   `Pix::Gray` (bit-exact result).
    ///
    /// The result can be much larger than the image (a 1 bpp image grows 8 times). This function converts an
    /// image of any size and panics if the memory is not available; [`Image::try_to_pix`] returns an error.
    pub fn to_pix(&self) -> Pix {
        self.convert(false)
            .unwrap_or_else(|e| panic!("Image::to_pix: {e}"))
    }

    /// [`Image::to_pix`] for images of untrusted files: an error if the result would take 2^31 bytes or more
    /// (Leptonica's limit for an image) or the memory is not available.
    pub fn try_to_pix(&self) -> Result<Pix> {
        self.convert(true)
    }

    /// [`Image::to_pix`] consuming the image: an 8 bpp gray image without palette hands its pixel buffer to
    /// the result (no copy).
    pub fn into_pix(self) -> Pix {
        match self.take_gray() {
            Ok(p) => p,
            Err(i) => i.to_pix(),
        }
    }

    /// [`Image::into_pix`] with the errors of [`Image::try_to_pix`].
    pub fn try_into_pix(self) -> Result<Pix> {
        match self.take_gray() {
            Ok(p) => Ok(p),
            Err(i) => i.try_to_pix(),
        }
    }

    /// The pixel buffer of an 8 bpp gray image without palette as a `Pix`; any other image is given back.
    fn take_gray(self) -> std::result::Result<Pix, Image> {
        match self {
            Image {
                w,
                h,
                depth: 8,
                cmap: None,
                raster: Raster::Bytes(data),
                ..
            } => Ok(Pix::Gray(Gray { w, h, data })),
            i => Err(i),
        }
    }

    /// [`Image::to_pix`]; `limited`: with the size limit of [`Image::try_to_pix`].
    fn convert(&self, limited: bool) -> Result<Pix> {
        if self.depth == 32 && self.spp == 4 && self.format == ImageFormat::Png {
            return self.tesseract_input_cow().lstm_view(limited);
        }
        // 2/4 bpp: the same values as from the 8 bpp image of `tesseract_input`, without that image
        self.lstm_view(limited)
    }

    fn lstm_view(&self, limited: bool) -> Result<Pix> {
        let (w, h) = (self.w, self.h);
        let pixels = |channels: usize| -> Result<Vec<u8>> {
            if limited {
                check_converted(w, h, channels)?;
            }
            try_zeroed("image", w * h * channels)
        };
        // 8 bpp gray through a lookup table on the source value (1/2/4/8 bpp)
        let gray_lut = |lut: &dyn Fn(u32) -> u8| -> Result<Pix> {
            let table: Vec<u8> = (0..1u32 << self.depth.min(8)).map(lut).collect();
            let mut data = pixels(1)?;
            for y in 0..h {
                let (src, o) = (self.row(y), &mut data[y * w..(y + 1) * w]);
                match self.depth {
                    8 => {
                        for (ov, &v) in o.iter_mut().zip(src) {
                            *ov = table[v as usize];
                        }
                    }
                    1 => {
                        let (t0, t1) = (table[0], table[1]);
                        for (o8, &byte) in o.chunks_mut(8).zip(src) {
                            for (k, ov) in o8.iter_mut().enumerate() {
                                *ov = if byte & (0x80 >> k) != 0 { t1 } else { t0 };
                            }
                        }
                    }
                    d => {
                        for (x, ov) in o.iter_mut().enumerate() {
                            *ov = table[get_packed(src, x, d) as usize];
                        }
                    }
                }
            }
            Ok(Pix::Gray(Gray { w, h, data }))
        };
        match self.depth {
            1 => gray_lut(&|v| if v & 1 != 0 { 0 } else { 255 }),
            2 | 4 | 8 => match &self.cmap {
                Some(cmap) => {
                    let color = cmap.iter().any(|c| c[0] != c[1] || c[0] != c[2]);
                    if self.depth == 8 && color {
                        let mut data = pixels(3)?;
                        for (o, &v) in data.chunks_exact_mut(3).zip(self.raster()) {
                            let c = cmap.get(v as usize).copied().unwrap_or([0; 4]);
                            o.copy_from_slice(&c[..3]);
                        }
                        Ok(Pix::Rgb(Rgb { w, h, data }))
                    } else {
                        let gm = graymap(cmap, self.depth);
                        gray_lut(&|v| gm[v as usize])
                    }
                }
                None if self.depth == 8 => {
                    let mut data = try_with_capacity("image", w * h)?;
                    data.extend_from_slice(self.raster());
                    Ok(Pix::Gray(Gray { w, h, data }))
                }
                None => {
                    let k = if self.depth == 2 { 85 } else { 17 };
                    gray_lut(&|v| (v * k) as u8)
                }
            },
            16 => {
                let mut data = pixels(1)?;
                for y in 0..h {
                    for (o, p) in data[y * w..(y + 1) * w]
                        .iter_mut()
                        .zip(self.row(y).chunks_exact(2))
                    {
                        *o = p[0];
                    }
                }
                Ok(Pix::Gray(Gray { w, h, data }))
            }
            _ => {
                let words = self.words();
                // r == g == b everywhere: gray (see `collapse`), decided before building the RGB copy
                if words.iter().all(|&v| {
                    (v >> 24) as u8 == (v >> 16) as u8 && (v >> 16) as u8 == (v >> 8) as u8
                }) {
                    let mut data = pixels(1)?;
                    for (o, &v) in data.iter_mut().zip(words) {
                        *o = (v >> 24) as u8;
                    }
                    return Ok(Pix::Gray(Gray { w, h, data }));
                }
                let mut data = pixels(3)?;
                for (o, &v) in data.chunks_exact_mut(3).zip(words) {
                    o.copy_from_slice(&[(v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8]);
                }
                Ok(Pix::Rgb(Rgb { w, h, data }))
            }
        }
    }
}

/// `pixRemoveColormap(.., REMOVE_CMAP_TO_GRAYSCALE)` gray table (0.3/0.5/0.2 float weights, +0.5);
/// out-of-palette indices are 0.
fn graymap(cmap: &[[u8; 4]], depth: u8) -> Vec<u8> {
    let mut gm = vec![0u8; 1usize << depth.min(8)];
    for (i, c) in cmap.iter().enumerate().take(gm.len()) {
        let v = 0.3f32 * c[0] as f32 + 0.5f32 * c[1] as f32 + 0.2f32 * c[2] as f32;
        gm[i] = (v as f64 + 0.5) as u32 as u8;
    }
    gm
}

/// Leptonica `pixCreateHeader` size limits (pix1.c, 1.87): `wpl < 2^24` and `4 * wpl * h < 2^31` bytes.
/// Readers call this BEFORE allocating large buffers (the sizes in the header are not trusted); in Leptonica
/// `pixCreate` fails at these sizes and reading returns an error. In the `fuzzing` configuration Leptonica's
/// `FUZZING_BUILD_MODE_UNSAFE_FOR_PRODUCTION` limits also apply (> 64 MB, width/height > 20000).
pub(crate) fn check_pix_create(fmt: &str, w: usize, h: usize, d: u32) -> Result<()> {
    if w == 0 || h == 0 || w > i32::MAX as usize || h > i32::MAX as usize {
        return err(fmt, format!("invalid size {w}x{h}"));
    }
    let wpl = (w as u64 * d as u64).div_ceil(32);
    if wpl > (1 << 24) - 1 {
        return err(fmt, format!("wpl >= 2^24 (w = {w}, h = {h}, d = {d})"));
    }
    let bytes = 4 * wpl * h as u64;
    if bytes > (1 << 31) - 1 {
        return err(
            fmt,
            format!("requested bytes >= 2^31 (w = {w}, h = {h}, d = {d})"),
        );
    }
    #[cfg(fuzzing)]
    if bytes > 1 << 26 || w > 20000 || h > 20000 {
        return err(fmt, "fuzzer requested > 64 MB or > 20K; refused");
    }
    Ok(())
}

/// What Leptonica prints (after "Error in ") when its `pixCreate` refuses a size, see [`check_pix_create`]. The
/// function that called it adds a line of its own.
pub(crate) fn pix_create_lines(w: usize, h: usize, d: u32) -> Vec<String> {
    let (wi, hi) = (w as i32, h as i32);
    let wpl = (w as u64 * d as u64).div_ceil(32);
    let mut v = vec![];
    let reason = if wi <= 0 {
        "width must be > 0"
    } else if hi <= 0 {
        "height must be > 0"
    } else {
        v.push(format!(
            "pixCreateHeader: requested w = {w}, h = {h}, d = {d}"
        ));
        if wpl > (1 << 24) - 1 {
            "wpl >= 2^24"
        } else {
            "requested bytes >= 2^31"
        }
    };
    v.push(format!("pixCreateHeader: {reason}"));
    v.push("pixCreateNoInit: pixd not made".into());
    v.push("pixCreate: pixd not made".into());
    v
}

/// Size limit of the buffers a decoded image is converted to for recognition ([`Image::try_to_pix`]): below
/// 2^31 bytes like an image itself. `channels`: bytes per pixel of the result.
pub(crate) fn check_converted(w: usize, h: usize, channels: usize) -> Result<()> {
    match w.checked_mul(h).and_then(|n| n.checked_mul(channels)) {
        Some(n) if n <= i32::MAX as usize => Ok(()),
        _ => Err(Error::ImageTooLarge {
            w,
            h,
            reason: format!("2^31 bytes or more at {channels} bytes per pixel"),
        }),
    }
}

pub(crate) fn err<T>(fmt: &str, msg: impl std::fmt::Display) -> Result<T> {
    Err(Error::InvalidInput(format!("{fmt}: {msg}")))
}
pub(crate) fn unsupported<T>(fmt: &str, msg: impl std::fmt::Display) -> Result<T> {
    Err(Error::Unsupported(format!("{fmt}: {msg}")))
}

/// Decodes all pages of the in-memory image. TIFF: read along the directory chain like Tesseract's
/// `ProcessPagesMultipageTiff` loop; if a page cannot be read (and is not the first page), it stops there and returns
/// the pages before it without saying so: [`decode_pages`] also returns the reason. Other formats are single page
/// (GIF: error like Leptonica if there are multiple frames).
pub fn decode(bytes: &[u8]) -> Result<Vec<Image>> {
    decode_pages(bytes).map(|(pages, _)| pages)
}

/// [`decode`] and, if a TIFF has more pages than it returns, the error of the first one that is missing: pages after one
/// that cannot be read are not returned.
pub fn decode_pages(bytes: &[u8]) -> Result<(Vec<Image>, Option<Error>)> {
    let format = detect_format(bytes);
    let mut img = match format {
        ImageFormat::Tiff { .. } => return tiff::decode_all(bytes),
        ImageFormat::Bmp => bmp::decode(bytes)?,
        ImageFormat::Jpeg => jpeg::decode_leptonica(bytes)?,
        ImageFormat::Png => png::decode(bytes)?,
        ImageFormat::Pnm => pnm::decode(bytes)?,
        ImageFormat::Gif => gif::decode(bytes)?,
        ImageFormat::WebP => webp::decode(bytes)?,
        ImageFormat::Jp2 => jp2::decode(bytes)?,
        ImageFormat::Ps | ImageFormat::Pdf => {
            return unsupported(
                "ps/pdf",
                "PostScript/PDF cannot be read (Leptonica cannot either)",
            );
        }
        ImageFormat::Spix => return unsupported("spix", "spix cannot be read"),
        ImageFormat::Unknown => return err("image", "unknown format"),
    };
    // pixReadStream: the input format is the findFileFormat result
    img.format = format;
    check_cmap(&img)?;
    Ok((vec![img], None))
}

/// The first page of the in-memory image ([`decode`]`[0]` with the same errors; of a TIFF only the first page is
/// decoded).
pub fn decode_first(bytes: &[u8]) -> Result<Image> {
    if detect_format(bytes).is_tiff() {
        let mut it = tiff::Pages::new(bytes);
        return match it.next() {
            Some(img) => Ok(img),
            None => match it.stop {
                Some(s) => Err(s.error),
                None => err("tiff", "missing page"),
            },
        };
    }
    decode(bytes).map(|mut v| v.swap_remove(0))
}

/// The pages of a TIFF decoded one at a time, like [`decode`] (which collects them) but without keeping them
/// all in memory. After the iteration has ended, [`TiffPages::stop_lines`] gives the messages for the page where
/// reading stopped.
pub(crate) struct TiffPages<'a>(tiff::Pages<'a>);

impl<'a> TiffPages<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> TiffPages<'a> {
        TiffPages(tiff::Pages::new(bytes))
    }
    /// Whether the directory chain goes on after the last page read (also if the next page cannot be read).
    pub(crate) fn has_next(&self) -> bool {
        self.0.off != 0
    }
    /// Why reading stopped before the end of the directory chain: the lines Leptonica prints
    /// (`Error in pixReadFromTiffStream: ...`) where this reader knows them, otherwise a line of our own with the page
    /// number (Leptonica prints nothing if libtiff cannot read the directory, and some pages only this reader cannot
    /// read). `wanted`: index of the only page that is asked for; Leptonica does not read the pages before it.
    pub(crate) fn stop_lines(&self, wanted: Option<usize>) -> Vec<String> {
        let Some(s) = &self.0.stop else {
            return vec![];
        };
        if !s.lines.is_empty() && wanted.is_none_or(|i| i + 1 == s.page) {
            return s.lines.iter().map(|l| format!("Error in {l}")).collect();
        }
        let reason = match &s.error {
            Error::InvalidInput(m) => m.strip_prefix("tiff: ").unwrap_or(m).to_string(),
            Error::Unsupported(m) => {
                format!("unsupported: {}", m.strip_prefix("tiff: ").unwrap_or(m))
            }
            e => e.to_string(),
        };
        let rest = if s.page > 1 { ", stopping there" } else { "" };
        vec![format!(
            "Error: cannot read page {} of the TIFF file{rest}: {reason}",
            s.page
        )]
    }
}

impl Iterator for TiffPages<'_> {
    type Item = Image;
    fn next(&mut self) -> Option<Image> {
        self.0.next()
    }
}

/// Whether libtiff would open the TIFF (header and first directory readable), without decoding any page.
pub(crate) fn tiff_opens(bytes: &[u8]) -> bool {
    tiff::opens(bytes)
}

/// Number of TIFF directories (pages before decoding: an upper bound of what [`TiffPages`] yields).
pub(crate) fn tiff_directory_count(bytes: &[u8]) -> usize {
    tiff::directory_count(bytes)
}

/// `pixcmapIsValid(cmap, pix)`: the palette must not be empty, must not be longer than 2^depth, and the pixel
/// values must not exceed the palette size.
pub(crate) fn check_cmap(img: &Image) -> Result<()> {
    if let Some(c) = &img.cmap
        && (img.depth > 8
            || c.is_empty()
            || c.len() > 1 << img.depth
            || max_value(img) as usize >= c.len())
    {
        return err("palette", "invalid palette");
    }
    Ok(())
}

/// Largest pixel value of a packed image (depth ≤ 8).
fn max_value(img: &Image) -> u32 {
    if img.depth == 8 {
        return img.raster().iter().copied().max().unwrap_or(0) as u32;
    }
    let mut m = 0;
    for y in 0..img.h {
        let row = img.row(y);
        for x in 0..img.w {
            m = m.max(get_packed(row, x, img.depth));
        }
    }
    m
}

/// Reads all pages of the file as Leptonica PIX equivalents.
pub fn read_images(path: impl AsRef<std::path::Path>) -> Result<Vec<Image>> {
    let p = path.as_ref();
    let bytes = std::fs::read(p).map_err(|e| Error::Io {
        path: p.display().to_string(),
        source: e,
    })?;
    decode(&bytes)
}

/// Reads all pages of the file in the form Tesseract sees for recognition (see [`Image::try_to_pix`]).
pub fn read_image(path: impl AsRef<std::path::Path>) -> Result<Vec<Pix>> {
    read_images(path)?.iter().map(Image::try_to_pix).collect()
}

#[cfg(test)]
mod tests;

/// Integer types (all bytes zero = the value 0), for [`try_zeroed`].
///
/// # Safety
/// Only for types whose all-zero bytes are a valid value.
pub(crate) unsafe trait Integer: Copy {}
// SAFETY: every bit pattern of an integer is a valid value.
unsafe impl Integer for u8 {}
// SAFETY: as above.
unsafe impl Integer for i16 {}
// SAFETY: as above.
unsafe impl Integer for i32 {}
// SAFETY: as above.
unsafe impl Integer for u32 {}

/// `n` zeros; an error (`fmt`: its prefix) instead of aborting the process if the memory is not available: the
/// sizes come from the file, and an image below Leptonica's limits can still need gigabytes.
///
/// Like `vec![0; n]` this is `calloc`: large buffers come straight from fresh (untouched) pages. On Linux they can
/// be marked for transparent huge pages (`MADV_HUGEPAGE`) before the decoder writes them, so the first write faults in
/// 2 MB pages instead of thousands of 4 KB pages — opt-in only (`TESSEROXIDE_DECODE_HUGEPAGE=1`): on a long-running,
/// fragmented host with `defrag=madvise` every first touch runs synchronous direct compaction, and in a
/// multi-threaded process the page migrations cost TLB-shootdown IPIs to all CPUs (much slower than the 4 KB
/// faults it saves). The packed image storage keeps these buffers small anyway.
pub(crate) fn try_zeroed<T: Integer>(fmt: &str, n: usize) -> Result<Vec<T>> {
    if n == 0 {
        return Ok(Vec::new());
    }
    let Ok(layout) = std::alloc::Layout::array::<T>(n) else {
        return no_memory(fmt, n, size_of::<T>());
    };
    // SAFETY: `n` is not 0 and no `Integer` is zero-sized, so neither is the layout.
    let p = unsafe { std::alloc::alloc_zeroed(layout) }.cast::<T>();
    if p.is_null() {
        return no_memory(fmt, n, size_of::<T>());
    }
    #[cfg(target_os = "linux")]
    hugepage_hint(p as usize, layout.size());
    // SAFETY: `p` comes from the global allocator with the layout of `n` values of `T`, and the zeros are valid
    // values (`Integer`).
    Ok(unsafe { Vec::from_raw_parts(p, n, n) })
}

/// An empty vector with room for `n` values, with the error of [`try_zeroed`]: for buffers that are filled in order.
pub(crate) fn try_with_capacity<T>(fmt: &str, n: usize) -> Result<Vec<T>> {
    let mut v = Vec::new();
    match v.try_reserve_exact(n) {
        Ok(()) => Ok(v),
        Err(_) => no_memory(fmt, n, size_of::<T>()),
    }
}

fn no_memory<T>(fmt: &str, n: usize, size: usize) -> Result<T> {
    err(
        fmt,
        format!("cannot allocate {} bytes", n.saturating_mul(size)),
    )
}

#[cfg(target_os = "linux")]
fn hugepage_hint(p: usize, len: usize) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var("TESSEROXIDE_DECODE_HUGEPAGE").is_ok_and(|v| v == "1")) {
        return;
    }
    const HUGE: usize = 2 << 20;
    if len < 8 * HUGE {
        return;
    }
    unsafe extern "C" {
        fn madvise(addr: *mut std::ffi::c_void, len: usize, advice: i32) -> i32;
    }
    const MADV_HUGEPAGE: i32 = 14;
    let start = p.next_multiple_of(HUGE);
    let end = (p + len) & !(HUGE - 1);
    if end > start {
        // SAFETY: the range lies inside the live allocation; MADV_HUGEPAGE only changes the paging policy.
        unsafe {
            madvise(start as *mut std::ffi::c_void, end - start, MADV_HUGEPAGE);
        }
    }
}
