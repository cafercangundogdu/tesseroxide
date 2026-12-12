// Derived from Leptonica 1.87.0 (https://github.com/DanBloomberg/leptonica),
// BSD-2-Clause: src/readfile.c, src/pngio.c, src/jpegio.c,
// src/tiffio.c and related files listed in NOTICE
//   Copyright (C) 2001 Leptonica.  All rights reserved.
//   Copyright (C) 2017 Milner Technologies, Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 2.

//! Imitation of Leptonica `pixRead` / `pixReadMem`: format detection on the Tesseract CLI's image reading path and
//! Leptonica (and libpng/libjpeg/openjpeg/giflib/libwebp) error lines for unreadable images.
//!
//! Pixel decoding lives in the `io` module; here only which message Leptonica writes on which branch is imitated
//! (readfile.c `pixRead`/`pixReadStream`/`pixReadMem`/`findFileFormatStream`, `fopenReadStream`,
//! bmpio.c/pnmio.c/pngio.c/jpegio.c/jp2kio.c/jp2kheader.c/gifio.c/webpio.c). Leptonica
//! errors are written straight to stderr regardless of `debug_file` (`lept_stderr`).
//!
//! For a file truncated in the JPEG entropy data, the line where Leptonica stops ("read error at scanline N;
//! nwarn = M") comes from `io::jpeg::leptonica_abort` (imitation of libjpeg-turbo reading).
use crate::io::{self, ImageFormat};

/// Leptonica/library lines (bytes: file names may not be UTF-8).
pub(crate) type Lines = Vec<Vec<u8>>;

fn line(out: &mut Lines, s: impl AsRef<[u8]>) {
    out.push(s.as_ref().to_vec());
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// `findFileFormatBuffer` (+ `findTiffCompression` on files): unrecognized format is `Unknown`. If `data` is
/// shorter than 12 bytes (in memory), the trailing zeros of the C string are read.
pub(crate) fn find_format_buffer(data: &[u8]) -> ImageFormat {
    let mut b = data.to_vec();
    if b.len() < 12 {
        b.resize(12, 0);
    }
    // `findFileFormatBuffer` does not look at TIFF compression; the caller checks with `tiff_opens` if needed
    io::detect_format(&b)
}

/// `findFileFormatStream`: a file shorter than 12 bytes is "truncated file" (format unknown); if TIFF cannot
/// be opened (`findTiffCompression` -> `fopenTiff` fails), "tif not opened" and the format is unknown.
pub(crate) fn find_format_stream(data: &[u8], out: &mut Lines) -> ImageFormat {
    if data.len() < 12 {
        line(out, "Error in findFileFormatStream: truncated file");
        return ImageFormat::Unknown;
    }
    let f = find_format_buffer(data);
    if f.is_tiff() && !tiff_opens(data) {
        line(out, "Error in findTiffCompression: tif not opened");
        return ImageFormat::Unknown;
    }
    f
}

/// Whether libtiff `TIFFClientOpen` (header + first directory) succeeds: `io`'s TIFF reader reports only in
/// these two cases that the TIFF header is invalid / the directory could not be read.
pub(crate) fn tiff_opens(data: &[u8]) -> bool {
    io::tiff_opens(data)
}

/// `fopenReadStream(filename)`: first the path, otherwise (as in Leptonica) only the file name (tail) in the working directory.
pub(crate) fn fopen_read_stream(name: &[u8], out: &mut Lines) -> Option<Vec<u8>> {
    let p = bytes_path(name);
    if let Ok(d) = std::fs::read(&p) {
        return Some(d);
    }
    let tail = match name.iter().rposition(|&c| c == b'/') {
        Some(k) => &name[k + 1..],
        None => name,
    };
    if let Ok(d) = std::fs::read(bytes_path(tail)) {
        return Some(d);
    }
    line(
        out,
        cat(&[
            b"Error in fopenReadStream: failed to open locally with tail ",
            tail,
            b" for filename ",
            name,
        ]),
    );
    None
}

#[cfg(unix)]
fn bytes_path(b: &[u8]) -> std::path::PathBuf {
    use std::os::unix::ffi::OsStrExt;
    std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b))
}
#[cfg(not(unix))]
fn bytes_path(b: &[u8]) -> std::path::PathBuf {
    std::path::PathBuf::from(String::from_utf8_lossy(b).into_owned())
}

