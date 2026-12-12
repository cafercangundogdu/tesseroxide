// Derived from Leptonica 1.87.0 (https://github.com/DanBloomberg/leptonica),
// BSD-2-Clause: src/tiffio.c
//   Copyright (C) 2001 Leptonica.  All rights reserved.
// Derived from libtiff 4.7.2 (https://libtiff.gitlab.io/libtiff/),
// libtiff license: libtiff/tif_open.c, libtiff/tif_dirread.c, libtiff/tif_read.c,
// libtiff/tif_strip.c, libtiff/tif_getimage.c, libtiff/tif_color.c, libtiff/tif_predict.c,
// libtiff/tif_dumpmode.c, libtiff/tif_packbits.c, libtiff/tif_zip.c, libtiff/tif_zstd.c,
// libtiff/tif_lzma.c, libtiff/tif_jpeg.c
//   Copyright (c) 1988-1997 Sam Leffler
//   Copyright (c) 1991-1997 Silicon Graphics, Inc.
//   Copyright (c) 1991-1997 Sam Leffler
//   Copyright (c) 1995-1997 Sam Leffler
//   Copyright (c) 1995-1997 Silicon Graphics, Inc.
//   Copyright (c) 2017, Planet Labs
//   Copyright (c) 2010, Andrey Kiselev <dron@ak4719.spb.edu>
//   Copyright (c) 1994-1997 Sam Leffler
//   Copyright (c) 1994-1997 Silicon Graphics, Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, sections 2 and 4.

//! TIFF -> [`Image`] (Leptonica `pixReadFromTiffStream` + libtiff 4.7.2 behavior).
//!
//! - Header: classic TIFF (42) and BigTIFF (43; 8-byte offsets, `LONG8`/`IFD8` types), both byte orders.
//! - Multipage: the directory (IFD) chain, like Tesseract's `ProcessPagesMultipageTiff` loop. libtiff's
//!   directory checks: 0 or more than 4096 entries, invalid `ExtraSamples`/`PlanarConfiguration`,
//!   `RowsPerStrip` = 0 -> the page cannot be read.
//! - Compression: none, LZW (+old LZW), Adobe/old Deflate, ZSTD, LZMA (.xz), PackBits, CCITT RLE/RLEW/G3 (1D/2D)/G4, JPEG
//!   (with `JPEGTables`, a separate stream per strip); `FillOrder` 2. The predictor is effective only for LZW/Deflate/ZSTD/LZMA
//!   (libtiff `TIFFPredictorInit`): 2 = horizontal difference (8/16 bit), 3 and others are an error for uint samples; for the other
//!   compressions the `Predictor` tag is ignored.
//! - spp=1 (`TIFFReadScanline`): raw samples (1/2/4/8/16 bit); `MINISBLACK` 1 bpp and `MINISWHITE` 8 bpp
//!   are inverted; if there is a palette the high byte of 16-bit entries is taken, a 1 bpp palette is removed
//!   with `REMOVE_CMAP_BASED_ON_SRC`.
//! - spp=2 (8 bit): gray+alpha -> RGBA. For separate planes (planar=2) Leptonica reads only the first plane (gray) and
//!   interprets the line as gray/alpha pairs (the second half of the line is zero): this quirk is preserved exactly.
//! - spp=3/4: libtiff `TIFFReadRGBAImageOriented` equivalent: RGB 8/16 bit (associated/unassociated alpha), CMYK
//!   (8 bit), gray with extra samples (8/16 bit) and palette (8 bit), non-JPEG raw YCbCr (1/2/4 subsampling,
//!   with `ReferenceBlackWhite`/`YCbCrCoefficients` libtiff integer tables), CIELab (8/16 bit, sRGB
//!   display and `WhitePoint`), JPEG-YCbCr (to RGB with libjpeg).
//! - What Leptonica rejects also errors here: tiled TIFF, old JPEG (6), WebP, separate-plane 3/4
//!   channel, signed/floating-point samples, 16 bit at 2 spp.
//! - Unsupported (Leptonica reads them): PixarLog/NeXT/ThunderScan/SGILog compressions.
//! - The `Orientation` tag is applied with Leptonica's conversion tables.
use super::ccitt;
use super::jpeg;
use super::{Image, ImageFormat, TiffCompression, err, unsupported};
use crate::act::ContractFma;
use crate::error::{Error, Result};
use std::collections::HashMap;

const MAX_DIM: u64 = 1 << 20;
/// Pixel limit for memory safety (absent in Leptonica; stays below the `pixCreate` 2 GB limit).
const MAX_PIXELS: u64 = 400_000_000;

#[derive(Clone, Copy)]
struct Entry {
    typ: u16,
    count: usize,
    /// file position of the value bytes
    off: usize,
}

/// Directory tags (first entry per tag) + the raw (type, count) of every entry (`EstimateStripByteCounts`).
struct Tags {
    map: HashMap<u16, Entry>,
    raw: Vec<(u16, u64)>,
}

impl std::ops::Deref for Tags {
    type Target = HashMap<u16, Entry>;
    fn deref(&self) -> &HashMap<u16, Entry> {
        &self.map
    }
}

struct Tiff<'a> {
    d: &'a [u8],
    le: bool,
    /// BigTIFF (version 43)
    big: bool,
}

fn type_size(t: u16) -> usize {
    match t {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 | 16 | 17 | 18 => 8,
        _ => 0,
    }
}

