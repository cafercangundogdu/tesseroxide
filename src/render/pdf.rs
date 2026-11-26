// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/api/pdfrenderer.cpp, src/api/pdf_ttf.h
//   (C) Copyright 2011, Google Inc.
//   (C) Copyright 2020, Google Inc.
// Derived from Leptonica 1.87.0 (https://github.com/DanBloomberg/leptonica),
// BSD-2-Clause: src/pdfio1.c, src/pdfio2.c, src/tiffio.c,
// src/utils1.c and related files listed in NOTICE
//   Copyright (C) 2001 Leptonica.  All rights reserved.
// Derived from libtiff 4.7.2 (https://libtiff.gitlab.io/libtiff/),
// libtiff license: libtiff/tif_dirwrite.c
//   Copyright (c) 1988-1997 Sam Leffler
//   Copyright (c) 1991-1997 Silicon Graphics, Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, sections 1, 2 and 4.

//! Searchable PDF: `TessPDFRenderer` (pdfrenderer.cpp) + Leptonica `l_generateCIDataForPdf` image
//! embedding decisions (pdfio1.c / pdfio2.c).
//!
//! The structure is identical to Tesseract: object numbers and order, glyphless font (pdf.ttf embedded),
//! per-word `Tm`/`Td` positioning, `Tz` horizontal stretching, UTF-16BE `TJ` strings, writing `/Pages`
//! last, xref and trailer. Image:
//! - JPEG input file: file as-is `/DCTDecode` (byte-identical),
//! - JPEG 2000 (JP2) input file: file as-is `/JPXDecode`,
//! - non-interlaced PNG that is not 1-bit/alpha/16-bit: IDAT data as-is (`/Predictor 14`),
//! - others (TIFF, BMP, PNM, GIF, WebP, ...): Leptonica `selectDefaultPdfEncoding` (1 bpp → CCITT G4
//!   as libtiff writes it, including the directory alignment byte; multicolor 8/32 bpp → JPEG,
//!   otherwise Flate).
//!
//! **Byte-identical** to Tesseract 5.5.4 (Homebrew, macOS arm64: Leptonica 1.87.0, libtiff 4.7.2,
//! system zlib 1.2.12, libjpeg-turbo 3.2.0), checked with the CLI on the 38
//! images of the Tesseract test set × PSM 3/6 and on generated TIFF (none/G3/G4/LZW/PackBits/
//! Deflate/JPEG, LSB fill order, multi-strip, multi-page with mixed compressions, 1/8/16/24/32 bpp,
//! palette), PNG (1/2/8/16 bpp, palette, gray+alpha, RGBA, interlaced), JPEG (gray, color,
//! progressive), JPEG 2000, WebP, BMP, PNM and GIF inputs. Compression via the [`super::zlib`] zlib
//! port, JPEG re-encoding `render::jpegenc`, G4 `render::g4`. Differences:
//! - `/CreationDate` (local time and UTC offset, as Leptonica writes it) is the time of writing, so two
//!   runs agree only within the same second; it can be pinned with [`super::RenderOptions::timestamp`].
//!   On Windows it is written in UTC (`Z00'00'`).
//! - The pix text Leptonica reads from a G4 TIFF (`pixGetText`, TIFF ImageDescription) is not written
//!   as a JPEG COM marker.
use super::fmt::{fma64, g};
use super::{Doc, PageInput, RenderOptions, Renderer, TESSERACT_VERSION};
use crate::io::{Image, ImageFormat};
use crate::result::WritingDirection;
use crate::result::iter::{Level, ResultIter, StrongDirection};
use std::fmt::Write as _;
use std::io::Write;

/// Tesseract's embedded glyphless font (pdf_ttf.h, Apache-2.0).
pub static PDF_TTF: &[u8] = include_bytes!("pdf.ttf");

const K_CHAR_WIDTH: i32 = 2;

/// Page image to embed into the PDF: Tesseract `GetInputImage()` (the Leptonica PIX
/// after the SetImage transforms) and, if present, the input file bytes (for JPEG/PNG passthrough).
#[derive(Clone, Debug)]
pub struct PdfImage {
    pub pix: Image,
    /// the whole input file (for single-page JPEG/PNG; may also be `None` for multi-page TIFF)
    pub file: Option<Vec<u8>>,
}

impl PdfImage {
    /// From the `pixRead` output (with Tesseract's SetImage transforms applied) and the file bytes.
    pub fn new(read: &Image, file: Option<Vec<u8>>) -> PdfImage {
        PdfImage {
            pix: read.tesseract_input(),
            file,
        }
    }
}