/// `pixRead(filename)`: single page (first page for TIFF). On failure, Leptonica lines go to `out`.
pub(crate) fn pix_read(name: &[u8], out: &mut Lines) -> Option<(io::Image, Vec<u8>)> {
    let Some(data) = fopen_read_stream(name, out) else {
        line(
            out,
            cat(&[b"Leptonica Error in pixRead: image file not found: ", name]),
        );
        return None;
    };
    match pix_read_stream(&data, out) {
        Some(img) => Some((img, data)),
        None => {
            line(
                out,
                cat(&[b"Leptonica Error in pixRead: pix not read: ", name]),
            );
            None
        }
    }
}

/// `pixReadStream(fp, 0)`
pub(crate) fn pix_read_stream(data: &[u8], out: &mut Lines) -> Option<io::Image> {
    let f = find_format_stream(data, out);
    read_as(f, data, false, out)
}

/// `pixReadMem(data, size)` (stdin input): not all TIFF pages, only the first page.
pub(crate) fn pix_read_mem(data: &[u8], out: &mut Lines) -> Option<io::Image> {
    if data.len() < 12 {
        line(out, "Error in pixReadMem: size < 12");
        return None;
    }
    let f = find_format_buffer(data);
    read_as(f, data, true, out)
}

fn fmt_name(f: ImageFormat, mem: bool) -> &'static str {
    match f {
        ImageFormat::Bmp => "bmp",
        ImageFormat::Jpeg => "jpeg",
        ImageFormat::Png => "png",
        ImageFormat::Tiff { .. } => "tiff",
        ImageFormat::Pnm => "pnm",
        ImageFormat::Gif => "gif",
        ImageFormat::Jp2 => {
            if mem {
                "jp2k"
            } else {
                "jp2"
            }
        }
        ImageFormat::WebP => "webp",
        ImageFormat::Spix => "spix",
        _ => "",
    }
}

fn read_as(f: ImageFormat, data: &[u8], mem: bool, out: &mut Lines) -> Option<io::Image> {
    let func = if mem { "pixReadMem" } else { "pixReadStream" };
    match f {
        ImageFormat::Ps => {
            line(
                out,
                format!("Error in {func}: PostScript reading is not supported"),
            );
            return None;
        }
        ImageFormat::Pdf => {
            line(
                out,
                format!("Error in {func}: Pdf reading is not supported"),
            );
            return None;
        }
        ImageFormat::Unknown => {
            line(
                out,
                format!("Error in {func}: Unknown format: no pix returned"),
            );
            return None;
        }
        _ => {}
    }
    let r = match io::decode_first(data) {
        Ok(img) => {
            // Cases where Leptonica is stricter than our reader
            match strict_failure(f, data, mem) {
                Some(lines) => Err(lines),
                None => {
                    // even on a successful read, libjpeg's jpeg_finish_decompress warning (first warning) is written
                    if f == ImageFormat::Jpeg
                        && let Some(w) = io::jpeg::leptonica_finish_warning(data)
                    {
                        line(out, w);
                    }
                    Ok(img)
                }
            }
        }
        Err(e) => Err(inner_messages(f, data, &crate::compat::err_msg(&e), mem)),
    };
    match r {
        Ok(img) => Some(img),
        Err(lines) => {
            out.extend(lines);
            line(
                out,
                format!("Error in {func}: {}: no pix returned", fmt_name(f, mem)),
            );
            None
        }
    }
}

/// Inputs our reader accepts but Leptonica rejects.
fn strict_failure(f: ImageFormat, data: &[u8], mem: bool) -> Option<Lines> {
    match f {
        // libpng `png_read_png` reads up to IEND: a truncated file gives "Read Error"
        ImageFormat::Png => png_check(data).map(|m| {
            let mut l = png_lines(&png_mem_msg(m, mem));
            l.push(png_internal(mem));
            l
        }),
        _ => None,
    }
}

/// When reading from memory (Leptonica `memio_png_read_data`) the truncated-data message differs.
fn png_mem_msg(m: String, mem: bool) -> String {
    if mem && m == "Read Error" {
        "read error in memio_png_read_data".into()
    } else {
        m
    }
}

fn png_internal(mem: bool) -> Vec<u8> {
    format!(
        "Error in {}: internal png error",
        if mem {
            "pixReadMemPng"
        } else {
            "pixReadStreamPng"
        }
    )
    .into_bytes()
}