impl<'a> Tiff<'a> {
    fn bytes<const N: usize>(&self, o: usize) -> Option<[u8; N]> {
        let b: [u8; N] = self.d.get(o..o.checked_add(N)?)?.try_into().ok()?;
        Some(b)
    }
    fn u16(&self, o: usize) -> Option<u16> {
        let b = self.bytes::<2>(o)?;
        Some(if self.le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    }
    fn u32(&self, o: usize) -> Option<u32> {
        let b = self.bytes::<4>(o)?;
        Some(if self.le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }
    fn u64(&self, o: usize) -> Option<u64> {
        let b = self.bytes::<8>(o)?;
        Some(if self.le {
            u64::from_le_bytes(b)
        } else {
            u64::from_be_bytes(b)
        })
    }
    /// offset field (classic: 4, BigTIFF: 8 bytes)
    fn offset(&self, o: usize) -> Option<u64> {
        if self.big {
            self.u64(o)
        } else {
            self.u32(o).map(u64::from)
        }
    }
    fn open(d: &'a [u8]) -> Option<(Tiff<'a>, u64)> {
        if d.len() < 8 {
            return None;
        }
        let le = match &d[0..2] {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        let mut t = Tiff { d, le, big: false };
        match t.u16(2)? {
            42 => Some((t.clone_with(false), t.u32(4)? as u64)),
            43 => {
                // BigTIFF: offset size 8, followed by 0
                if t.u16(4)? != 8 || t.u16(6)? != 0 {
                    return None;
                }
                t.big = true;
                let first = t.u64(8)?;
                Some((t, first))
            }
            _ => None,
        }
    }
    fn clone_with(&self, big: bool) -> Tiff<'a> {
        Tiff {
            d: self.d,
            le: self.le,
            big,
        }
    }
    /// Reads the IFD: (tags, next IFD offset). libtiff `TIFFFetchDirectory` checks.
    fn ifd(&self, off: u64) -> Option<(Tags, u64)> {
        let off = usize::try_from(off).ok()?;
        let (n, first, esz, inline) = if self.big {
            (self.u64(off)?, off.checked_add(8)?, 20usize, 8usize)
        } else {
            (self.u16(off)? as u64, off.checked_add(2)?, 12, 4)
        };
        if n == 0 || n > 4096 {
            return None;
        }
        let n = n as usize;
        let end = first.checked_add(n * esz)?;
        if end > self.d.len() {
            return None;
        }
        let mut m = HashMap::new();
        let mut raw = Vec::with_capacity(n);
        for i in 0..n {
            let e = first + esz * i;
            let tag = self.u16(e)?;
            let typ = self.u16(e + 2)?;
            let (count, vfield) = if self.big {
                (self.u64(e + 4)?, e + 12)
            } else {
                (self.u32(e + 4)? as u64, e + 8)
            };
            raw.push((typ, count));
            let Ok(count) = usize::try_from(count) else {
                continue;
            };
            let Some(sz) = type_size(typ).checked_mul(count) else {
                continue;
            };
            let voff = if sz <= inline {
                vfield
            } else {
                match self.offset(vfield).and_then(|v| usize::try_from(v).ok()) {
                    Some(v) => v,
                    None => continue,
                }
            };
            if sz > 0 && voff.checked_add(sz).is_none_or(|end| end > self.d.len()) {
                continue; // libtiff: a corrupt tag is ignored
            }
            m.entry(tag).or_insert(Entry {
                typ,
                count,
                off: voff,
            });
        }
        let next = self.offset(end).unwrap_or(0);
        Some((Tags { map: m, raw }, next))
    }
    fn vals(&self, e: &Entry) -> Vec<u64> {
        // the `ifd` verified that the values are inside the file; the upper bound is still the file size
        let n = e.count.min(self.d.len());
        (0..n)
            .filter_map(|i| match e.typ {
                1 | 6 | 7 | 2 => self.d.get(e.off + i).map(|&b| b as u64),
                3 | 8 => self.u16(e.off + 2 * i).map(|v| v as u64),
                4 | 9 | 13 => self.u32(e.off + 4 * i).map(|v| v as u64),
                16 | 18 => self.u64(e.off + 8 * i),
                _ => None,
            })
            .collect()
    }
    fn get(&self, m: &Tags, tag: u16) -> Option<Vec<u64>> {
        let v = self.vals(m.get(&tag)?);
        if v.is_empty() { None } else { Some(v) }
    }
    fn get1(&self, m: &Tags, tag: u16) -> Option<u64> {
        self.get(m, tag).map(|v| v[0])
    }
    /// RATIONAL -> float (libtiff `TIFFReadDirEntryFloat`, single value: double division)
    fn rational(&self, m: &Tags, tag: u16) -> Option<f32> {
        let e = m.get(&tag)?;
        match e.typ {
            5 => {
                let (n, d) = (self.u32(e.off)?, self.u32(e.off + 4)?);
                Some(if n == 0 || d == 0 {
                    0.0
                } else {
                    (n as f64 / d as f64) as f32
                })
            }
            3 | 4 => self.vals(e).first().map(|&v| v as f32),
            11 => self.u32(e.off).map(f32::from_bits),
            _ => None,
        }
    }
    /// Fixed-count float array (libtiff `TIFF_SETGET_C0_FLOAT` + `TIFFReadDirEntryFloatArray`): if the count
    /// does not match or the type is unsuitable the tag is ignored (`None`).
    fn floats(&self, m: &Tags, tag: u16, n: usize) -> Option<Vec<f32>> {
        let e = m.get(&tag)?;
        if e.count != n {
            return None;
        }
        (0..n)
            .map(|i| match e.typ {
                1 => self.d.get(e.off + i).map(|&b| b as f32),
                6 => self.d.get(e.off + i).map(|&b| b as i8 as f32),
                3 => self.u16(e.off + 2 * i).map(|v| v as f32),
                8 => self.u16(e.off + 2 * i).map(|v| v as i16 as f32),
                4 => self.u32(e.off + 4 * i).map(|v| v as f32),
                9 => self.u32(e.off + 4 * i).map(|v| v as i32 as f32),
                5 => {
                    let (a, b) = (self.u32(e.off + 8 * i)?, self.u32(e.off + 8 * i + 4)?);
                    Some(if b == 0 { 0.0 } else { a as f32 / b as f32 })
                }
                10 => {
                    let (a, b) = (
                        self.u32(e.off + 8 * i)? as i32,
                        self.u32(e.off + 8 * i + 4)? as i32,
                    );
                    Some(if b == 0 { 0.0 } else { a as f32 / b as f32 })
                }
                11 => self.u32(e.off + 4 * i).map(f32::from_bits),
                12 => self.u64(e.off + 8 * i).map(|v| f64::from_bits(v) as f32),
                _ => None,
            })
            .collect()
    }
}

fn comp_kind(c: u64) -> TiffCompression {
    match c {
        4 => TiffCompression::G4,
        3 => TiffCompression::G3,
        2 => TiffCompression::Rle,
        32773 => TiffCompression::PackBits,
        5 => TiffCompression::Lzw,
        8 => TiffCompression::Zip,
        7 => TiffCompression::Jpeg,
        _ => TiffCompression::None,
    }
}

/// `findTiffCompression`: compression of the first directory.
pub(super) fn first_compression(d: &[u8]) -> TiffCompression {
    let Some((t, first)) = Tiff::open(d) else {
        return TiffCompression::None;
    };
    let Some((m, _)) = t.ifd(first) else {
        return TiffCompression::None;
    };
    comp_kind(t.get1(&m, 259).unwrap_or(1))
}

/// All pages (see the module note) and, if there are more, the error of the page where reading stopped. If that is the
/// first page it is an error.
pub(super) fn decode_all(d: &[u8]) -> Result<(Vec<Image>, Option<Error>)> {
    let mut it = Pages::new(d);
    let pages: Vec<Image> = it.by_ref().collect();
    let stop = it.stop.map(|s| s.error);
    match stop {
        Some(e) if pages.is_empty() => Err(e),
        _ if pages.is_empty() => err("tiff", "missing page"),
        _ => Ok((pages, stop)),
    }
}

/// The page where reading a TIFF stopped before the end of its directory chain.
pub(super) struct Stop {
    /// page number, from 1
    pub(super) page: usize,
    pub(super) error: Error,
    /// the lines Leptonica prints for this page (after "Error in "), if they are known; none if libtiff cannot read the
    /// directory, or if the reason is a limit of this reader
    pub(super) lines: Vec<String>,
}

/// The pages of a TIFF decoded one at a time, along the directory chain (what [`decode_all`] collects): iteration
/// ends at the end of the chain, at the first page (or directory) that cannot be read, or at a directory seen before;
/// [`Pages::stop`] then says why, unless the chain has ended.
pub(super) struct Pages<'a> {
    t: Option<Tiff<'a>>,
    /// the next directory (0: end of the chain)
    pub(super) off: u64,
    seen: std::collections::HashSet<u64>,
    pub(super) stop: Option<Stop>,
}

impl<'a> Pages<'a> {
    pub(super) fn new(d: &'a [u8]) -> Pages<'a> {
        match Tiff::open(d) {
            Some((t, off)) => Pages {
                t: Some(t),
                off,
                seen: Default::default(),
                stop: None,
            },
            None => Pages {
                t: None,
                off: 0,
                seen: Default::default(),
                stop: Some(Stop {
                    page: 1,
                    error: Error::InvalidInput("tiff: invalid TIFF header".into()),
                    lines: vec![],
                }),
            },
        }
    }
}

impl Iterator for Pages<'_> {
    type Item = Image;
    fn next(&mut self) -> Option<Image> {
        let t = self.t.as_ref()?;
        if self.off == 0 {
            return None;
        }
        let number = self.seen.len() + 1;
        let mut lines = vec![];
        let r = if !self.seen.insert(self.off) {
            err("tiff", "the directory chain returns to an earlier page")
        } else if let Some((m, next)) = t.ifd(self.off) {
            page(t, &m, &mut lines).map(|img| (img, next))
        } else {
            err("tiff", "directory could not be read")
        };
        match r {
            Ok((img, next)) => {
                self.off = next;
                Some(img)
            }
            Err(error) => {
                self.stop = Some(Stop {
                    page: number,
                    error,
                    lines,
                });
                self.t = None;
                None
            }
        }
    }
}

/// libtiff `TIFFClientOpen` succeeds (header + first directory readable); this is what decides whether
/// [`decode_all`] can fail with "invalid TIFF header" / "directory could not be read".
pub(super) fn opens(d: &[u8]) -> bool {
    match Tiff::open(d) {
        None => false,
        Some((t, off)) => off == 0 || t.ifd(off).is_some(),
    }
}

/// Number of directories along the chain (without decoding any page; an upper bound of the pages
/// [`Pages`] yields).
pub(super) fn directory_count(d: &[u8]) -> usize {
    let Some((t, mut off)) = Tiff::open(d) else {
        return 0;
    };
    let mut seen = std::collections::HashSet::new();
    let mut n = 0;
    while off != 0 && seen.insert(off) {
        let Some((_, next)) = t.ifd(off) else { break };
        n += 1;
        off = next;
    }
    n
}

/// Strip loading/decoding of one page (libtiff `TIFFFillStrip` + the codec's `decodestrip`/`decoderow` + predictor).
struct Strips<'a, 'b> {
    d: &'a [u8],
    offs: &'b [u64],
    counts: &'b [u64],
    comp: u64,
    fill_rev: bool,
    predictor: u64,
    bps: u32,
    le: bool,
    /// TIFFStripSize
    strip_size: usize,
    /// LZW: old-style codes for the whole page, decided by the first strip (`LZWPreDecode` switches the decode
    /// method only once)
    lzw_compat: Option<bool>,
    /// bit-reversed copy of the strip (FillOrder = 2)
    rev: Vec<u8>,
}

/// Why a strip could not be read.
#[derive(Debug)]
enum StripErr {
    /// `TIFFFillStrip` failed (byte count 0, data outside the file)
    Fill,
    /// the decoder (or the predictor) failed; the buffer holds what libtiff leaves there
    Decode,
}

impl<'a> Strips<'a, '_> {
    /// `TIFFFillStrip` on the memory-mapped file: raw strip bytes and their file offset.
    fn fetch(&self, s: usize) -> std::result::Result<(&'a [u8], usize), StripErr> {
        let mut c = self.counts[s];
        if c == 0 {
            return Err(StripErr::Fill); // "Invalid strip byte count"
        }
        if c > 1024 * 1024 && (c - 4096) / 10 > self.strip_size as u64 {
            // "Too large strip byte count": limited to 10x the uncompressed size + 4096
            c = self.strip_size as u64 * 10 + 4096;
        }
        let o = self.offs[s];
        if c > self.d.len() as u64 || o > self.d.len() as u64 - c {
            return Err(StripErr::Fill); // "Read error on strip"
        }
        Ok((&self.d[o as usize..(o + c) as usize], o as usize))
    }

    /// Reads strip `s` into `out` (all of it is requested: `TIFFReadEncodedStrip`, or the rows of the strip for
    /// `TIFFReadScanline` — the decoders give the same result either way, except PackBits whose runs end at each
    /// call of `unit` bytes). On success the predictor (rows of `pred_row` bytes, `pred_stride` samples) is undone.
    fn read(
        &mut self,
        s: usize,
        out: &mut [u8],
        unit: usize,
        pred_row: usize,
        pred_stride: usize,
    ) -> std::result::Result<(), StripErr> {
        let (src, _) = self.fetch(s)?;
        let src = if self.fill_rev {
            self.rev.clear();
            self.rev.extend(src.iter().map(|b| b.reverse_bits()));
            &self.rev[..]
        } else {
            src
        };
        let ok = match self.comp {
            1 => {
                // DumpModeDecode: nothing is copied if the strip is short
                let n = out.len();
                if src.len() < n {
                    false
                } else {
                    out.copy_from_slice(&src[..n]);
                    true
                }
            }
            5 => {
                let compat = *self
                    .lzw_compat
                    .get_or_insert_with(|| super::lzw::is_compat(src));
                if compat {
                    super::lzw::decode_compat(src, out).is_ok()
                } else {
                    super::lzw::decode(src, out).is_ok()
                }
            }
            8 | 32946 => inflate(src, out),
            50000 => fill_or_zero(zstd(src, out.len()), out),
            34925 => fill_or_zero(lzma(src, out.len()), out),
            32773 => packbits(src, out, unit),
            _ => false,
        };
        if !ok {
            return Err(StripErr::Decode);
        }
        if self.predictor == 2 && hor_acc(out, pred_row, pred_stride, self.bps, self.le).is_err() {
            return Err(StripErr::Decode);
        }
        Ok(())
    }
}

/// Copies a whole-strip result into `out`; on failure the output is zero (libtiff ZSTDDecode/LZMADecode clear what
/// they did not write; the partial length is not reproduced for these codecs).
fn fill_or_zero(r: Result<Vec<u8>>, out: &mut [u8]) -> bool {
    match r {
        Ok(v) if v.len() >= out.len() => {
            let n = out.len();
            out.copy_from_slice(&v[..n]);
            true
        }
        _ => {
            out.fill(0);
            false
        }
    }
}