/// Leptonica `L_COMP_DATA`
struct Cid {
    kind: Enc,
    data: Vec<u8>,
    w: usize,
    h: usize,
    bps: u32,
    spp: u32,
    ncolors: usize,
    cmaphex: String,
    predictor: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Enc {
    Flate,
    Jpeg,
    G4,
    /// JPEG 2000 file as-is (`L_JP2K_ENCODE`, `/JPXDecode`)
    Jp2k,
}

/// Leptonica `zlibCompress` (zlib 1.2.12 deflate port; see [`super::zlib`]).
pub fn zlib_compress(data: &[u8]) -> Vec<u8> {
    super::zlib::leptonica_compress(data)
}

/// `pixGetRasterData` (1/2/4/8 bpp packed, 16 bpp two bytes, 32 bpp RGB). For 1/2/4/8 bpp this is the
/// image storage itself (packed rows, padding bits 0).
fn raster_data(p: &Image) -> std::borrow::Cow<'_, [u8]> {
    use std::borrow::Cow;
    match p.depth {
        1 | 2 | 4 | 8 => Cow::Borrowed(p.raster()),
        16 => {
            // the high byte of each sample, then a zero byte
            let mut out = vec![0u8; 2 * p.w * p.h];
            for (o, s) in out.chunks_exact_mut(2).zip(p.raster().chunks_exact(2)) {
                o[0] = s[0];
            }
            Cow::Owned(out)
        }
        _ => {
            let mut out = Vec::with_capacity(3 * p.w * p.h);
            for &v in p.words() {
                out.extend_from_slice(&[(v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8]);
            }
            Cow::Owned(out)
        }
    }
}

fn cmap_hex(cols: &[[u8; 3]]) -> String {
    let mut s = String::from("< ");
    for c in cols {
        let _ = write!(s, "{:02x}{:02x}{:02x} ", c[0], c[1], c[2]);
    }
    s.push('>');
    s
}

/// `pixGenerateFlateData`
fn pix_flate(p: &Image) -> Cid {
    let conv;
    let t: &Image = if p.depth == 2 || p.depth == 4 || p.depth == 16 {
        // pixConvertTo8(cmapflag): 16 bpp upper byte; 2/4 bpp (no palette) multiples of 85/17
        let mut c = Image::new(p.w, p.h, 8);
        for y in 0..p.h {
            for x in 0..p.w {
                let v = p.get(x, y);
                c.set(
                    x,
                    y,
                    match p.depth {
                        16 => v >> 8,
                        2 if p.cmap.is_none() => v * 85,
                        4 if p.cmap.is_none() => v * 17,
                        _ => v,
                    },
                );
            }
        }
        c.cmap = p.cmap.clone();
        conv = c;
        &conv
    } else if p.depth == 32 && p.spp == 4 {
        let words = p
            .words()
            .iter()
            .map(|&v| {
                let a = (v & 0xff) as u8;
                let c = |s: u32| crate::image::blend_on_white(((v >> s) & 0xff) as u8, a) as u32;
                (c(24) << 24) | (c(16) << 16) | (c(8) << 8)
            })
            .collect();
        let mut c = Image::from_words(p.w, p.h, words);
        c.cmap = p.cmap.clone();
        conv = c;
        &conv
    } else {
        p
    };
    let d = t.depth as u32;
    let (spp, bps) = if d == 32 { (3, 8) } else { (1, d) };
    let (ncolors, cmaphex) = match &t.cmap {
        Some(c) => {
            let cols: Vec<[u8; 3]> = c.iter().map(|e| [e[0], e[1], e[2]]).collect();
            (cols.len(), cmap_hex(&cols))
        }
        None => (0, String::new()),
    };
    Cid {
        kind: Enc::Flate,
        data: zlib_compress(&raster_data(&t)),
        w: t.w,
        h: t.h,
        bps,
        spp,
        ncolors,
        cmaphex,
        predictor: false,
    }
}

/// `readHeaderJpeg`: (w, h, spp)
fn jpeg_header(b: &[u8]) -> Option<(usize, usize, u32)> {
    let mut i = 2;
    while i + 4 <= b.len() {
        if b[i] != 0xff {
            i += 1;
            continue;
        }
        let m = b[i + 1];
        if m == 0xff {
            i += 1;
            continue;
        }
        if m == 0xd8 || (0xd0..=0xd7).contains(&m) || m == 0x01 {
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if matches!(m, 0xc0..=0xcf) && !matches!(m, 0xc4 | 0xc8 | 0xcc) && i + 9 < b.len() {
            let h = u16::from_be_bytes([b[i + 5], b[i + 6]]) as usize;
            let w = u16::from_be_bytes([b[i + 7], b[i + 8]]) as usize;
            return Some((w, h, b[i + 9] as u32));
        }
        i += 2 + len;
    }
    None
}

/// `l_generateFlateDataPdf` (when given a PNG file)
fn png_flate(file: &[u8], pix: &Image) -> Option<Cid> {
    if file.len() < 33 || &file[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(file[16..20].try_into().ok()?) as usize;
    let h = u32::from_be_bytes(file[20..24].try_into().ok()?) as usize;
    let bps = file[24] as u32;
    let ctype = file[25];
    let interlaced = file[28] != 0;
    let spp = match ctype {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => 1,
    };
    let cmapflag = ctype == 3;
    if interlaced || bps == 1 || spp == 4 || spp == 2 {
        return Some(pix_flate(pix));
    }
    if bps == 16 {
        // l_generateFlateData(fname): the file is re-read (raw pixRead) and converted to Flate
        let raw = crate::io::decode(file).ok()?.into_iter().next()?;
        return Some(pix_flate(&raw));
    }
    let mut data = Vec::new();
    let mut cols: Option<Vec<[u8; 3]>> = None;
    let mut i = 16usize;
    while i < file.len() {
        let n = u32::from_be_bytes(file[i - 8..i - 4].try_into().ok()?) as usize;
        if n >= file.len() - i {
            return None;
        }
        let tag = &file[i - 4..i];
        if tag == b"IDAT" {
            data.extend_from_slice(&file[i..i + n]);
        }
        if cmapflag && cols.is_none() && tag == b"PLTE" {
            if n / 3 > (1 << bps) {
                return None;
            }
            cols = Some(
                file[i..i + n]
                    .chunks_exact(3)
                    .map(|c| [c[0], c[1], c[2]])
                    .collect(),
            );
        }
        i += n + 12;
    }
    if data.is_empty() {
        return None;
    }
    let (ncolors, cmaphex) = match cols {
        Some(c) if !c.is_empty() => (c.len(), cmap_hex(&c)),
        _ => (0, String::new()),
    };
    Some(Cid {
        kind: Enc::Flate,
        data,
        w,
        h,
        bps,
        spp,
        ncolors,
        cmaphex,
        predictor: true,
    })
}

/// `selectDefaultPdfEncoding`
fn default_encoding(p: &Image) -> Enc {
    match p.depth {
        8 if p.cmap.is_none() => {
            let factor = (((p.w * p.h) as f64 / 20000.0).sqrt() as usize).max(1);
            let mut seen = [false; 256];
            for y in (0..p.h).step_by(factor) {
                for x in (0..p.w).step_by(factor) {
                    seen[(p.get(x, y) & 0xff) as usize] = true;
                }
            }
            if seen.iter().filter(|&&s| s).count() < 20 {
                Enc::Flate
            } else {
                Enc::Jpeg
            }
        }
        1 => Enc::G4,
        _ if p.cmap.is_some() || p.depth == 2 || p.depth == 4 => Enc::Flate,
        8 | 32 => Enc::Jpeg,
        _ => Enc::Flate,
    }
}

/// `pixGenerateG4Data` (pdfio2.c): the pix is written as a single-strip G4 TIFF (`pixWrite(...,
/// IFF_TIFF_G4)`) and `extractG4DataFromFile` (tiffio.c) returns the bytes between the 8-byte header and
/// the first directory (`nbytes = diroff - 8`). libtiff places the directory on a word boundary
/// (`TIFFLinkDirectory` / `_TIFFWriteDirectorySec` in tif_dirwrite.c: `(EOF + 1) & ~1`), so an odd-length
/// G4 strip is followed by one zero pad byte that becomes part of the PDF image stream.
fn g4_tiff_strip(pix: &Image) -> Vec<u8> {
    let mut data = super::g4::encode(pix);
    if data.len() % 2 == 1 {
        data.push(0);
    }
    data
}

/// `l_generateCIDataForPdf(filename, pix, quality)`
fn generate_cid(img: &PdfImage, quality: i32) -> Option<Cid> {
    let pix = &img.pix;
    if let Some(file) = &img.file {
        match crate::io::detect_format(file) {
            ImageFormat::Jpeg => {
                if let Some((w, h, spp)) = jpeg_header(file) {
                    return Some(Cid {
                        kind: Enc::Jpeg,
                        data: file.clone(),
                        w,
                        h,
                        bps: 8,
                        spp,
                        ncolors: 0,
                        cmaphex: String::new(),
                        predictor: false,
                    });
                }
            }
            // l_generateJp2kData: the whole file is embedded; w/h/bps/spp from readHeaderMemJp2k
            ImageFormat::Jp2 => {
                if let Some((w, h, bps, spp, _xres)) = crate::io::jp2_pdf_header(file) {
                    return Some(Cid {
                        kind: Enc::Jp2k,
                        data: file.clone(),
                        w: w as usize,
                        h: h as usize,
                        bps,
                        spp,
                        ncolors: 0,
                        cmaphex: String::new(),
                        predictor: false,
                    });
                }
            }
            ImageFormat::Png => {
                if let Some(c) = png_flate(file, pix) {
                    return Some(c);
                }
            }
            _ => {}
        }
    }
    if pix.w == 0 || pix.h == 0 || (pix.w / pix.h).max(pix.h / pix.w) > 50 {
        return None;
    }
    let mut kind = default_encoding(pix);
    if pix.cmap.is_some()
        || (pix.depth < 8 && kind == Enc::Jpeg)
        || (pix.depth > 1 && kind == Enc::G4)
    {
        kind = Enc::Flate;
    }
    Some(match kind {
        Enc::G4 => Cid {
            kind: Enc::G4,
            data: g4_tiff_strip(pix),
            w: pix.w,
            h: pix.h,
            bps: 1,
            spp: 1,
            ncolors: 0,
            cmaphex: String::new(),
            predictor: false,
        },
        Enc::Jpeg => {
            let (data, spp) =
                super::jpegenc::encode_pix(pix, if quality <= 0 { 75 } else { quality });
            Cid {
                kind: Enc::Jpeg,
                data,
                w: pix.w,
                h: pix.h,
                bps: 8,
                spp,
                ncolors: 0,
                cmaphex: String::new(),
                predictor: false,
            }
        }
        // default_encoding never selects JPX
        Enc::Flate | Enc::Jp2k => pix_flate(pix),
    })
}

/// `imageToPDFObj`
fn image_to_pdf_obj(img: &PdfImage, objnum: usize, quality: i32) -> Option<Vec<u8>> {
    let cid = generate_cid(img, quality)?;
    let (filter, group4) = match cid.kind {
        Enc::Flate => ("/FlateDecode", ""),
        Enc::Jpeg => ("/DCTDecode", ""),
        Enc::G4 => ("/CCITTFaxDecode", "    /K -1\n"),
        Enc::Jp2k => ("/JPXDecode", ""),
    };
    let colorspace = if cid.ncolors > 0 {
        format!(
            "  /ColorSpace [ /Indexed /DeviceRGB {} {} ]\n",
            cid.ncolors - 1,
            cid.cmaphex
        )
    } else {
        match cid.spp {
            1 if cid.bps == 1 && img.pix.format == ImageFormat::Png => {
                "  /ColorSpace /DeviceGray\n  /Decode [1 0]\n".to_string()
            }
            1 => "  /ColorSpace /DeviceGray\n".to_string(),
            3 => "  /ColorSpace /DeviceRGB\n".to_string(),
            _ => return None,
        }
    };
    let predictor = if cid.predictor { 14 } else { 1 };
    let mut o = Vec::new();
    let _ = write!(
        o,
        "{objnum} 0 obj\n<<\n  /Length {}\n  /Subtype /Image\n",
        cid.data.len()
    );
    o.extend_from_slice(colorspace.as_bytes());
    let _ = write!(
        o,
        "  /Width {}\n  /Height {}\n  /BitsPerComponent {}\n  /Filter {filter}\n  /DecodeParms\n  <<\n    /Predictor {predictor}\n    /Colors {}\n{group4}    /Columns {}\n    /BitsPerComponent {}\n  >>\n>>\nstream\n",
        cid.w, cid.h, cid.bps, cid.spp, cid.w, cid.bps
    );
    o.extend_from_slice(&cid.data);
    o.extend_from_slice(b"endstream\nendobj\n");
    Some(o)
}

/// `prec`: round to 3 decimals, -0 -> 0.
fn prec(x: f64) -> f64 {
    let a = (x * 1000.0).round() / 1000.0;
    if a == 0.0 { 0.0 } else { a }
}

fn dist2(x1: i32, y1: i32, x2: i32, y2: i32) -> i64 {
    let (dx, dy) = ((x2 - x1) as i64, (y2 - y1) as i64);
    dx * dx + dy * dy
}

#[allow(clippy::too_many_arguments)]
fn word_baseline(
    wd: WritingDirection,
    ppi: f64,
    height: f64,
    w: [i32; 4],
    line: [i32; 4],
) -> (f64, f64, f64) {
    let [mut wx1, mut wy1, mut wx2, mut wy2] = w;
    if wd == WritingDirection::RightToLeft {
        std::mem::swap(&mut wx1, &mut wx2);
        std::mem::swap(&mut wy1, &mut wy2);
    }
    let [lx1, ly1, lx2, ly2] = line;
    let l2 = dist2(lx1, ly1, lx2, ly2) as f64;
    let (x, y);
    if l2 == 0.0 {
        x = lx1 as f64;
        y = ly1 as f64;
    } else {
        let num = (wx1 - lx2) as i64 * (lx2 - lx1) as i64 + (wy1 - ly2) as i64 * (ly2 - ly1) as i64;
        let t = num as i32 as f64 / l2;
        x = fma64(t, (lx2 - lx1) as f64, lx2 as f64);
        y = fma64(t, (ly2 - ly1) as f64, ly2 as f64);
    }
    let mut word_length = (dist2(wx1, wy1, wx2, wy2) as f64).sqrt();
    word_length = word_length * 72.0 / ppi;
    (x * 72.0 / ppi, height - (y * 72.0 / ppi), word_length)
}

fn affine(wd: WritingDirection, l: [i32; 4]) -> (f64, f64, f64, f64) {
    let theta = ((l[1] - l[3]) as f64).atan2((l[2] - l[0]) as f64);
    let (mut a, mut b, c, d) = (theta.cos(), theta.sin(), -theta.sin(), theta.cos());
    if wd == WritingDirection::RightToLeft {
        a = -a;
        b = -b;
    }
    (a, b, c, d)
}

fn clip_baseline(ppi: f64, x1: i32, y1: i32, x2: i32, y2: i32) -> [i32; 4] {
    let mut r = [x1, y1, x2, y2];
    let rise = (y2 - y1).abs() * 72;
    let run = (x2 - x1).abs() * 72;
    let ppi = ppi as i32;
    if rise < 2 * ppi && 2 * ppi < run {
        r[1] = (y1 + y2) / 2;
        r[3] = r[1];
    }
    r
}

/// `CodepointToUtf16be`
fn utf16be(code: u32, s: &mut String) -> bool {
    if (code > 0xD7FF && code < 0xE000) || code > 0x10FFFF {
        return false;
    }
    if code < 0x10000 {
        let _ = write!(s, "{code:04X}");
    } else {
        let a = code - 0x10000;
        let _ = write!(
            s,
            "{:04X}{:04X}",
            (0x03FF & (a >> 10)) + 0xD800,
            (0x03FF & a) + 0xDC00
        );
    }
    true
}

fn d8(x: f64) -> String {
    g(x, 8)
}

/// `GetPDFTextObjects`: page content stream (uncompressed).
pub fn pdf_text_objects(
    page: &crate::result::Page,
    width: f64,
    height: f64,
    textonly: bool,
) -> String {
    let ppi = page.dpi as f64;
    let (mut old_x, mut old_y) = (0.0f64, 0.0f64);
    let mut old_fontsize = 0;
    let mut old_wd = WritingDirection::LeftToRight;
    let mut new_block = true;
    let mut fontsize;
    let (mut a, mut b, mut c, mut d) = (1.0f64, 0.0f64, 0.0f64, 1.0f64);
    let mut s = String::new();
    let _ = write!(s, "q {} 0 0 {} 0 0 cm", d8(prec(width)), d8(prec(height)));
    if !textonly {
        s.push_str(" /Im1 Do");
    }
    s.push_str(" Q\n");
    let mut line = [0i32; 4];
    let mut it = ResultIter::new(page);
    while !it.empty(Level::Block) {
        if it.is_at_beginning_of(Level::Block) {
            if !it.block_kind().is_text() {
                it.next(Level::Block);
                continue;
            }
            s.push_str("BT\n3 Tr");
            old_fontsize = 0;
            new_block = true;
        }
        if it.is_at_beginning_of(Level::TextLine)
            && let Some([x1, y1, x2, y2]) = it.baseline(Level::TextLine)
        {
            line = clip_baseline(ppi, x1, y1, x2, y2);
        }
        if it.empty(Level::Word) {
            it.next(Level::Word);
            continue;
        }
        let (_, mut wd, _, _) = it.orientation();
        if wd != WritingDirection::TopToBottom {
            wd = match it.word_direction() {
                StrongDirection::LeftToRight => WritingDirection::LeftToRight,
                StrongDirection::RightToLeft => WritingDirection::RightToLeft,
                _ => old_wd,
            };
        }
        let wb = it.baseline(Level::Word).unwrap_or_default();
        // C++ GetWordBaseline(int writing_direction, int ppi, int height, ...): truncated to an integer
        let (x, y, word_length) =
            word_baseline(wd, ppi as i32 as f64, height as i32 as f64, wb, line);
        if wd != old_wd || new_block {
            (a, b, c, d) = affine(wd, line);
            let _ = write!(
                s,
                " {} {} {} {} {} {} Tm ",
                d8(prec(a)),
                d8(prec(b)),
                d8(prec(c)),
                d8(prec(d)),
                d8(prec(x)),
                d8(prec(y))
            );
            new_block = false;
        } else {
            let (dx, dy) = (x - old_x, y - old_y);
            let _ = write!(
                s,
                " {} {} Td ",
                d8(prec(fma64(dx, a, dy * b))),
                d8(prec(fma64(dx, c, dy * d)))
            );
        }
        old_x = x;
        old_y = y;
        old_wd = wd;
        fontsize = it.word_font_attributes().pointsize;
        if fontsize <= 0 {
            fontsize = 8;
        }
        if fontsize != old_fontsize {
            let _ = write!(s, "/f-0-0 {fontsize} Tf ");
            old_fontsize = fontsize;
        }
        let last_word_in_line = it.is_at_final_element(Level::TextLine, Level::Word);
        let last_word_in_block = it.is_at_final_element(Level::Block, Level::Word);
        let mut pdf_word = String::new();
        let mut pdf_word_len = 0;
        loop {
            if let Some(gr) = it.utf8_text(Level::Symbol).filter(|g| !g.is_empty()) {
                for ch in gr.chars() {
                    if utf16be(ch as u32, &mut pdf_word) {
                        pdf_word_len += 1;
                    }
                }
            }
            it.next(Level::Symbol);
            if it.empty(Level::Block) || it.is_at_beginning_of(Level::Word) {
                break;
            }
        }
        if it.is_at_beginning_of(Level::Word) {
            pdf_word.push_str("0020");
        }
        if word_length > 0.0 && pdf_word_len > 0 {
            let h_stretch =
                K_CHAR_WIDTH as f64 * prec(100.0 * word_length / (fontsize * pdf_word_len) as f64);
            let _ = write!(s, "{} Tz [ <{pdf_word}> ] TJ", d8(h_stretch));
        }
        if last_word_in_line {
            s.push_str(" \n");
        }
        if last_word_in_block {
            s.push_str("ET\n");
        }
    }
    s
}

/// `TessPDFRenderer` (.pdf).
pub struct PdfRenderer<W: Write> {
    doc: Doc<W>,
    opts: RenderOptions,
    obj: usize,
    offsets: Vec<u64>,
    pages: Vec<usize>,
    font: Vec<u8>,
}

impl<W: Write> PdfRenderer<W> {
    /// If `datadir` is given, `<datadir>/pdf.ttf` is read (as in Tesseract), otherwise the embedded font.
    pub fn new(out: W, opts: RenderOptions, datadir: Option<&std::path::Path>) -> Self {
        let font = datadir
            .and_then(|d| std::fs::read(d.join("pdf.ttf")).ok())
            .filter(|f| !f.is_empty())
            .unwrap_or_else(|| PDF_TTF.to_vec());
        PdfRenderer {
            doc: Doc::new(out),
            opts,
            obj: 0,
            offsets: vec![0],
            pages: Vec::new(),
            font,
        }
    }
    pub fn into_inner(self) -> W {
        self.doc.out
    }

    fn append(&mut self, b: &[u8]) -> std::io::Result<()> {
        self.doc.out.write_all(b)
    }
    fn append_object_diy(&mut self, size: usize) {
        let last = *self.offsets.last().unwrap();
        self.offsets.push(size as u64 + last);
        self.obj += 1;
    }
    fn append_object(&mut self, s: &[u8]) -> std::io::Result<()> {
        self.append_object_diy(s.len());
        self.append(s)
    }
    /// object with a compressed stream
    fn stream_object(&mut self, head_extra: &str, data: &[u8]) -> std::io::Result<()> {
        let comp = zlib_compress(data);
        let head = format!(
            "{} 0 obj\n<<\n  /Length {}{head_extra} /Filter /FlateDecode\n>>\nstream\n",
            self.obj,
            comp.len()
        );
        self.append(head.as_bytes())?;
        self.append(&comp)?;
        self.append(b"endstream\nendobj\n")?;
        self.append_object_diy(head.len() + comp.len() + 17);
        Ok(())
    }
}

impl<W: Write> Renderer for PdfRenderer<W> {
    fn begin_document(&mut self, title: &str) -> std::io::Result<()> {
        self.doc.title = title.into();
        self.doc.imagenum = -1;
        self.append_object(b"%PDF-1.5\n%\xDE\xAD\xBE\xEB\n")?;
        self.append_object(b"1 0 obj\n<<\n  /Type /Catalog\n  /Pages 2 0 R\n>>\nendobj\n")?;
        self.append_object(b"")?;
        self.append_object(
            b"3 0 obj\n<<\n  /BaseFont /GlyphLessFont\n  /DescendantFonts [ 4 0 R ]\n  /Encoding /Identity-H\n  /Subtype /Type0\n  /ToUnicode 6 0 R\n  /Type /Font\n>>\nendobj\n",
        )?;
        let s = format!(
            "4 0 obj\n<<\n  /BaseFont /GlyphLessFont\n  /CIDToGIDMap 5 0 R\n  /CIDSystemInfo\n  <<\n     /Ordering (Identity)\n     /Registry (Adobe)\n     /Supplement 0\n  >>\n  /FontDescriptor 7 0 R\n  /Subtype /CIDFontType2\n  /Type /Font\n  /DW {}\n>>\nendobj\n",
            1000 / K_CHAR_WIDTH
        );
        self.append_object(s.as_bytes())?;
        let map: Vec<u8> = (0..2 * (1 << 16)).map(|i| (i % 2) as u8).collect();
        self.stream_object("", &map)?;
        const CMAP: &str = "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo\n<<\n  /Registry (Adobe)\n  /Ordering (UCS)\n  /Supplement 0\n>> def\n/CMapName /Adobe-Identify-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n1 beginbfrange\n<0000> <FFFF> <0000>\nendbfrange\nendcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n";
        let s = format!(
            "6 0 obj\n<< /Length {} >>\nstream\n{CMAP}endstream\nendobj\n",
            CMAP.len()
        );
        self.append_object(s.as_bytes())?;
        let s = format!(
            "7 0 obj\n<<\n  /Ascent 1000\n  /CapHeight 1000\n  /Descent -1\n  /Flags 5\n  /FontBBox  [ 0 0 {} 1000 ]\n  /FontFile2 8 0 R\n  /FontName /GlyphLessFont\n  /ItalicAngle 0\n  /StemV 80\n  /Type /FontDescriptor\n>>\nendobj\n",
            1000 / K_CHAR_WIDTH
        );
        self.append_object(s.as_bytes())?;
        let font = std::mem::take(&mut self.font);
        let head = format!(
            "8 0 obj\n<<\n  /Length {}\n  /Length1 {}\n>>\nstream\n",
            font.len(),
            font.len()
        );
        self.append(head.as_bytes())?;
        self.append(&font)?;
        self.append(b"endstream\nendobj\n")?;
        self.append_object_diy(head.len() + font.len() + 17);
        self.font = font;
        Ok(())
    }

    fn add_page(&mut self, input: &PageInput) -> std::io::Result<()> {
        self.doc.imagenum += 1;
        let page = input.page;
        let ppi = page.dpi;
        let (pw, ph) = match input.image {
            Some(im) => (im.pix.w as f64, im.pix.h as f64),
            None => (page.width as f64, page.height as f64),
        };
        if ppi <= 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "PDF: missing resolution (dpi)",
            ));
        }
        let width = pw * 72.0 / ppi as f64;
        let height = ph * 72.0 / ppi as f64;
        let textonly = self.opts.textonly_pdf || input.image.is_none();
        let xobject = if !textonly {
            format!("/XObject << /Im1 {} 0 R >>\n", self.obj + 2)
        } else {
            String::new()
        };
        let s = format!(
            "{} 0 obj\n<<\n  /Type /Page\n  /Parent 2 0 R\n  /MediaBox [0 0 {width:.2} {height:.2}]\n  /Contents {} 0 R\n  /Resources\n  <<\n    {xobject}    /ProcSet [ /PDF /Text /ImageB /ImageI /ImageC ]\n    /Font << /f-0-0 3 0 R >>\n  >>\n>>\nendobj\n",
            self.obj,
            self.obj + 1
        );
        self.pages.push(self.obj);
        self.append_object(s.as_bytes())?;
        let text = pdf_text_objects(page, width, height, textonly);
        self.stream_object("", text.as_bytes())?;
        if !textonly {
            let img = input.image.unwrap();
            let obj = image_to_pdf_obj(img, self.obj, self.opts.jpg_quality).ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "PDF: could not build image object",
                )
            })?;
            self.append(&obj)?;
            self.append_object_diy(obj.len());
        }
        Ok(())
    }

    fn end_document(&mut self) -> std::io::Result<()> {
        let pages_obj = 2;
        let last = *self.offsets.last().unwrap();
        self.offsets[pages_obj] = last;
        let mut s = String::from("2 0 obj\n<<\n  /Type /Pages\n  /Kids [ ");
        for p in &self.pages {
            let _ = write!(s, "{p} 0 R ");
        }
        let _ = write!(s, "]\n  /Count {}\n>>\nendobj\n", self.pages.len());
        self.append(s.as_bytes())?;
        *self.offsets.last_mut().unwrap() += s.len() as u64;
        let mut title = String::from("FEFF");
        for ch in self.doc.title.clone().chars() {
            utf16be(ch as u32, &mut title);
        }
        let date = self
            .opts
            .timestamp
            .as_ref()
            .map(|t| t.pdf.clone())
            .unwrap_or_else(pdf_date_now);
        let s = format!(
            "{} 0 obj\n<<\n  /Producer (Tesseract {TESSERACT_VERSION})\n  /CreationDate (D:{date})\n  /Title <{title}>\n>>\nendobj\n",
            self.obj
        );
        self.append_object(s.as_bytes())?;
        let mut s = format!("xref\n0 {}\n0000000000 65535 f \n", self.obj);
        for i in 1..self.obj {
            let _ = writeln!(s, "{:010} 00000 n ", self.offsets[i]);
        }
        let _ = write!(
            s,
            "trailer\n<<\n  /Size {}\n  /Root 1 0 R\n  /Info {} 0 R\n>>\nstartxref\n{}\n%%EOF\n",
            self.obj,
            self.obj - 1,
            self.offsets.last().unwrap()
        );
        self.append(s.as_bytes())?;
        self.doc.out.flush()
    }
}