// ------------------------------------------------------------ PNG

fn crc32(d: &[u8]) -> u32 {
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

/// Chunk walk: libpng's read error (truncated file: "Read Error"; CRC on a critical chunk: "<name>: CRC error").
fn png_check(d: &[u8]) -> Option<String> {
    let mut p = 8usize;
    loop {
        if p + 8 > d.len() {
            return Some("Read Error".into());
        }
        let len = u32::from_be_bytes([d[p], d[p + 1], d[p + 2], d[p + 3]]) as usize;
        let ty = &d[p + 4..p + 8];
        if len > 0x7fff_ffff {
            return Some("PNG unsigned integer out of range".into());
        }
        let end = p + 8 + len;
        if end + 4 > d.len() {
            return Some("Read Error".into());
        }
        let crc = u32::from_be_bytes([d[end], d[end + 1], d[end + 2], d[end + 3]]);
        if crc32(&d[p + 4..end]) != crc && ty[0] & 0x20 == 0 {
            return Some(format!("{}: CRC error", String::from_utf8_lossy(ty)));
        }
        if ty == b"IEND" {
            return None;
        }
        p = end + 4;
    }
}

fn png_lines(libpng: &str) -> Lines {
    vec![format!("libpng error: {libpng}").into_bytes()]
}

// ------------------------------------------------------------ per-format internal messages

/// `pixCreate` refused the size of the image (`err`: the text of `io::check_pix_create`): its lines and the one of the
/// reader that called it.
fn size_refused(f: ImageFormat, err: &str, mem: bool) -> Option<Lines> {
    let (_, size) = err.strip_suffix(')')?.split_once(" (w = ")?;
    let (w, size) = size.split_once(", h = ")?;
    let (h, d) = size.split_once(", d = ")?;
    let (w, h, d) = (w.parse().ok()?, h.parse().ok()?, d.parse().ok()?);
    let reader = match f {
        ImageFormat::Png if mem => "pixReadMemPng: pix not made",
        ImageFormat::Png => "pixReadStreamPng: pix not made",
        ImageFormat::Pnm => "pixReadStreamPnm: pix not made",
        ImageFormat::Gif => "gifToPix: failed to allocate pixd",
        ImageFormat::Jpeg => "pixReadStreamJpeg: rowbuffer or pix not made",
        _ => return None,
    };
    let mut out = Lines::new();
    for l in io::pix_create_lines(w, h, d) {
        line(&mut out, format!("Error in {l}"));
    }
    line(&mut out, format!("Error in {reader}"));
    Some(out)
}

/// Lines before the "… no pix returned" line on reader failure.
fn inner_messages(f: ImageFormat, data: &[u8], err: &str, mem: bool) -> Lines {
    let mut out = Lines::new();
    let refused = size_refused(f, err, mem);
    match f {
        ImageFormat::Png => match (png_check(data), refused) {
            // libpng has read the whole file before the image is created
            (None, Some(lines)) => out.extend(lines),
            (m, _) => {
                let m = m.unwrap_or_else(|| err.to_string());
                out.extend(png_lines(&png_mem_msg(m, mem)));
                out.push(png_internal(mem));
            }
        },
        ImageFormat::Bmp => {
            if let Some(m) = bmp_check(data) {
                out.push(m.into_bytes());
            }
        }
        ImageFormat::Pnm => {
            // pixReadMemPnm: pixReadStreamPnm with a memory stream
            out.extend(refused.unwrap_or_else(|| pnm_messages(data, err)));
            if mem {
                line(&mut out, "Error in pixReadMemPnm: pix not read");
            }
        }
        ImageFormat::Gif => {
            if let Some(lines) = refused {
                out.extend(lines);
            } else if let Some(n) = err
                .strip_prefix("gif: ")
                .and_then(|m| m.split(' ').next())
                .and_then(|n| n.parse::<u32>().ok())
            {
                line(
                    &mut out,
                    format!(
                        "Error in gifToPix: There are {n} images in the file; gifanim is not supported"
                    ),
                );
            } else {
                line(&mut out, "Error in gifToPix: failed to read GIF data");
            }
            if !mem {
                line(
                    &mut out,
                    "Error in pixReadStreamGif: failed to read gif from file data",
                );
            }
        }
        ImageFormat::WebP => {
            let m = if webp_get_info(data) {
                "WebP decode failed"
            } else {
                "Invalid WebP file"
            };
            line(&mut out, format!("Error in pixReadMemWebP: {m}"));
        }
        ImageFormat::Jp2 => out.extend(jp2_messages(data)),
        ImageFormat::Jpeg => {
            // the image is created after the header has been read
            match refused {
                Some(lines) if jpeg_header_error(data).0.is_none() => out.extend(lines),
                _ => out.extend(jpeg_messages(data)),
            }
            // pixReadMemJpeg: pixReadStreamJpeg with a memory stream
            if mem {
                line(&mut out, "Error in pixReadMemJpeg: pix not read");
            }
        }
        ImageFormat::Tiff { .. } => {
            let mut pages = io::TiffPages::new(data);
            if pages.next().is_none() {
                let lines = pages.stop_lines(None);
                out.extend(lines.into_iter().map(String::into_bytes));
            }
        }
        _ => {}
    }
    out
}

/// bmpio.c `pixReadMemBmp` header checks (message of the first failure).
fn bmp_check(d: &[u8]) -> Option<String> {
    let e = |m: &str| Some(format!("Error in pixReadMemBmp: {m}"));
    if d.len() < 14 + 40 {
        return e("bmf size error");
    }
    let u32le = |i: usize| u32::from_le_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]);
    let i32le = |i: usize| u32le(i) as i32;
    if d[0] != b'B' || d[1] != b'M' {
        return e("not bmf format");
    }
    if i32le(30) != 0 {
        return e("cannot read compressed BMP files");
    }
    let offset = u32le(10) as i32;
    let ihbytes = u32le(14);
    let width = i32le(18);
    let mut height = i32le(22);
    let depth = u16::from_le_bytes([d[28], d[29]]) as i16 as i32;
    let imagebytes = i32le(34);
    let (xres, yres) = (i32le(38), i32le(42));
    if width < 1 {
        return e("width < 1");
    }
    if width > 1_000_000 {
        return e("width too large");
    }
    if height == 0 || !(-1_000_000..=1_000_000).contains(&height) {
        return e("invalid height");
    }
    if !(0..=10_000_000).contains(&xres) || !(0..=10_000_000).contains(&yres) {
        return e("invalid resolution");
    }
    height = height.abs();
    if ihbytes != 40 && ihbytes != 108 && ihbytes != 124 {
        return Some(format!(
            "Error in pixReadMemBmp: invalid ihbytes = {}; not in {{40, 108, 124}}",
            ihbytes as i32
        ));
    }
    if width as i64 * height as i64 > 400_000_000 {
        return e("npixels too large");
    }
    if ![1, 2, 4, 8, 16, 24, 32].contains(&depth) {
        return Some(format!(
            "Error in pixReadMemBmp: invalid depth = {depth}; not in {{1, 2, 4, 8, 16, 24, 32}}"
        ));
    }
    let fdatabpl = (4 * ((width as i64 * depth as i64 + 31) / 32)) as i32;
    let fdatabytes = fdatabpl.wrapping_mul(height);
    if imagebytes != 0 && imagebytes != fdatabytes {
        return Some(format!(
            "Error in pixReadMemBmp: invalid imagebytes = {imagebytes}; not equal to fdatabytes = {fdatabytes}"
        ));
    }
    let cmapbytes = offset.wrapping_sub(14).wrapping_sub(ihbytes as i32);
    let ncolors = cmapbytes / 4;
    if ncolors < 0 || ncolors == 1 {
        return e("invalid: cmap size < 0 or 1");
    }
    if ncolors > 0 && depth > 8 {
        return e("can't have cmap for d > 8");
    }
    let maxcolors = if depth <= 8 { 1 << depth } else { 0 };
    if ncolors > maxcolors {
        return Some(format!(
            "Error in pixReadMemBmp: cmap too large for depth {depth}: ncolors = {ncolors} > maxcolors = {maxcolors}"
        ));
    }
    if d.len() as i64 != offset as i64 + fdatabytes as i64 {
        return e("size incommensurate with image data");
    }
    None
}