/// One TIFF row (spp = 1) into one value per pixel; `invert` = Leptonica's pixInvert of 1/8 bpp (fused).
fn unpack_row(row: &[u8], out: &mut [u8], bps: u32, le: bool, invert: bool) {
    // `out` is a packed image row (MSB first like TIFF; 16 bpp big-endian); `row` holds at least as many bytes
    match bps {
        16 if le => {
            for (o, p) in out.chunks_exact_mut(2).zip(row.chunks_exact(2)) {
                o.copy_from_slice(&[p[1], p[0]]);
            }
        }
        _ => {
            let n = out.len();
            let x = if invert { 0xff } else { 0 };
            for (o, &v) in out.iter_mut().zip(&row[..n]) {
                *o = v ^ x;
            }
        }
    }
}

/// Clears the padding bits after `w` pixels in the last byte of a packed row (`depth` < 8).
#[inline]
fn clear_tail(out: &mut [u8], w: usize, depth: u32) {
    let tail = (w * depth as usize) % 8;
    if tail != 0
        && let Some(l) = out.last_mut()
    {
        *l &= !(0xffu8 >> tail);
    }
}

/// libtiff `PackBitsDecode` called per `unit` bytes of output (one row for `TIFFReadScanline`, the whole strip for
/// strip reads): a run that passes the call boundary is cut (the rest of a literal run is then read as control
/// bytes). If the data runs out the rest of the call's output is zeroed and the decoder fails.
fn packbits(src: &[u8], out: &mut [u8], unit: usize) -> bool {
    let mut i = 0;
    let mut op = 0;
    let unit = unit.max(1);
    while op < out.len() {
        let mut occ = unit.min(out.len() - op);
        while i < src.len() && occ > 0 {
            let n = src[i] as i8;
            i += 1;
            if n < 0 {
                if n == -128 {
                    continue;
                }
                let k = ((1 - n as isize) as usize).min(occ);
                if i == src.len() {
                    break;
                }
                out[op..op + k].fill(src[i]);
                op += k;
                occ -= k;
                i += 1;
            } else {
                let k = (n as usize + 1).min(occ);
                if src.len() - i < k {
                    break;
                }
                out[op..op + k].copy_from_slice(&src[i..i + k]);
                op += k;
                occ -= k;
                i += k;
            }
        }
        if occ > 0 {
            out[op..op + occ].fill(0);
            return false;
        }
    }
    true
}

/// TIFF Deflate strip (libtiff `ZIPDecode` over zlib 1.2.12, see `io::inflate`): `false` if zlib reports an error
/// or the stream cannot fill `out`; the output then holds the decoded prefix and zeros.
fn inflate(src: &[u8], out: &mut [u8]) -> bool {
    use super::inflate::{Status, inflate_zlib};
    let (st, n) = inflate_zlib(src, out);
    let ok = st != Status::DataError && n == out.len();
    if !ok {
        out[n..].fill(0);
    }
    ok
}

/// ZSTD strip (libtiff `ZSTDDecode`): it stops once the output is full (later corruption is irrelevant); an error if the data runs out.
fn zstd(src: &[u8], need: usize) -> Result<Vec<u8>> {
    use std::io::Read;
    let Ok(dec) = ruzstd::decoding::StreamingDecoder::new(src) else {
        return err("tiff zstd", "invalid frame");
    };
    let mut out = Vec::with_capacity(need.min(1 << 20));
    // `take`: against fake large sizes it grows only as much as is actually produced
    match dec.take(need as u64).read_to_end(&mut out) {
        Ok(_) if out.len() == need => Ok(out),
        _ if out.len() >= need => Ok(out),
        _ => err("tiff zstd", "insufficient data"),
    }
}