/// Leptonica `l_getFormattedDate`: local time "YYYYMMDDhhmmss" followed by the UTC offset
/// (`+03'00'`, `-04'30'`, `Z00'00'` for UTC). On Unix the offset and the local time come from the C
/// library exactly as Leptonica computes them (`gmtime_r` → `mktime` difference, `localtime_r`), so
/// `TZ` is honoured; elsewhere UTC is written.
pub fn pdf_date_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (local, offset) = local_time(secs).unwrap_or((secs, 0));
    format_pdf_date(local, offset)
}

/// `local` = local wall-clock time expressed as Unix seconds, `offset` = Leptonica's `gmt_offset` (seconds).
fn format_pdf_date(local: i64, offset: i64) -> String {
    let (y, mo, d, h, mi, s) = super::pagexml::civil(local);
    let sep = match offset.signum() {
        1 => '+',
        -1 => '-',
        _ => 'Z',
    };
    let a = offset.abs();
    format!(
        "{y:04}{mo:02}{d:02}{h:02}{mi:02}{s:02}{sep}{:02}'{:02}'",
        a / 3600,
        (a % 3600) / 60
    )
}

/// (local wall-clock time as Unix seconds, Leptonica `gmt_offset`) for the Unix time `ut`.
#[cfg(unix)]
fn local_time(ut: i64) -> Option<(i64, i64)> {
    use std::os::raw::{c_int, c_long};
    // `struct tm`: the nine standard `int` fields, then room for the BSD/glibc extensions
    // (`tm_gmtoff`, `tm_zone`), which are not read here.
    #[repr(C)]
    #[derive(Default)]
    struct Tm {
        sec: c_int,
        min: c_int,
        hour: c_int,
        mday: c_int,
        mon: c_int,
        year: c_int,
        wday: c_int,
        yday: c_int,
        isdst: c_int,
        _ext: [c_long; 4],
    }
    // `time_t` is `long` on the Unix targets this builds for.
    unsafe extern "C" {
        fn gmtime_r(t: *const c_long, tm: *mut Tm) -> *mut Tm;
        fn localtime_r(t: *const c_long, tm: *mut Tm) -> *mut Tm;
        fn mktime(tm: *mut Tm) -> c_long;
    }
    let t = c_long::try_from(ut).ok()?;
    let mut g = Tm::default();
    let mut l = Tm::default();
    // SAFETY: C library calls with valid pointers to a `struct tm`-compatible buffer (at least as large
    // as the platform's `struct tm`); they are reentrant (`_r` variants, `mktime` only reads the TZ state).
    let lt = unsafe {
        if gmtime_r(&t, &mut g).is_null() || localtime_r(&t, &mut l).is_null() {
            return None;
        }
        g.isdst = -1;
        mktime(&mut g)
    };
    // Leptonica: gmt_offset = (l_int32)difftime(ut, lt)
    let offset = ut - lt as i64;
    let days = days_from_civil(l.year as i64 + 1900, l.mon as i64 + 1, l.mday as i64);
    Some((
        days * 86400 + l.hour as i64 * 3600 + l.min as i64 * 60 + l.sec as i64,
        offset,
    ))
}