/// pnmio.c `freadHeaderPnm` / `pixReadStreamPnm` messages (from the `io::pnm` error text).
fn pnm_messages(d: &[u8], err: &str) -> Lines {
    let mut out = Lines::new();
    let m = err.strip_prefix("pnm: ").unwrap_or(err);
    let ty = d.get(1).map_or(0, |c| c.wrapping_sub(b'0'));
    let header = |msg: &str| -> Lines {
        vec![
            format!("Error in freadHeaderPnm: {msg}").into_bytes(),
            b"Error in pixReadStreamPnm: header read failed".to_vec(),
        ]
    };
    let h = match m {
        "P missing" | "type could not be read" => Some("invalid read for type"),
        "invalid pnm type" => Some("invalid pnm file"),
        "missing data" => Some("no data in file"),
        "missing tag" => Some("found no next tag"),
        "width" => Some("failed reading width"),
        "height" => Some("failed reading height"),
        "depth" => Some("failed reading depth"),
        "maxval" => Some("failed reading maxval"),
        "tuple type" => Some("failed reading tuple type"),
        "missing LF after ENDHDR" => Some("missing LF after ENDHDR"),
        "w,h could not be read" => Some("invalid read for w,h"),
        "maxval could not be read" => Some(if ty == 2 || ty == 5 {
            "invalid read for maxval (2,5)"
        } else {
            "invalid read for maxval (3,6)"
        }),
        "invalid maxval" | "unexpected maxval" => Some("invalid maxval"),
        _ => None,
    };
    if let Some(h) = h {
        return header(h);
    }
    if m == "incomplete data" {
        let sixteen = pnm_maxval(d).is_some_and(|v| v > 255);
        let msg = match ty {
            1..=3 => "read abend",
            4 => "read error in 4",
            5 if sixteen => "16 bpp error",
            5 => "error in 5",
            6 if !sixteen => "read error type 6",
            _ => "read error type 7",
        };
        line(&mut out, format!("Error in pixReadStreamPnm: {msg}"));
    }
    out
}