/// LZMA strip (libtiff `LZMADecode`: `lzma_stream_decoder`, i.e. an .xz stream): it stops once the output is full,
/// later corruption (checksum, index) is irrelevant. The libtiff encoder writes a Delta + LZMA2 filter chain in a
/// single block; since the lzma-rs .xz reader does not know Delta, the block header is parsed here, the LZMA2 data is
/// decompressed with lzma-rs and the Delta (byte, `dist`) is undone. Supported chains: [LZMA2], [Delta, LZMA2].
fn lzma(src: &[u8], need: usize) -> Result<Vec<u8>> {
    let bad = || err("tiff lzma", "invalid .xz stream");
    // stream header: FD '7zXZ' 00, 2 flag bytes, CRC32
    if src.len() < 12 || src[..6] != [0xFD, b'7', b'z', b'X', b'Z', 0] {
        return bad();
    }
    let hdr = &src[12..];
    if hdr.first().is_none_or(|&b| b == 0) {
        return err("tiff lzma", "insufficient data"); // no block (index only)
    }
    let hsize = (hdr[0] as usize + 1) * 4;
    let Some(h) = hdr.get(..hsize) else {
        return bad();
    };
    let vli = |p: &mut usize| -> Option<u64> {
        let mut v = 0u64;
        for i in 0..9 {
            let b = *h.get(*p)?;
            *p += 1;
            v |= ((b & 0x7f) as u64) << (7 * i);
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    };
    let flags = h.get(1).copied().unwrap_or(0);
    let mut p = 2;
    if flags & 0x40 != 0 && vli(&mut p).is_none() {
        return bad();
    }
    if flags & 0x80 != 0 && vli(&mut p).is_none() {
        return bad();
    }
    let mut delta = None;
    let nf = (flags & 3) as usize + 1;
    for k in 0..nf {
        let (Some(id), Some(psz)) = (vli(&mut p), vli(&mut p)) else {
            return bad();
        };
        let Some(props) = h.get(p..p.saturating_add(psz as usize)) else {
            return bad();
        };
        p += psz as usize;
        match (id, k + 1 == nf) {
            (0x21, true) => {}                                                // LZMA2 (sonda)
            (0x03, false) if psz == 1 => delta = Some(props[0] as usize + 1), // Delta
            _ => return unsupported("tiff lzma", format!("filter {id:#x}")),
        }
    }
    /// Writer that rejects everything after `need` bytes (cuts the decoding short)
    struct Sink(Vec<u8>, usize);
    impl std::io::Write for Sink {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            let room = self.1 - self.0.len();
            if room == 0 {
                return Err(std::io::Error::other("full"));
            }
            let k = b.len().min(room);
            self.0.extend_from_slice(&b[..k]);
            Ok(k)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut sink = Sink(Vec::with_capacity(need.min(1 << 20)), need);
    let data = &hdr[hsize..];
    let data = &data[..lzma2_prefix(data, need)];
    let _ = lzma_rs::lzma2_decompress(&mut std::io::Read::chain(data, &[0u8][..]), &mut sink);
    let mut out = sink.0;
    if out.len() < need {
        return err("tiff lzma", "insufficient data");
    }
    if let Some(dist) = delta {
        // liblzma delta_decode: the previous `dist` bytes (zero at the start) are added
        for i in dist..out.len() {
            out[i] = out[i].wrapping_add(out[i - dist]);
        }
    }
    Ok(out)
}

/// Length of the LZMA2 chunks at the start of `src` that produce the first `need` bytes. lzma-rs keeps its whole
/// output in memory until the next dictionary reset, so it must not be given more chunks than the strip needs
/// (a few hundred kilobytes can expand to gigabytes).
fn lzma2_prefix(src: &[u8], need: usize) -> usize {
    let (mut pos, mut out) = (0, 0);
    while out < need {
        let be16 = |hi: u8, lo: u8| u16::from_be_bytes([hi, lo]) as usize;
        match *src.get(pos..).unwrap_or(&[]) {
            // uncompressed chunk: size - 1, data
            [1 | 2, a, b, ..] => {
                out += be16(a, b) + 1;
                pos += 3 + be16(a, b) + 1;
            }
            // LZMA chunk: unpacked size - 1 (21 bits), packed size - 1, properties (if reset), data
            [c, a, b, d, e, ..] if c >= 0x80 => {
                out += ((c as usize & 0x1f) << 16 | be16(a, b)) + 1;
                pos += 5 + (c >> 6 & 1) as usize + be16(d, e) + 1;
            }
            // end marker, invalid or cut: left to the decoder
            _ => return src.len(),
        }
    }
    pos.min(src.len())
}

/// Predictor 2 undo (libtiff `PredictorDecodeTile` + `horAcc8/16`): the decoded data is split into
/// `rowsize`-byte lines, and `stride` samples are accumulated backwards on each line.
fn hor_acc(data: &mut [u8], rowsize: usize, stride: usize, bps: u32, le: bool) -> Result<()> {
    if rowsize == 0 || !data.len().is_multiple_of(rowsize) {
        return err("tiff", "predictor: row size mismatch");
    }
    for row in data.chunks_exact_mut(rowsize) {
        if bps == 8 {
            if !rowsize.is_multiple_of(stride) {
                return err("tiff", "predictor: stride mismatch");
            }
            match stride {
                1 => hor_acc8::<1>(row),
                2 => hor_acc8::<2>(row),
                3 => hor_acc8::<3>(row),
                4 => hor_acc8::<4>(row),
                _ => {
                    for i in stride..rowsize {
                        row[i] = row[i].wrapping_add(row[i - stride]);
                    }
                }
            }
        } else {
            let wc = rowsize / 2;
            if !wc.is_multiple_of(stride) {
                return err("tiff", "predictor: stride mismatch");
            }
            let rd = |r: &[u8], i: usize| {
                if le {
                    u16::from_le_bytes([r[2 * i], r[2 * i + 1]])
                } else {
                    u16::from_be_bytes([r[2 * i], r[2 * i + 1]])
                }
            };
            for i in stride..wc {
                let v = rd(row, i).wrapping_add(rd(row, i - stride));
                let b = if le { v.to_le_bytes() } else { v.to_be_bytes() };
                row[2 * i] = b[0];
                row[2 * i + 1] = b[1];
            }
        }
    }
    Ok(())
}

/// `horAcc8` with a constant stride: `S` independent channel chains (the previous value per channel is in a register), no
/// bound checks; the result is identical to the `row[i] += row[i - S]` loop. `row.len()` is a multiple of S.
fn hor_acc8<const S: usize>(row: &mut [u8]) {
    let Some((first, rest)) = row.split_first_chunk_mut::<S>() else {
        return;
    };
    let mut prev = *first;
    for px in rest.chunks_exact_mut(S) {
        for k in 0..S {
            prev[k] = px[k].wrapping_add(prev[k]);
            px[k] = prev[k];
        }
    }
}

/// libtiff `TIFF_FLOAT_EQ`: `!(fabsf(x - y) > 0)` (NaN counts as equal)
fn float_eq(x: f32, y: f32) -> bool {
    (x - y).abs().partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater)
}

/// libtiff `TIFFYCbCrToRGB` tables (`TIFFYCbCrToRGBInit`).
struct YccTab {
    cr_r: [i32; 256],
    cb_b: [i32; 256],
    cr_g: [i32; 256],
    cb_g: [i32; 256],
    y: [i32; 256],
}

impl YccTab {
    fn new(luma: &[f32], rbw: &[f32]) -> YccTab {
        const SHIFT: i32 = 16;
        const ONE_HALF: i32 = 1 << (SHIFT - 1);
        let fix = |x: f32| (x as f64 * (1i64 << SHIFT) as f64 + 0.5) as i32;
        // the `!((f) >= (min))` form maps NaN to the minimum
        let clamp = |f: f32, lo: f32, hi: f32| {
            if f.partial_cmp(&lo).is_none_or(|o| o.is_lt()) {
                lo
            } else if f > hi {
                hi
            } else {
                f
            }
        };
        let clampw = |v: f32, lo: f32, hi: f32| {
            if v < lo {
                lo
            } else if v > hi {
                hi
            } else {
                v
            }
        };
        let code2v = |c: i32, rb: f32, rw: f32, cr: i32| {
            let den = if float_eq(rw, rb) { 1.0f32 } else { rw - rb };
            (c.wrapping_sub(rb as i32) as f32 * cr as f32) / den
        };
        let (lr, lg, lb) = (luma[0], luma[1], luma[2]);
        let f1 = 2.0 - 2.0 * lr;
        let d1 = fix(clamp(f1, 0.0, 2.0));
        let f2 = lr * f1 / lg;
        let d2 = -fix(clamp(f2, 0.0, 2.0));
        let f3 = 2.0 - 2.0 * lb;
        let d3 = fix(clamp(f3, 0.0, 2.0));
        let f4 = lb * f3 / lg;
        let d4 = -fix(clamp(f4, 0.0, 2.0));
        let mut t = YccTab {
            cr_r: [0; 256],
            cb_b: [0; 256],
            cr_g: [0; 256],
            cb_g: [0; 256],
            y: [0; 256],
        };
        for i in 0..256usize {
            let x = i as i32 - 128;
            let cr = clampw(
                code2v(x, rbw[4] - 128.0, rbw[5] - 128.0, 127),
                -128.0 * 32.0,
                128.0 * 32.0,
            ) as i32;
            let cb = clampw(
                code2v(x, rbw[2] - 128.0, rbw[3] - 128.0, 127),
                -128.0 * 32.0,
                128.0 * 32.0,
            ) as i32;
            t.cr_r[i] = (d1.wrapping_mul(cr).wrapping_add(ONE_HALF)) >> SHIFT;
            t.cb_b[i] = (d3.wrapping_mul(cb).wrapping_add(ONE_HALF)) >> SHIFT;
            t.cr_g[i] = d2.wrapping_mul(cr);
            t.cb_g[i] = d4.wrapping_mul(cb).wrapping_add(ONE_HALF);
            t.y[i] = clampw(
                code2v(x + 128, rbw[0], rbw[1], 255),
                -128.0 * 32.0,
                128.0 * 32.0,
            ) as i32;
        }
        t
    }
    /// `TIFFYCbCrtoRGB` -> (r, g, b)
    fn rgb(&self, y: u8, cb: u8, cr: u8) -> (u32, u32, u32) {
        let yv = self.y[y as usize];
        let c = |i: i32| i.clamp(0, 255) as u32;
        (
            c(yv.wrapping_add(self.cr_r[cr as usize])),
            c(yv.wrapping_add(self.cb_g[cb as usize].wrapping_add(self.cr_g[cr as usize]) >> 16)),
            c(yv.wrapping_add(self.cb_b[cb as usize])),
        )
    }
}

/// libtiff `TIFFCIELabToRGB` (sRGB display, `display_sRGB`). The C compiler (clang, arm64) contracts multiply-add
/// expressions into FMA (`-ffp-contract=on`); the same contractions are done with `mul_add`.
struct LabTab {
    x0: f32,
    y0: f32,
    z0: f32,
    step: f32,
    tab: Vec<f32>,
}

const LAB_RANGE: usize = 1500;
const SRGB_MAT: [[f32; 3]; 3] = [
    [3.2410, -1.5374, -0.4986],
    [-0.9692, 1.8760, 0.0416],
    [0.0556, -0.2040, 1.0570],
];

impl LabTab {
    fn new(wp: &[f32]) -> Option<LabTab> {
        if float_eq(wp[1], 0.0) {
            return None;
        }
        let y0 = 100.0f32;
        let x0 = wp[0] / wp[1] * y0;
        let z0 = (1.0 - wp[0] - wp[1]) / wp[1] * y0;
        let gamma = 1.0 / 2.4f32 as f64;
        let tab = (0..=LAB_RANGE)
            .map(|i| 255.0f32 * ((i as f64 / LAB_RANGE as f64).powf(gamma) as f32))
            .collect();
        Some(LabTab {
            x0,
            y0,
            z0,
            step: (100.0f32 - 1.0) / LAB_RANGE as f32,
            tab,
        })
    }
    /// `TIFFCIELab16ToXYZ` + `TIFFXYZToRGB`
    fn rgb(&self, l: u32, a: i32, b: i32) -> (u32, u32, u32) {
        let lf = l as f32 * 100.0 / 65535.0;
        let (y, cby);
        if lf < 8.856 {
            y = (lf * self.y0) / 903.292;
            cby = 7.787f32.fma_c(y / self.y0, 16.0f32 / 116.0);
        } else {
            cby = (lf + 16.0) / 116.0;
            y = self.y0 * cby * cby * cby;
        }
        let tmp = a as f32 / 256.0 / 500.0 + cby;
        let x = if tmp < 0.2069 {
            self.x0 * (tmp - 0.13793) / 7.787
        } else {
            self.x0 * tmp * tmp * tmp
        };
        let tmp = cby - b as f32 / 256.0 / 200.0;
        let z = if tmp < 0.2069 {
            self.z0 * (tmp - 0.13793) / 7.787
        } else {
            self.z0 * tmp * tmp * tmp
        };
        let m = &SRGB_MAT;
        // clang: (m0*X + m1*Y) + m2*Z -> fma(m2, Z, fma(m0, X, m1*Y))
        let lum = |r: usize| m[r][2].fma_c(z, m[r][0].fma_c(x, m[r][1] * y));
        let conv = |v: f32| {
            let v = if v > 1.0 { v } else { 1.0 }; // d_Y0 = 1
            let v = if v < 100.0 { v } else { 100.0 }; // d_YC = 100
            let i = (((v - 1.0) / self.step) as usize).min(LAB_RANGE);
            let t = self.tab[i];
            let r = if t > 0.0 {
                (t + 0.5) as u32
            } else {
                (t - 0.5) as u32
            };
            r.min(255)
        };
        (conv(lum(0)), conv(lum(1)), conv(lum(2)))
    }
}

/// Type of the `TIFFRGBAImage` put routine (spp=3/4).
enum Rgba {
    Rgb {
        alpha: u8,
    },
    Cmyk,
    Gray {
        white: bool,
    },
    Pal(Vec<[u8; 3]>),
    Ycc {
        hs: usize,
        vs: usize,
        tab: Box<YccTab>,
    },
    Lab(LabTab),
}

/// The lines Leptonica prints for a page it cannot read (see [`Stop::lines`]), collected where the error is found.
struct Lept<'a>(&'a mut Vec<String>);

impl Lept<'_> {
    /// The line of `pixReadFromTiffStream` for the error that is returned next.
    fn says(&mut self, m: impl std::fmt::Display) -> String {
        let l = format!("pixReadFromTiffStream: {m}");
        self.0.push(l.clone());
        l
    }
    /// `TIFFReadScanline` failed (1 and 2 samples per pixel).
    fn read_fail(&mut self, spp: usize, line: usize) -> String {
        self.says(format!("spp = {spp}, read fail at line {line}"))
    }
    /// `TIFFReadRGBAImageOriented` failed (3 and 4 samples per pixel).
    fn rgba_fail(&mut self) -> String {
        self.says("failed to read tiffdata")
    }
}

/// Geometry needed for the strip arrays.
struct StripGeom {
    h: usize,
    /// RowsPerStrip limited to [1, h]
    rps: usize,
    spp: usize,
    planar: u64,
    comp: u64,
    /// TIFFScanlineSize
    tiffbpl: usize,
    /// YCbCr (contiguous): (vertical subsampling, bytes per row of subsampling blocks)
    ycc_rowsize: Option<(usize, usize)>,
}