#[cfg(not(unix))]
fn local_time(_ut: i64) -> Option<(i64, i64)> {
    None
}

/// Days since 1970-01-01 for a proleptic Gregorian date (inverse of `pagexml::civil`).
#[cfg(any(unix, test))]
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Leptonica `l_getFormattedDate` layout: local time, sign, hours and minutes of the UTC offset.
    #[test]
    fn creation_date_format() {
        // 2026-11-11 06:59:08 UTC
        let ut = 1_794_380_348;
        assert_eq!(format_pdf_date(ut, 0), "20261111065908Z00'00'");
        assert_eq!(
            format_pdf_date(ut + 3 * 3600, 3 * 3600),
            "20261111095908+03'00'"
        );
        assert_eq!(
            format_pdf_date(ut - 16_200, -16_200),
            "20261111022908-04'30'"
        );
        for (y, m, d) in [(1970, 1, 1), (2000, 2, 29), (2026, 11, 11), (2100, 12, 31)] {
            let (yy, mm, dd, ..) = super::super::pagexml::civil(days_from_civil(y, m, d) * 86400);
            assert_eq!((yy, mm as i64, dd as i64), (y, m, d));
        }
        // the live value: 14 digits, then `Z00'00'` or a signed offset
        let now = pdf_date_now();
        let b = now.as_bytes();
        assert_eq!(b.len(), 21, "{now}");
        assert!(
            b[..14].iter().all(u8::is_ascii_digit)
                && b"Z+-".contains(&b[14])
                && &b[17..18] == b"'"
                && &b[20..] == b"'",
            "{now}"
        );
        #[cfg(unix)]
        {
            // local time minus the offset is UTC again
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64;
            let (local, offset) = local_time(secs).unwrap();
            assert!(
                (local - offset - secs).abs() <= 3600,
                "{local} {offset} {secs}"
            ); // DST transitions aside
        }
    }

    /// G4 image objects of 1 bpp inputs against Tesseract 5.5.4 (`tesseract IMG out --dpi 300 --psm 6 pdf`,
    /// object 11 cut out of the PDF): `g4_odd` encodes to 19 bytes and gets libtiff's directory alignment
    /// byte, `g4_even` encodes to an even length and gets none.
    #[test]
    fn g4_image_object_matches_tesseract() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/pdf");
        // tests/data is not part of the published crate
        if !dir.is_dir() {
            eprintln!("tests/data/pdf missing, skipped");
            return;
        }
        for (name, padded) in [("g4_odd", true), ("g4_even", false)] {
            let file = std::fs::read(dir.join(format!("{name}.pbm"))).unwrap();
            let want = std::fs::read(dir.join(format!("{name}.obj"))).unwrap();
            let read = crate::io::decode(&file).unwrap().remove(0);
            let img = PdfImage::new(&read, Some(file));
            assert_eq!(
                super::super::g4::encode(&img.pix).len() % 2 == 1,
                padded,
                "{name}"
            );
            let got = image_to_pdf_obj(&img, 11, 0).unwrap();
            assert!(
                got == want,
                "{name}:\n{}\n---\n{}",
                String::from_utf8_lossy(&got),
                String::from_utf8_lossy(&want)
            );
        }
    }
}