/// maxval in the P2/P3/P5/P6 header (approximate: comment lines are skipped).
fn pnm_maxval(d: &[u8]) -> Option<u32> {
    let text: Vec<&[u8]> = d
        .split(|&c| c == b'\n')
        .take(8)
        .filter(|l| !l.starts_with(b"#"))
        .flat_map(|l| l.split(|c| c.is_ascii_whitespace()))
        .filter(|t| !t.is_empty())
        .collect();
    text.get(3)
        .and_then(|t| std::str::from_utf8(t).ok())
        .and_then(|s| s.parse().ok())
}

/// libwebp `WebPGetInfo`: whether the RIFF + first chunk header (VP8/VP8L/VP8X) sizes can be read.
fn webp_get_info(d: &[u8]) -> bool {
    if d.len() < 20 || &d[0..4] != b"RIFF" || &d[8..12] != b"WEBP" {
        return false;
    }
    let riff = u32::from_le_bytes([d[4], d[5], d[6], d[7]]) as usize;
    if riff < 12 {
        return false;
    }
    let tag = &d[12..16];
    let body = &d[20..];
    match tag {
        b"VP8 " => body.len() >= 10 && body[3..6] == [0x9d, 0x01, 0x2a],
        b"VP8L" => body.len() >= 5 && body[0] == 0x2f,
        b"VP8X" => body.len() >= 10,
        _ => false,
    }
}

/// jp2kheader.c `readHeaderMemJp2k` + jp2kio.c `pixReadMemJp2kCore` messages.
fn jp2_messages(d: &[u8]) -> Lines {
    let mut out = Lines::new();
    let (bps, codec_ok) = read_header_mem_jp2k(d, &mut out);
    if !codec_ok {
        line(
            &mut out,
            "Error in pixReadMemJp2kCore: valid codec not identified",
        );
    } else if bps != 8 {
        line(
            &mut out,
            format!("Error in pixReadMemJp2kCore: found {bps} bps; can only handle 8 bps"),
        );
    } else if !jp2_has_sot(d) {
        // main header (up to the first SOT) could not be read
        line(
            &mut out,
            "Error in pixReadMemJp2kCore: failed to read the header",
        );
    } else {
        line(
            &mut out,
            "Error in pixReadMemJp2kCore: failed to decode the image",
        );
    }
    line(&mut out, "Error in pixReadMemJp2k: pix not read");
    out
}