/// StripOffsets / StripByteCounts after libtiff's `TIFFReadDirectory` fix-ups: arrays shorter than the strip count
/// are padded with zeros (`TIFFFetchStripThing`), a missing or bogus byte count is estimated
/// (`EstimateStripByteCounts`; single strip with `ByteCountLooksBad`, or uncompressed strips whose first two counts
/// differ), and a single uncompressed strip is chopped into ~8 KB strips (`ChopUpSingleUncompressedStrip`, which
/// changes RowsPerStrip: returned as the third value).
fn strip_arrays(t: &Tiff, m: &Tags, g: StripGeom) -> Result<(Vec<u64>, Vec<u64>, Option<usize>)> {
    let StripGeom {
        h,
        rps,
        spp,
        planar,
        comp,
        tiffbpl,
        ycc_rowsize,
    } = g;
    let stripsperimage = h.div_ceil(rps);
    let nstrips = if planar == 2 {
        stripsperimage * spp
    } else {
        stripsperimage
    };
    let filesize = t.d.len() as u64;
    // TIFFFetchStripThing
    let fetch = |tag: u16| -> Result<Option<Vec<u64>>> {
        let Some(e) = m.get(&tag) else {
            return Ok(None);
        };
        let mut v = t.vals(e);
        if v.len() < nstrips {
            if nstrips > 1_000_000 {
                return err("tiff", "strip array too short");
            }
            v.resize(nstrips, 0);
        }
        Ok(Some(v))
    };
    let Some(offs) = fetch(273)? else {
        return err("tiff", "missing StripOffsets");
    };
    let estimate = |offs: &[u64]| -> Result<Vec<u64>> {
        if comp != 1 {
            let mut space: u64 = if t.big {
                16 + 8 + m.raw.len() as u64 * 20 + 8
            } else {
                8 + 2 + m.raw.len() as u64 * 12 + 4
            };
            for &(typ, count) in &m.raw {
                let width = type_size(typ) as u64;
                if width == 0 {
                    return err("tiff", "unknown tag type");
                }
                let Some(sz) = count.checked_mul(width) else {
                    return err("tiff", "tag size overflow");
                };
                let sz = if sz <= if t.big { 8 } else { 4 } {
                    0
                } else {
                    sz
                };
                space = space
                    .checked_add(sz)
                    .map_or_else(|| err("tiff", "tag size overflow"), Ok)?;
            }
            let mut space = filesize.saturating_sub(space);
            if planar == 2 {
                space /= spp as u64;
            }
            let mut c = vec![space; nstrips];
            let last = nstrips - 1;
            let Some(end) = offs[last].checked_add(c[last]) else {
                return err("tiff", "strip offset overflow");
            };
            if end > filesize {
                c[last] = filesize.saturating_sub(offs[last]);
            }
            Ok(c)
        } else {
            let rows = (h / stripsperimage) as u64;
            Ok(vec![tiffbpl as u64 * rows; nstrips])
        }
    };
    let mut estimated = true;
    let mut counts = match fetch(279)? {
        None => {
            if (planar != 2 && nstrips > 1) || (planar == 2 && nstrips != spp) {
                return err("tiff", "missing StripByteCounts");
            }
            estimate(&offs)?
        }
        Some(c) => {
            let looks_bad = || {
                let (bc, off) = (c[0], offs[0]);
                if off == 0 {
                    return false;
                }
                if bc == 0 {
                    return true;
                }
                if comp != 1 {
                    return false;
                }
                (off <= filesize && bc > filesize - off) || bc < tiffbpl as u64 * h as u64
            };
            if nstrips == 1 && looks_bad() {
                estimate(&offs)?
            } else if planar != 2
                && nstrips > 2
                && comp == 1
                && c[0] != c[1]
                && c[0] != 0
                && c[1] != 0
            {
                estimate(&offs)?
            } else {
                estimated = false;
                c
            }
        }
    };
    let mut offs = offs;
    let mut chopped = None;
    if planar != 2 && nstrips == 1 && comp == 1 {
        // ChopUpSingleUncompressedStrip (STRIP_SIZE_DEFAULT = 8192)
        let (rowblock, rowblockbytes) = match ycc_rowsize {
            Some((vs, rs)) => (vs as u64, rs as u64),
            None => (1, tiffbpl as u64),
        };
        // td_rowsperstrip: the tag value; without the tag (uint32)-1, or the image height once estimated
        let td_rps = match t.get1(m, 278) {
            Some(v) => v.min(u32::MAX as u64),
            None if estimated => h as u64,
            None => u32::MAX as u64,
        };
        let (stripbytes, newrps) = if rowblockbytes > 8192 {
            (rowblockbytes, rowblock)
        } else if let Some(per) = 8192_u64.checked_div(rowblockbytes) {
            (per * rowblockbytes, per * rowblock)
        } else {
            (0, 0)
        };
        if newrps > 0 && newrps < td_rps {
            let n = (h as u64).div_ceil(newrps);
            let offset = offs[0];
            let big_ok = !(n > 1_000_000
                && (offset >= filesize || stripbytes > (filesize - offset) / (n - 1)));
            if big_ok && let Some(end) = offs[0].checked_add(counts[0]) {
                let mut bytecount = end - offset;
                let mut offset = offset;
                let mut sb = stripbytes;
                let (mut no, mut nc) = (
                    Vec::with_capacity(n as usize),
                    Vec::with_capacity(n as usize),
                );
                for _ in 0..n {
                    sb = sb.min(bytecount);
                    nc.push(sb);
                    no.push(if sb != 0 { offset } else { 0 });
                    offset += sb;
                    bytecount -= sb;
                }
                offs = no;
                counts = nc;
                chopped = Some(newrps as usize);
            }
        }
    }
    Ok((offs, counts, chopped))
}