/// Returns: (bps, whether the codec was identified).
fn read_header_mem_jp2k(d: &[u8], out: &mut Lines) -> (i32, bool) {
    let e = |out: &mut Lines, m: &str| line(out, format!("Error in readHeaderMemJp2k: {m}"));
    if d.len() < 120 {
        e(out, "size < 80");
        return (0, false);
    }
    let (index, j2k) = if d.starts_with(&[0xff, 0x4f, 0xff, 0x51]) {
        (8usize, true)
    } else {
        match d.windows(4).position(|w| w == b"ihdr") {
            Some(loc) => (loc + 4, false),
            None => {
                e(out, "image parameters not found");
                return (0, false);
            }
        }
    };
    let be32 = |i: usize| u32::from_be_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]) as i32;
    let be16 = |i: usize| u16::from_be_bytes([d[i], d[i + 1]]) as i16 as i32;
    let (w, h, spp, bps);
    if !j2k {
        if d.len() < index + 12 {
            e(out, "header size is too small");
            return (0, true);
        }
        h = be32(index);
        w = be32(index + 4);
        spp = be16(index + 8);
        bps = d[index + 10] as i32 + 1;
    } else {
        if d.len() < index + 36 {
            e(out, "header size is too small");
            return (0, true);
        }
        w = be32(index);
        h = be32(index + 4);
        spp = be16(index + 32);
        bps = d[index + 34] as i32 + 1;
    }
    if w < 1 || h < 1 {
        e(out, "w and h must both be > 0");
        return (0, true);
    }
    if w > 100_000 || h > 100_000 {
        e(out, "unrealistically large sizes");
        return (0, true);
    }
    if spp != 1 && spp != 3 && spp != 4 {
        e(out, "spp must be in 1, 3 or 4");
        return (0, true);
    }
    if bps != 8 && bps != 16 {
        e(out, "bps must be 8 or 16");
        return (0, true);
    }
    (bps, true)
}

/// Whether the first tile part (SOT, FF 90) is present in the codestream.
fn jp2_has_sot(d: &[u8]) -> bool {
    let start = if d.starts_with(&[0xff, 0x4f]) {
        0
    } else {
        d.windows(4)
            .position(|w| w == b"jp2c")
            .map_or(d.len(), |p| p + 4)
    };
    d.get(start..)
        .is_some_and(|s| s.windows(2).any(|w| w == [0xff, 0x90]))
}

// ------------------------------------------------------------ JPEG (libjpeg marker reader)

/// libjpeg source: once the file ends (warning the first time) infinite fake EOI (FF D9).
struct JSrc<'a> {
    d: &'a [u8],
    p: usize,
    /// libjpeg writes only the FIRST warning (`emit_message`: `num_warnings == 0`)
    first_warning: Option<String>,
    fake: usize,
}

impl JSrc<'_> {
    fn byte(&mut self) -> u8 {
        if self.p < self.d.len() {
            self.p += 1;
            return self.d[self.p - 1];
        }
        self.warn("Premature end of JPEG file".into());
        self.fake += 1;
        if self.fake % 2 == 1 { 0xff } else { 0xd9 }
    }
    fn two(&mut self) -> i64 {
        ((self.byte() as i64) << 8) | self.byte() as i64
    }
    fn warn(&mut self, m: String) {
        self.first_warning.get_or_insert(m);
    }
}

/// libjpeg `read_markers` (jpeg_read_header) errors; `None`: header read (reached SOS). The second
/// value: the (first) warning written.
fn jpeg_header_error(d: &[u8]) -> (Option<String>, Option<String>) {
    let mut s = JSrc {
        d,
        p: 2,
        first_warning: None,
        fake: 0,
    };
    let mut saw_sof = false;
    let mut comps: Vec<u8> = vec![];
    loop {
        // next_marker
        let mut discarded = 0u32;
        let c = loop {
            let mut c = s.byte();
            while c != 0xff {
                discarded += 1;
                c = s.byte();
            }
            loop {
                c = s.byte();
                if c != 0xff {
                    break;
                }
            }
            if c != 0 {
                break c;
            }
            discarded += 2;
        };
        if discarded != 0 {
            s.warn(format!(
                "Corrupt JPEG data: {discarded} extraneous bytes before marker 0x{c:02x}"
            ));
        }
        let r: std::result::Result<bool, String> = (|| match c {
            0xc0 | 0xc1 | 0xc2 | 0xc9 | 0xca | 0xc3 | 0xc5..=0xc7 | 0xcb | 0xcd..=0xcf => {
                if matches!(c, 0xc3 | 0xc5..=0xc7 | 0xcb | 0xcd..=0xcf) {
                    return Err(format!("Unsupported JPEG process: SOF type 0x{c:02x}"));
                }
                let length = s.two();
                let _prec = s.byte();
                let h = s.two();
                let w = s.two();
                let n = s.byte() as i64;
                if saw_sof {
                    return Err("Invalid JPEG file structure: two SOF markers".into());
                }
                if h <= 0 || w <= 0 || n <= 0 {
                    return Err("Empty JPEG image (DNL not supported)".into());
                }
                if length - 8 != n * 3 {
                    return Err("Bogus marker length".into());
                }
                for _ in 0..n {
                    comps.push(s.byte());
                    s.byte();
                    s.byte();
                }
                saw_sof = true;
                Ok(false)
            }
            0xda => {
                if !saw_sof {
                    return Err("Invalid JPEG file structure: SOS before SOF".into());
                }
                let length = s.two();
                let n = s.byte() as i64;
                if length != n * 2 + 6 || !(1..=4).contains(&n) {
                    return Err("Bogus marker length".into());
                }
                for _ in 0..n {
                    let cc = s.byte();
                    s.byte();
                    if !comps.contains(&cc) {
                        return Err(format!("Invalid component ID {cc} in SOS"));
                    }
                }
                s.byte();
                s.byte();
                s.byte();
                Ok(true)
            }
            // jdinput.c consume_markers: JERR_SOF_NO_SOS if SOF was seen, otherwise jpeg_read_header JERR_NO_IMAGE
            0xd9 => Err(if saw_sof {
                "Invalid JPEG file structure: missing SOS marker"
            } else {
                "JPEG datastream contains no image"
            }
            .into()),
            0xd8 => Err("Invalid JPEG file structure: two SOI markers".into()),
            0xc4 => {
                let mut length = s.two() - 2;
                while length > 16 {
                    let mut index = s.byte() as i64;
                    let mut count = 0i64;
                    for _ in 0..16 {
                        count += s.byte() as i64;
                    }
                    length -= 17;
                    if count > 256 || count > length {
                        return Err("Bogus Huffman table definition".into());
                    }
                    for _ in 0..count {
                        s.byte();
                    }
                    length -= count;
                    if index & 0x10 != 0 {
                        index -= 0x10;
                    }
                    if !(0..4).contains(&index) {
                        return Err(format!("Bogus DHT index {index}"));
                    }
                }
                if length != 0 {
                    return Err("Bogus marker length".into());
                }
                Ok(false)
            }
            0xdb => {
                let mut length = s.two() - 2;
                while length > 0 {
                    length -= 1;
                    let n = s.byte();
                    let (prec, n) = (n >> 4, n & 0x0f);
                    if n >= 4 {
                        return Err(format!("Bogus DQT index {n}"));
                    }
                    let count = if prec != 0 { 128 } else { 64 }.min(length.max(0));
                    for _ in 0..count {
                        s.byte();
                    }
                    length -= count;
                }
                if length != 0 {
                    return Err("Bogus marker length".into());
                }
                Ok(false)
            }
            0xdd => {
                if s.two() != 4 {
                    return Err("Bogus marker length".into());
                }
                s.two();
                Ok(false)
            }
            0xe0..=0xef | 0xfe => {
                let length = s.two() - 2;
                for _ in 0..length.max(0) {
                    s.byte();
                }
                Ok(false)
            }
            0xd0..=0xd7 | 0x01 => Ok(false),
            0xdc => {
                let length = s.two() - 2;
                for _ in 0..length.max(0) {
                    s.byte();
                }
                Ok(false)
            }
            _ => Err(format!("Unsupported marker type 0x{c:02x}")),
        })();
        match r {
            Ok(true) => return (None, s.first_warning),
            Ok(false) => {}
            Err(e) => return (Some(e), s.first_warning),
        }
    }
}

fn jpeg_messages(d: &[u8]) -> Lines {
    let mut out = Lines::new();
    let func = "pixReadStreamJpeg";
    let (err, warning) = jpeg_header_error(d);
    let warned = warning.is_some();
    if let Some(w) = warning {
        line(&mut out, w);
    }
    match err {
        Some(e) => {
            line(&mut out, e);
            line(&mut out, format!("Error in {func}: internal jpeg error"));
        }
        None => {
            // entropy data truncated: libjpeg writes the first warning (end of file), Leptonica stops at the
            // scanline where the warning occurred (scanline and warning count from the libjpeg-turbo read imitation)
            if !warned {
                line(&mut out, "Premature end of JPEG file");
            }
            if let Some((scanline, nwarn)) = io::jpeg::leptonica_abort(d) {
                line(
                    &mut out,
                    format!("Error in {func}: read error at scanline {scanline}; nwarn = {nwarn}"),
                );
            }
            line(&mut out, format!("Error in {func}: bad data"));
        }
    }
    out
}