/// One page (`pixReadFromTiffStream`). `lines`: see [`Stop::lines`].
fn page(t: &Tiff, m: &Tags, lines: &mut Vec<String>) -> Result<Image> {
    let mut lept = Lept(lines);
    let bps = t.get1(m, 258).unwrap_or(1);
    let spp = t.get1(m, 277).unwrap_or(1);
    let comp = t.get1(m, 259).unwrap_or(1);
    // --- libtiff TIFFReadDirectory checks (if they fail the directory cannot be read)
    if spp == 0 {
        return err("tiff", "spp=0");
    }
    let planar = t.get1(m, 284).unwrap_or(1);
    if planar != 1 && planar != 2 {
        return err("tiff", "invalid PlanarConfiguration");
    }
    if t.get1(m, 278) == Some(0) {
        return err("tiff", "RowsPerStrip = 0");
    }
    let mut extras: Vec<u64> = match m.get(&338) {
        Some(e) => {
            let v = t.vals(e);
            if v.len() as u64 > spp {
                return err("tiff", "invalid ExtraSamples");
            }
            let v: Vec<u64> = v
                .into_iter()
                .map(|x| if x == 999 { 2 } else { x })
                .collect();
            if v.iter().any(|&x| x > 2) {
                return err("tiff", "invalid ExtraSamples");
            }
            v
        }
        None => Vec::new(),
    };
    let photo_tag = t.get1(m, 262);
    // non-color channels count as extra samples (if there is no photometric the default is 0 = MINISWHITE)
    let max_cc: u64 = match photo_tag.unwrap_or(0) {
        0 | 1 | 3 => 1,
        2 | 6 | 8 | 9 | 10 | 32845 => 3,
        4 | 5 => 4,
        _ => 0,
    };
    if max_cc > 0 && spp.saturating_sub(extras.len() as u64) > max_cc {
        extras.resize((spp - max_cc) as usize, 0);
    }
    let cmap_raw = m
        .get(&320)
        .map(|e| t.vals(e))
        .filter(|v| bps <= 16 && v.len() == 3 << bps);
    let mut photometric = photo_tag;
    if photo_tag == Some(3) && cmap_raw.is_none() {
        // palette image without a palette
        photometric = if bps >= 8 && spp == 3 {
            Some(2)
        } else if bps >= 8 {
            Some(1)
        } else {
            return err("tiff", "missing palette (Colormap)");
        };
    }
    let ss = match m.get(&530) {
        Some(e) if e.count == 2 => t.vals(e),
        _ => vec![2, 2],
    };
    let (hs, vs) = (
        ss.first().copied().unwrap_or(2) as usize,
        ss.get(1).copied().unwrap_or(2) as usize,
    );
    let ycc_contig = photometric == Some(6) && planar == 1;
    if ycc_contig && (spp != 3 || ![1, 2, 4].contains(&hs) || ![1, 2, 4].contains(&vs)) {
        return err("tiff", "YCbCr: cannot compute strip size");
    }
    // --- pixReadFromTiffStream
    let sample_fmt = t.get1(m, 339).unwrap_or(1);
    if sample_fmt != 1 {
        // (other values: libtiff refuses the directory)
        if matches!(sample_fmt, 2..=6) {
            lept.says(format!("sample format = {sample_fmt} is not uint"));
        }
        return unsupported("tiff", format!("sample format {sample_fmt} is not uint"));
    }
    if m.contains_key(&322) || m.contains_key(&323) {
        lept.says("tiled format is not supported");
        return unsupported(
            "tiff",
            "tiled TIFF not supported (Leptonica does not read it either)",
        );
    }
    if comp == 6 {
        lept.says("old style jpeg format is not supported");
        return unsupported("tiff", "old JPEG (OJPEG)");
    }
    if comp == 50001 {
        lept.says("webp in tiff not generally supported yet");
        return unsupported("tiff", "WebP inside TIFF");
    }
    if ![1, 2, 4, 8, 16].contains(&bps) {
        // (0: libtiff refuses the directory)
        if bps != 0 {
            lept.says(format!("invalid bps = {bps}"));
        }
        return err("tiff", format!("invalid bps {bps}"));
    }
    if spp == 2 && bps != 8 {
        lept.says(format!("for 2 spp, only handle 8 bps; this is {bps} bps"));
        return err("tiff", "only 8 bps for 2 spp");
    }
    if (spp == 3 || spp == 4) && bps < 8 {
        lept.says(format!(
            "for 3 and 4 spp, only handle 8 and 16 bps; this is {bps} bps"
        ));
        return err("tiff", "8/16 bps for 3/4 spp");
    }
    if !(1..=4).contains(&spp) {
        lept.says(format!("spp = {spp}; not in {{1,2,3,4}}"));
        return err("tiff", format!("spp={spp}"));
    }
    let (bps, spp) = (bps as u32, spp as usize);
    let d: u8 = if spp == 1 { bps as u8 } else { 32 };
    let (Some(w), Some(h)) = (t.get1(m, 256), t.get1(m, 257)) else {
        return err("tiff", "missing size tag");
    };
    if w == 0 || h == 0 {
        return err("tiff", "zero size");
    }
    if w > MAX_DIM || h > MAX_DIM {
        let (name, v) = if w > MAX_DIM {
            ("width", w)
        } else {
            ("height", h)
        };
        lept.says(format!("{name} = {} pixels; too large", v as i32));
        return err("tiff", "image too large");
    }
    let (w, h) = (w as usize, h as usize);
    // TIFFScanlineSize and Leptonica's consistency check
    let packedbpl = (bps as usize * spp * w).div_ceil(8);
    let ycc_block = hs * vs + 2;
    let ycc_rowsize = (w.div_ceil(hs.max(1)) * ycc_block * bps as usize).div_ceil(8); // subsampling block line
    let tiffbpl = if planar == 2 {
        (bps as usize * w).div_ceil(8)
    } else if ycc_contig {
        ycc_rowsize / vs
    } else {
        packedbpl
    };
    let half = (2 * tiffbpl as isize - packedbpl as isize).abs() <= 8;
    let twothirds = (3 * tiffbpl as isize - 2 * packedbpl as isize).abs() <= 8;
    if tiffbpl != packedbpl && !half && !twothirds {
        lept.says(format!(
            "invalid tiffbpl: tiffbpl = {tiffbpl}, packedbpl = {packedbpl}, bps = {bps}, spp = {spp}, w = {w}"
        ));
        return err("tiff", "invalid row size (separate planes?)");
    }
    // Leptonica's pixCreate limits (4 * wpl * h < 2^31) and our own, before the strip buffers are allocated
    let fits = super::check_pix_create("tiff", w, h, d as u32);
    if fits.is_err() {
        lept.0.extend(super::pix_create_lines(w, h, d as u32));
        lept.says("pix not made");
    }
    if w as u64 * h as u64 > MAX_PIXELS {
        return err("tiff", "image too large");
    }
    fits?;
    let fill_rev = t.get1(m, 266).unwrap_or(1) == 2;
    // the predictor only for LZW/Deflate/ZSTD/LZMA (TIFFPredictorInit)
    let predictor = if matches!(comp, 5 | 8 | 32946 | 50000 | 34925) {
        t.get1(m, 317).unwrap_or(1)
    } else {
        1
    };
    match predictor {
        1 => {}
        2 if bps == 8 || bps == 16 => {}
        _ => {
            // the codec cannot be set up
            if spp <= 2 {
                lept.read_fail(spp, 0);
            } else {
                lept.rgba_fail();
            }
            return err(
                "tiff",
                format!("predictor {predictor} not supported for this image"),
            );
        }
    }
    if !matches!(
        comp,
        1 | 2 | 3 | 4 | 5 | 7 | 8 | 32771 | 32773 | 32946 | 34925 | 50000
    ) {
        // libtiff has no codec for it either, except for NeXT, ThunderScan, PixarLog, JBIG, SGILog and LERC (with 3 and
        // 4 samples it ignores that and gives an empty page)
        if spp <= 2 && !matches!(comp, 32766 | 32809 | 32909 | 34661 | 34676 | 34677 | 34887) {
            lept.read_fail(spp, 0);
        }
        return unsupported("tiff", format!("compression {comp}"));
    }
    let mut rps = (t.get1(m, 278).unwrap_or(u32::MAX as u64) as usize).clamp(1, h);
    let (offs, counts, chopped) = strip_arrays(
        t,
        m,
        StripGeom {
            h,
            rps,
            spp,
            planar,
            comp,
            tiffbpl,
            ycc_rowsize: ycc_contig.then_some((vs, ycc_rowsize)),
        },
    )?;
    if let Some(r) = chopped {
        rps = r;
    }
    let nstrips = h.div_ceil(rps);
    let t4 = t.get1(m, 292).unwrap_or(0);
    let jpeg_tables = m.get(&347).and_then(|e| t.d.get(e.off..e.off + e.count));
    let le = t.le;
    // TIFFStripSize (rows per strip limited to the image height; YCbCr: subsampling blocks)
    let strip_size = if ycc_contig {
        rps.div_ceil(vs.max(1)) * ycc_rowsize
    } else {
        rps * tiffbpl
    };
    let mut rd = Strips {
        d: t.d,
        offs: &offs,
        counts: &counts,
        comp,
        fill_rev,
        predictor,
        bps,
        le,
        strip_size,
        lzw_compat: None,
        rev: Vec::new(),
    };
    // a strip of `rows` rows; the error comes with the number of rows libtiff reads before it fails (`None`: it does
    // not fail, or that is not known)
    let jpeg_strip = |s: usize, rows: usize, mode: jpeg::ColorMode| {
        let src =
            t.d.get(offs[s] as usize..(offs[s] as usize).saturating_add(counts[s] as usize))
                .unwrap_or(&[]);
        let dj = jpeg::decode_raw(src, jpeg_tables, mode).map_err(|e| {
            let started = jpeg::has_scan(src, jpeg_tables);
            (e, (!started).then_some(0))
        })?;
        if dj.w == w && dj.ncomp == spp && dj.h >= rows {
            return Ok(dj);
        }
        let read = if planar == 2 {
            None
        } else if dj.ncomp != spp || dj.w > w {
            Some(0) // JPEGPreDecode
        } else {
            (dj.w == w).then_some(dj.h)
        };
        let e = Error::InvalidInput("tiff jpeg: strip size/components mismatch".into());
        Err((e, read))
    };
    let mut img = Image::try_new("tiff", w, h, d)?;
    // Leptonica inverts MINISBLACK 1 bpp and MINISWHITE 8 bpp images without a palette after reading (pixInvert);
    // here it is done while unpacking the rows
    let invert = cmap_raw.is_none() && {
        let ph = photometric.unwrap_or(if matches!(comp, 2 | 3 | 4 | 32771) {
            0
        } else {
            1
        });
        (d == 1 && ph == 1) || (d == 8 && ph == 0)
    };
    let mut read_oriented = false;
    let rgba = |r: u32, g: u32, b: u32, a: u32| (r << 24) | (g << 16) | (b << 8) | a;
    let u16at = |b: &[u8], i: usize| {
        if le {
            u16::from_le_bytes([b[2 * i], b[2 * i + 1]])
        } else {
            u16::from_be_bytes([b[2 * i], b[2 * i + 1]])
        }
    };
    if spp <= 2 {
        // TIFFReadScanline: for separate planes only the first plane is read (line = tiffbpl bytes). A row that cannot
        // be read fails the page.
        let rowbytes = tiffbpl;
        let stride = if planar == 2 { 1 } else { spp };
        let fax_mode = match comp {
            2 => Some(ccitt::Mode::Rle { word_align: false }),
            32771 => Some(ccitt::Mode::Rle { word_align: true }),
            3 => Some(ccitt::Mode::G3 { two_d: t4 & 1 != 0 }),
            4 => Some(ccitt::Mode::G4),
            _ => None,
        };
        if let Some(mode) = fax_mode {
            // Fax3SetupState: 1 bit per sample only
            if bps != 1 || spp != 1 {
                lept.read_fail(spp, 0);
                return err("tiff", "CCITT only 1 bpp");
            }
            if comp == 3 && t4 & 2 != 0 {
                return unsupported("tiff g3", "uncompressed mode");
            }
            // the decoder is called once per row and writes the pixels directly
            let mut fax = ccitt::Fax::new(w, mode, !fill_rev, if invert { [1, 0] } else { [0, 1] });
            for s in 0..nstrips {
                let y0 = s * rps;
                let rows = rps.min(h - y0);
                let Ok((src, base)) = rd.fetch(s) else {
                    return err("tiff", lept.read_fail(spp, y0));
                };
                fax.start_strip(src, base);
                let bpl = img.bpl();
                for (k, row) in img.raster_mut()[y0 * bpl..(y0 + rows) * bpl]
                    .chunks_exact_mut(bpl)
                    .enumerate()
                {
                    if !fax.row(row) {
                        return err("tiff", lept.read_fail(spp, y0 + k));
                    }
                }
            }
        } else {
            let mut buf: Vec<u8> =
                super::try_zeroed("tiff", if comp == 7 { 0 } else { rps * rowbytes })?;
            for s in 0..nstrips {
                let y0 = s * rps;
                let rows = rps.min(h - y0);
                let n = rows * rowbytes;
                let dj;
                let data: &[u8] = if comp == 7 {
                    let mode = if spp == 1 {
                        jpeg::ColorMode::Auto
                    } else {
                        jpeg::ColorMode::None
                    };
                    dj = jpeg_strip(s, rows, mode).map_err(|(e, read)| {
                        if let Some(k) = read {
                            lept.read_fail(spp, y0 + k);
                        }
                        e
                    })?;
                    &dj.data[..n]
                } else {
                    if let Err(e) = rd.read(s, &mut buf[..n], rowbytes, rowbytes, stride) {
                        // TIFFReadScanline fails at the first row whose bytes cannot all be decoded: with the
                        // per-call semantics of the decoders that is the shortest failing prefix of whole rows
                        let line = match e {
                            StripErr::Fill => 0,
                            StripErr::Decode => {
                                let (mut lo, mut hi) = (0, rows - 1);
                                while lo < hi {
                                    let mid = (lo + hi) / 2;
                                    if rd
                                        .read(
                                            s,
                                            &mut buf[..(mid + 1) * rowbytes],
                                            rowbytes,
                                            rowbytes,
                                            stride,
                                        )
                                        .is_err()
                                    {
                                        hi = mid;
                                    } else {
                                        lo = mid + 1;
                                    }
                                }
                                lo
                            }
                        };
                        return err("tiff", lept.read_fail(spp, y0 + line));
                    }
                    &buf[..n]
                };
                if spp == 2 {
                    for (row, out) in data
                        .chunks_exact(rowbytes)
                        .zip(img.words_mut()[y0 * w..(y0 + rows) * w].chunks_exact_mut(w))
                    {
                        // gray + alpha (the rest of Leptonica's line buffer is zero)
                        let at = |i: usize| row.get(i).copied().unwrap_or(0) as u32;
                        for (x, o) in out.iter_mut().enumerate() {
                            let (g, a) = (at(2 * x), at(2 * x + 1));
                            *o = rgba(g, g, g, a);
                        }
                    }
                } else {
                    let bpl = img.bpl();
                    for (row, out) in data
                        .chunks_exact(rowbytes)
                        .zip(img.raster_mut()[y0 * bpl..(y0 + rows) * bpl].chunks_exact_mut(bpl))
                    {
                        unpack_row(row, out, bps, le, invert);
                        clear_tail(out, w, bps);
                    }
                }
            }
            if spp == 2 {
                img.spp = 4;
            }
        }
    } else {
        // TIFFReadRGBAImageOriented (TIFFRGBAImageOK + TIFFRGBAImageBegin + PickContigCase)
        read_oriented = true;
        // (until `kind` is known every error is a failure of that function: the line is withdrawn then)
        lept.rgba_fail();
        let ncolor = spp - extras.len();
        let photo = match photometric {
            Some(p) => p,
            None => match ncolor {
                1 => 1,
                3 => 2,
                _ => return err("tiff", "missing Photometric tag"),
            },
        };
        let alpha = match extras.first() {
            Some(0) if spp > 3 => 1,
            Some(&a) => a as u8,
            None => 0,
        };
        let jpeg_ycc = comp == 7 && photo == 6;
        let kind = match photo {
            _ if jpeg_ycc => Rgba::Rgb { alpha },
            2 => {
                if ncolor < 3 {
                    return err("tiff", "RGB: color channels < 3");
                }
                Rgba::Rgb { alpha }
            }
            5 => {
                if t.get1(m, 332).unwrap_or(1) != 1 || bps != 8 {
                    return err("tiff", "only 8-bit CMYK");
                }
                if spp < 4 {
                    return err("tiff", "CMYK with 3 samples per pixel");
                }
                Rgba::Cmyk
            }
            0 | 1 => Rgba::Gray { white: photo == 0 },
            3 => {
                let cm = cmap_raw.as_ref().unwrap();
                if bps != 8 {
                    return err("tiff", "palette: only 8-bit");
                }
                // checkcmap: a 16-bit palette is reduced to 8 bits, otherwise as is (& 0xff)
                let wide = cm.iter().any(|&v| v >= 256);
                let cv = |v: u64| (if wide { v >> 8 } else { v } & 0xff) as u8;
                Rgba::Pal(
                    (0..256)
                        .map(|i| [cv(cm[i]), cv(cm[256 + i]), cv(cm[512 + i])])
                        .collect(),
                )
            }
            6 => {
                if bps != 8 {
                    return err("tiff", "YCbCr: only 8-bit");
                }
                let luma = t
                    .floats(m, 529, 3)
                    .unwrap_or_else(|| vec![0.299, 0.587, 0.114]);
                let rbw = t
                    .floats(m, 532, 6)
                    .unwrap_or_else(|| vec![0.0, 255.0, 128.0, 255.0, 128.0, 255.0]);
                if luma.iter().any(|v| v.is_nan()) || float_eq(luma[1], 0.0) {
                    return err("tiff", "invalid YCbCrCoefficients");
                }
                if !rbw
                    .iter()
                    .all(|&f| f > (-0x7FFF_FFFF + 128) as f32 && f < 0x7FFF_FFFF as f32)
                {
                    return err("tiff", "invalid ReferenceBlackWhite");
                }
                if w < hs
                    || h < vs
                    || !matches!(
                        (hs, vs),
                        (4, 4) | (4, 2) | (4, 1) | (2, 2) | (2, 1) | (1, 2) | (1, 1)
                    )
                {
                    return err("tiff", "YCbCr subsampling not supported");
                }
                Rgba::Ycc {
                    hs,
                    vs,
                    tab: Box::new(YccTab::new(&luma, &rbw)),
                }
            }
            8 => {
                if spp != 3 || ncolor != 3 {
                    return err("tiff", "CIELab: spp must be 3");
                }
                let d50 = 96.4250f32 + 100.0 + 82.4680;
                let wp = t
                    .floats(m, 318, 2)
                    .unwrap_or_else(|| vec![96.4250 / d50, 100.0 / d50]);
                match LabTab::new(&wp) {
                    Some(l) => Rgba::Lab(l),
                    None => return err("tiff", "invalid WhitePoint"),
                }
            }
            32844 | 32845 => return unsupported("tiff", "SGILog (LogL/LogLuv)"),
            _ => return unsupported("tiff", format!("spp={spp} photometric {photo}")),
        };
        lept.0.clear();
        if spp == 4 {
            img.spp = 4;
        }
        let b16 = |v: u16| ((v as u32 + 128) / 257) as u8; // Bitdepth16To8
        let ua = |v: u8, a: u8| ((v as u32 * a as u32 + 127) / 255) as u8; // UaToAa
        // spp=3: composeRGBPixel (alpha 0); spp=4: composeRGBAPixel (libtiff PACK: alpha 255)
        let out_a = |a: u32| if spp == 3 { 0 } else { a };
        // fast path: 8 bit RGB (no alpha or unassociated alpha) — no per-pixel match, vectorized loop
        let fast_rgb = bps == 8
            && matches!(kind, Rgba::Rgb { alpha } if alpha != 2 && (spp == 3 || (spp >= 4 && alpha == 1)));
        let rowbytes = if jpeg_ycc { w * 3 } else { packedbpl };
        // gtStripContig + _TIFFReadEncodedStripAndAllocBuffer: one strip buffer of TIFFStripSize bytes, zeroed when
        // it is allocated (first strip) and reused. TIFFReadRGBAImageOriented is called with stop = 0: if the first
        // strip cannot be loaded the image fails, any later load/decode error is ignored and the buffer content (the
        // decoder's partial output, or the previous strip) is used.
        let mut buf: Option<Vec<u8>> = None;
        for s in 0..nstrips {
            let y0 = s * rps;
            let rows = rps.min(h - y0);
            let dj;
            let data: &[u8] = if comp == 7 {
                let mode = if jpeg_ycc {
                    jpeg::ColorMode::YccToRgb
                } else {
                    jpeg::ColorMode::None
                };
                dj = jpeg_strip(s, rows, mode).map_err(|(e, read)| {
                    if s == 0 && read == Some(0) {
                        lept.rgba_fail();
                    }
                    e
                })?;
                &dj.data[..rows * rowbytes]
            } else {
                // bytes read from this strip: TIFFScanlineSize * rows (YCbCr: rows rounded to the subsampling)
                let need = match &kind {
                    Rgba::Ycc { vs, .. } => {
                        (rows.div_ceil(*vs) * vs * tiffbpl).min(rows.div_ceil(*vs) * ycc_rowsize)
                    }
                    _ => rows * rowbytes,
                };
                let pred_stride = if matches!(kind, Rgba::Ycc { .. }) {
                    3
                } else {
                    spp
                };
                let b = match &mut buf {
                    Some(b) => {
                        let _ = rd.read(s, &mut b[..need], need, tiffbpl.max(1), pred_stride);
                        b
                    }
                    None => {
                        if rd.fetch(s).is_err() {
                            return err("tiff", lept.rgba_fail());
                        }
                        let mut b: Vec<u8> = super::try_zeroed("tiff", strip_size.max(need))?;
                        let _ = rd.read(s, &mut b[..need], need, tiffbpl.max(1), pred_stride);
                        buf.insert(b)
                    }
                };
                // the put routine may read past `need` (YCbCr blocks): the whole buffer
                &b[..]
            };
            if let Rgba::Ycc { hs, vs, tab } = &kind {
                let mut p = 0;
                for by in (0..rows).step_by(*vs) {
                    for bx in (0..w).step_by(*hs) {
                        let blk = &data[p..p + ycc_block];
                        let (cb, cr) = (blk[hs * vs], blk[hs * vs + 1]);
                        for j in 0..(*vs).min(rows - by) {
                            for i in 0..(*hs).min(w - bx) {
                                let (r, g, b) = tab.rgb(blk[j * hs + i], cb, cr);
                                img.words_mut()[(y0 + by + j) * w + bx + i] =
                                    rgba(r, g, b, out_a(255));
                            }
                        }
                        p += ycc_block;
                    }
                }
                continue;
            }
            for (row, orow) in data
                .chunks_exact(rowbytes)
                .zip(img.words_mut()[y0 * w..(y0 + rows) * w].chunks_exact_mut(w))
            {
                if fast_rgb {
                    if spp == 3 {
                        for (o, p) in orow.iter_mut().zip(row.chunks_exact(3)) {
                            *o = rgba(p[0] as u32, p[1] as u32, p[2] as u32, out_a(255));
                        }
                    } else {
                        for (o, p) in orow.iter_mut().zip(row.chunks_exact(spp)) {
                            *o = rgba(p[0] as u32, p[1] as u32, p[2] as u32, out_a(p[3] as u32));
                        }
                    }
                    continue;
                }
                for (x, o) in orow.iter_mut().enumerate() {
                    let s = |k: usize| -> u8 {
                        if bps == 16 {
                            b16(u16at(row, x * spp + k))
                        } else {
                            row[x * spp + k]
                        }
                    };
                    *o = match &kind {
                        Rgba::Rgb { alpha } => {
                            let (r, g, b) = (s(0) as u32, s(1) as u32, s(2) as u32);
                            match alpha {
                                1 if spp >= 4 => rgba(r, g, b, out_a(s(3) as u32)),
                                2 if spp >= 4 => {
                                    let a = s(3);
                                    rgba(
                                        ua(r as u8, a) as u32,
                                        ua(g as u8, a) as u32,
                                        ua(b as u8, a) as u32,
                                        out_a(a as u32),
                                    )
                                }
                                _ => rgba(r, g, b, out_a(255)),
                            }
                        }
                        Rgba::Cmyk => {
                            let p = &row[x * spp..];
                            let k = 255 - p[3] as u32;
                            let (r, g, b) = (
                                k * (255 - p[0] as u32) / 255,
                                k * (255 - p[1] as u32) / 255,
                                k * (255 - p[2] as u32) / 255,
                            );
                            rgba(r, g, b, out_a(255))
                        }
                        Rgba::Gray { white } => {
                            // BWmap (16 bit: high byte)
                            let v = if bps == 16 {
                                (u16at(row, x * spp) >> 8) as u8
                            } else {
                                row[x * spp]
                            };
                            let c = if *white { 255 - v } else { v } as u32;
                            rgba(c, c, c, out_a(255))
                        }
                        Rgba::Pal(pal) => {
                            let c = pal[row[x * spp] as usize];
                            rgba(c[0] as u32, c[1] as u32, c[2] as u32, out_a(255))
                        }
                        Rgba::Lab(lab) => {
                            let (r, g, b) = if bps == 16 {
                                lab.rgb(
                                    u16at(row, x * 3) as u32,
                                    u16at(row, x * 3 + 1) as i16 as i32,
                                    u16at(row, x * 3 + 2) as i16 as i32,
                                )
                            } else {
                                lab.rgb(
                                    row[x * 3] as u32 * 257,
                                    row[x * 3 + 1] as i8 as i32 * 256,
                                    row[x * 3 + 2] as i8 as i32 * 256,
                                )
                            };
                            rgba(r, g, b, out_a(255))
                        }
                        Rgba::Ycc { .. } => unreachable!(),
                    };
                }
            }
        }
    }
    // resolution (getTiffStreamResolution)
    let fx = t.rational(m, 282);
    let fy = t.rational(m, 283);
    if fx.is_some() || fy.is_some() {
        let fx = fx.or(fy).unwrap();
        let fy = fy.unwrap_or(fx);
        if !fx.is_nan()
            && !fy.is_nan()
            && (0.0..=(1u32 << 29) as f32).contains(&fx)
            && (0.0..=(1u32 << 29) as f32).contains(&fy)
        {
            if t.get1(m, 296).unwrap_or(2) == 3 {
                img.xres = (2.54 * fx as f64 + 0.5) as i32;
                img.yres = (2.54 * fy as f64 + 0.5) as i32;
            } else {
                img.xres = (fx as f64 + 0.5) as i32;
                img.yres = (fy as f64 + 0.5) as i32;
            }
        }
    }
    img.format = ImageFormat::Tiff {
        compression: comp_kind(comp),
    };
    // palette
    if let Some(cm) = cmap_raw {
        if bps > 8 {
            lept.says("colormap size > 256");
            return err("tiff", "palette larger than 256");
        }
        let n = 1usize << bps;
        img.cmap = Some(
            (0..n)
                .map(|i| {
                    [
                        (cm[i] >> 8) as u8,
                        (cm[n + i] >> 8) as u8,
                        (cm[2 * n + i] >> 8) as u8,
                        255,
                    ]
                })
                .collect(),
        );
        // pixSetColormap -> pixcmapIsValid(cmap, NULL): the pixels are not checked (the palette remains even at 32 bpp)
        if d <= 8 {
            super::check_cmap(&img)?;
        }
        if bps == 1 {
            img = img.remove_colormap_based_on_src("tiff")?;
        }
    }
    // orientation
    if let Some(o) = t.get1(m, 274).filter(|o| (1..=8).contains(o)) {
        const FULL: [(bool, bool, i32); 8] = [
            (false, false, 0),
            (false, true, 0),
            (true, true, 0),
            (true, false, 0),
            (false, true, -1),
            (false, false, 1),
            (false, true, 1),
            (false, false, -1),
        ];
        const PARTIAL: [(bool, bool, i32); 8] = [
            (false, false, 0),
            (false, false, 0),
            (false, false, 0),
            (false, false, 0),
            (false, true, -1),
            (false, true, 1),
            (true, false, 1),
            (false, true, -1),
        ];
        let o = o as usize - 1;
        if read_oriented {
            // libtiff performs the flips itself for a TOPLEFT request
            match o {
                1 | 5 => img.flip_lr(),
                2 | 6 => {
                    img.flip_lr();
                    img.flip_tb();
                }
                3 | 7 => img.flip_tb(),
                _ => {}
            }
        }
        let (v, hf, rot) = if read_oriented { PARTIAL[o] } else { FULL[o] };
        if v {
            img.flip_tb();
        }
        if hf {
            img.flip_lr();
        }
        if rot != 0 {
            img = img.rotate90("tiff", rot)?;
        }
    }
    Ok(img)
}

#[cfg(test)]
mod pred_tests {
    #[test]
    fn hor_acc8_matches_loop() {
        let mut st = 0x9e37_79b9u64;
        for s in 1..=4usize {
            for n in 0..40usize {
                let len = n * s;
                let row: Vec<u8> = (0..len)
                    .map(|_| {
                        st ^= st << 13;
                        st ^= st >> 7;
                        st ^= st << 17;
                        st as u8
                    })
                    .collect();
                let mut a = row.clone();
                let mut b = row.clone();
                match s {
                    1 => super::hor_acc8::<1>(&mut a),
                    2 => super::hor_acc8::<2>(&mut a),
                    3 => super::hor_acc8::<3>(&mut a),
                    _ => super::hor_acc8::<4>(&mut a),
                }
                for i in s..len {
                    b[i] = b[i].wrapping_add(b[i - s]);
                }
                assert_eq!(a, b, "s={s} n={n}");
            }
        }
    }
}

/// RUSTSEC-2026-0344 (ruzstd < 0.9.1): a compressed zstd block whose sequences expand far beyond the 128 KiB
/// `Block_Maximum_Size` was decoded in full before the caller's `take(need)` could stop it (a ~22 KB strip
/// allocated ~1.3 GB). ruzstd >= 0.9.1 rejects the block, so the strip fails as with libzstd's corrupted-block error.
#[cfg(test)]
mod zstd_tests {
    /// Frame (window 1 MiB, no content size): a raw block with one byte `A`, then one compressed block with no
    /// literals and `n` sequences in RLE mode (LL code 0, OF code 2 + extra 0 = offset 1, ML code 52 + extra
    /// `ml` = match length `65539 + ml`), i.e. `1 + n * (65539 + ml)` output bytes from about `n * 18 / 8` input bytes.
    fn bomb(n: usize, ml: u16) -> Vec<u8> {
        let mut f = vec![0x28, 0xB5, 0x2F, 0xFD, 0x00, 10 << 3];
        f.extend_from_slice(&[1 << 3, 0, 0, b'A']); // raw block, size 1, not last
        let mut body = vec![0x00]; // literals: raw, size 0
        assert!(n < 0x7F00);
        if n < 128 {
            body.push(n as u8);
        } else {
            body.extend_from_slice(&[(n >> 8) as u8 + 128, n as u8]);
        }
        body.extend_from_slice(&[0x54, 0, 2, 52]); // LL/OF/ML in RLE mode + their symbols
        // backward bitstream, read back to front: per sequence OF extra (2 bits, 0) then ML extra (16 bits); the
        // 0-bit FSE states and LL extra bits add nothing; written LSB first, closed by the end-marker bit
        let mut bits = Vec::with_capacity(n * 18 + 1);
        for _ in 0..n {
            bits.extend((0..16).map(|i| ml >> i & 1 != 0));
            bits.extend_from_slice(&[false; 2]);
        }
        bits.push(true);
        let mut bytes = vec![0u8; bits.len().div_ceil(8)];
        for (i, &b) in bits.iter().enumerate() {
            bytes[i / 8] |= (b as u8) << (i % 8);
        }
        body.extend_from_slice(&bytes);
        let hdr = 1 | (2 << 1) | ((body.len() as u32) << 3); // last, compressed
        f.extend_from_slice(&hdr.to_le_bytes()[..3]);
        f.extend_from_slice(&body);
        f
    }