/// If the stdin TIFF cannot be opened (`pixReadMemFromMultipageTiff` -> `fopenTiffMemstream`): if the first
/// directory offset is outside the data, the Leptonica memory reader warning.
pub(crate) fn tiff_mem_open_failure(d: &[u8]) -> Lines {
    let mut out = Lines::new();
    if d.len() >= 8 {
        let le = d[0] == b'I';
        let off = if le {
            u32::from_le_bytes([d[4], d[5], d[6], d[7]])
        } else {
            u32::from_be_bytes([d[4], d[5], d[6], d[7]])
        } as usize;
        if off + 2 > d.len() {
            line(&mut out, "Bad file: amount too big: 2");
        }
    }
    line(
        &mut out,
        "Error in pixReadMemFromMultipageTiff: tiff stream not opened",
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An image Leptonica cannot hold: `pixCreate`'s lines. The PNG has one bit per pixel in the file, but a palette
    /// with transparency becomes 32 bpp.
    #[test]
    fn refused_sizes() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        let wh = [40000u32.to_be_bytes(), 40000u32.to_be_bytes()].concat();
        for (name, data) in [
            (b"IHDR", [&wh[..], &[1, 3, 0, 0, 0]].concat()),
            (b"PLTE", vec![0, 0, 0, 255, 255, 255]),
            (b"tRNS", vec![0]),
            (b"IDAT", vec![]),
            (b"IEND", vec![]),
        ] {
            png.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let body = [&name[..], &data].concat();
            png.extend_from_slice(&body);
            png.extend_from_slice(&crc32(&body).to_be_bytes());
        }
        let mut jpeg = b"\xff\xd8\xff\xc0\x00\x0b\x08".to_vec();
        jpeg.extend_from_slice(b"\xea\x60\xea\x60\x01\x01\x11\x00"); // 60000x60000, gray
        jpeg.extend_from_slice(b"\xff\xda\x00\x08\x01\x01\x00\x00\x3f\x00");
        let pnm = b"P5\n50000 50000\n255\n0000".to_vec();
        for (data, w, d, reader) in [
            (&png, 40000, 32, "pixReadMemPng: pix not made"),
            (
                &jpeg,
                60000,
                8,
                "pixReadStreamJpeg: rowbuffer or pix not made\nError in pixReadMemJpeg: pix not read",
            ),
            (
                &pnm,
                50000,
                8,
                "pixReadStreamPnm: pix not made\nError in pixReadMemPnm: pix not read",
            ),
        ] {
            let mut out = Lines::new();
            assert!(pix_read_mem(data, &mut out).is_none());
            out.pop(); // "Error in pixReadMem: ...: no pix returned"
            assert_eq!(
                String::from_utf8(out.join(&b'\n')).unwrap(),
                format!(
                    "Error in pixCreateHeader: requested w = {w}, h = {w}, d = {d}\n\
                     Error in pixCreateHeader: requested bytes >= 2^31\n\
                     Error in pixCreateNoInit: pixd not made\n\
                     Error in pixCreate: pixd not made\n\
                     Error in {reader}"
                )
            );
        }
    }

    #[test]
    fn png_truncated() {
        assert_eq!(
            png_check(&[137, 80, 78, 71, 13, 10, 26, 10, 0, 0]).as_deref(),
            Some("Read Error")
        );
        let mut ok = vec![137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 0];
        ok.extend_from_slice(b"IEND");
        ok.extend_from_slice(&crc32(b"IEND").to_be_bytes());
        assert_eq!(png_check(&ok), None);
    }

    #[test]
    fn jpeg_headers() {
        // SOI + APP0 truncated: fake EOI -> no image
        let d = [0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, b'J', b'F'];
        let (e, w) = jpeg_header_error(&d);
        assert_eq!(w.as_deref(), Some("Premature end of JPEG file"));
        assert_eq!(e.as_deref(), Some("JPEG datastream contains no image"));
    }
}