    #[test]
    fn zstd_block_bomb_is_rejected() {
        let src = bomb(10_000, 0xFFFF); // 1.3 GB
        assert!(src.len() < 23_000);
        let t = std::time::Instant::now();
        assert!(super::zstd(&src, 4096).is_err());
        assert!(t.elapsed() < std::time::Duration::from_secs(5));
        // strip path: the strip is zeroed and reported as a decode error (libtiff ZSTDDecode)
        let mut out = vec![0xAAu8; 4096];
        assert!(!super::fill_or_zero(super::zstd(&src, out.len()), &mut out));
        assert!(out.iter().all(|&b| b == 0));
    }

    #[test]
    fn zstd_block_within_limit_decodes() {
        // the same construction with one 65539-byte match stays below Block_Maximum_Size and is valid
        let src = bomb(1, 0);
        let out = super::zstd(&src, 65_540).unwrap();
        assert_eq!(out.len(), 65_540);
        assert!(out.iter().all(|&b| b == b'A'));
    }
}

/// lzma-rs returns nothing before the end of the data or a dictionary reset: it only gets the chunks a strip needs.
#[cfg(test)]
mod lzma_tests {
    /// Uncompressed LZMA2 chunk: `n` bytes `b`.
    fn chunk(control: u8, b: u8, n: usize) -> Vec<u8> {
        let mut v = vec![control];
        v.extend(((n - 1) as u16).to_be_bytes());
        v.resize(3 + n, b);
        v
    }

    #[test]
    fn decodes_only_the_chunks_of_the_strip() {
        let (a, b) = (chunk(1, b'a', 1000), chunk(2, b'b', 1000));
        // stream header, block header (LZMA2 filter), two chunks, an invalid control byte
        let mut src = vec![0xFD, b'7', b'z', b'X', b'Z', 0, 0, 0, 0, 0, 0, 0];
        src.extend([2, 0, 0x21, 1, 8, 0, 0, 0, 0, 0, 0, 0]);
        src.extend([&a[..], &b, &[0x7f]].concat());
        let out = super::lzma(&src, 1500).unwrap();
        assert_eq!(out, [vec![b'a'; 1000], vec![b'b'; 500]].concat());
        assert!(super::lzma(&src, 2001).is_err());

        let data = &src[24..];
        assert_eq!(super::lzma2_prefix(data, 1), a.len());
        assert_eq!(super::lzma2_prefix(data, 1000), a.len());
        assert_eq!(super::lzma2_prefix(data, 1001), a.len() + b.len());
        assert_eq!(super::lzma2_prefix(data, 2001), data.len());
        // LZMA chunks: 2 MiB from 10 bytes, with and without a properties byte
        let full = [0xff, 0xff, 0xff, 0, 9, 0x5d, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let more = [0x9f, 0xff, 0xff, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let data = [&full[..], &more, &more].concat();
        assert_eq!(super::lzma2_prefix(&data, 1 << 21), 16);
        assert_eq!(super::lzma2_prefix(&data, (1 << 21) + 1), 31);
        assert_eq!(super::lzma2_prefix(&data[..20], (1 << 21) + 1), 20);
    }
}
