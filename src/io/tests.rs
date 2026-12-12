//! io tests: small files generated in memory + (if available) comparison against the Leptonica reference corpus.
use super::*;

/// Comparison of `ref/io/dumps` (leptdump output) with `ref/io/files`. Skipped if not present in the environment.
/// Run: `TESSEROXIDE_IO_REF=/path/to/ref/io cargo test --release io::tests::leptonica_corpus -- --nocapture`
#[test]
fn leptonica_corpus() {
    corpus("files", "dumps", |i| i.clone());
    // TIFF variant corpus (gen_tiff2.py: BigTIFF, tiled, separate planes, YCbCr, CIELab...); if present
    corpus("files2", "dumps2", |i| i.clone());
    // mutated TIFFs (strip data bit flips / noise / truncated byte counts, every codec): libtiff 4.7.2 behaviour on
    // corrupt data (ref/io/mutate.py, dumps with vanilla zlib 1.2.12: ref/io/redump.py); if present
    corpus("files3", "dumps3", |i| i.clone());
}

/// `ref/io/tdumps` (tessinput: Tesseract `SetImage` + `GetInputImage()`) against [`Image::tesseract_input`].
#[test]
fn tesseract_input_corpus() {
    corpus("files", "tdumps", Image::tesseract_input);
    corpus("files2", "tdumps2", Image::tesseract_input);
}

fn corpus(fsub: &str, sub: &str, f: fn(&Image) -> Image) {
    // default: the first ref/io found in the parent directories of the repo root
    let dir = std::env::var("TESSEROXIDE_IO_REF").unwrap_or_else(|_| {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .map(|a| a.join("ref/io"))
            .find(|p| p.join("files").is_dir())
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    });
    let files = std::path::Path::new(&dir).join(fsub);
    let dumps = std::path::Path::new(&dir).join(sub);
    let Ok(rd) = std::fs::read_dir(&files) else {
        eprintln!("ref/io/{fsub} missing, skipped ({dir})");
        return;
    };
    let mut names: Vec<_> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    let only = std::env::var("TESSEROXIDE_IO_ONLY").ok();
    let (mut ok, mut bad) = (0, Vec::new());
    for n in &names {
        if only.as_ref().is_some_and(|o| !n.contains(o.as_str())) {
            continue;
        }
        let pages: usize = std::fs::read_to_string(dumps.join(format!("{n}.pages")))
            .map(|s| s.trim().parse().unwrap_or(0))
            .unwrap_or(0);
        let got = read_images(files.join(n));
        let res = match (&got, pages) {
            (Err(_), 0) => Ok(()),
            (Err(e), _) => Err(format!("error: {e}")),
            (Ok(v), 0) => Err(format!(
                "Leptonica could not read, we read {} pages",
                v.len()
            )),
            (Ok(v), p) if v.len() != p => Err(format!("page count {} != {p}", v.len())),
            (Ok(v), _) => v
                .iter()
                .enumerate()
                .map(|(i, img)| compare(&f(img), &dumps.join(format!("{n}.{i}.dump"))))
                .collect::<Result<Vec<_>, _>>()
                .map(|_| ()),
        };
        match res {
            Ok(()) => ok += 1,
            Err(e) => bad.push(format!("{n}: {e}")),
        }
    }
    eprintln!(
        "io corpus ({fsub}/{sub}): {ok} same, {} different",
        bad.len()
    );
    for b in &bad {
        eprintln!("  DIFF {b}");
    }
    assert!(bad.is_empty());
}

fn compare(img: &Image, dump: &std::path::Path) -> Result<(), String> {
    let d = std::fs::read(dump).map_err(|e| e.to_string())?;
    let nl = d.iter().position(|&b| b == b'\n').unwrap();
    let hdr: Vec<i64> = std::str::from_utf8(&d[..nl])
        .unwrap()
        .split_whitespace()
        .map(|s| s.parse().unwrap())
        .collect();
    let mut p = nl + 1;
    let mut cmap = Vec::new();
    for _ in 0..hdr[7] {
        let e = p + d[p..].iter().position(|&b| b == b'\n').unwrap();
        let c: Vec<u8> = std::str::from_utf8(&d[p..e])
            .unwrap()
            .split_whitespace()
            .map(|s| s.parse().unwrap())
            .collect();
        cmap.push([c[0], c[1], c[2], c[3]]);
        p = e + 1;
    }
    let mine = [
        img.w as i64,
        img.h as i64,
        img.depth as i64,
        img.spp as i64,
        img.xres as i64,
        img.yres as i64,
        img.format.iff() as i64,
    ];
    if mine[..] != hdr[..7] {
        return Err(format!("header {mine:?} != {:?}", &hdr[..7]));
    }
    let cm = img.cmap.clone().unwrap_or_default();
    if cm != cmap {
        return Err(format!(
            "palette differs ({} / {} colors)",
            cm.len(),
            cmap.len()
        ));
    }
    let px: Vec<u32> = d[p..]
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    padding_is_zero(img)?;
    let vals = img.values();
    if px.len() != vals.len() {
        return Err("pixel count".into());
    }
    let diffs: Vec<usize> = (0..px.len()).filter(|&i| px[i] != vals[i]).collect();
    if !diffs.is_empty() {
        let i = diffs[0];
        let maxd = diffs
            .iter()
            .map(|&i| {
                (0..4)
                    .map(|k| {
                        ((px[i] >> (8 * k)) as u8 as i32 - (vals[i] >> (8 * k)) as u8 as i32).abs()
                    })
                    .max()
                    .unwrap()
            })
            .max()
            .unwrap();
        return Err(format!(
            "{} pixels differ (first ({}, {}): {:08x} != {:08x}, max channel diff {maxd})",
            diffs.len(),
            i % img.w,
            i / img.w,
            vals[i],
            px[i]
        ));
    }
    Ok(())
}

/// Packed-storage invariant: the bits after the last pixel of each row are 0.
pub(super) fn padding_is_zero(img: &Image) -> Result<(), String> {
    let used = img.w * img.depth as usize;
    if img.depth < 8 && !used.is_multiple_of(8) {
        for y in 0..img.h {
            if img.row(y)[img.bpl() - 1] & (0xff >> (used % 8)) != 0 {
                return Err(format!("row {y}: padding bits set"));
            }
        }
    }
    Ok(())
}

#[test]
fn detect() {
    assert_eq!(detect_format(b"BM\0\0"), ImageFormat::Bmp);
    assert_eq!(detect_format(&[0xff, 0xd8, 0xff]), ImageFormat::Jpeg);
    assert_eq!(detect_format(b"P5 1 1 255\n\0"), ImageFormat::Pnm);
    assert_eq!(detect_format(b"GIF89a"), ImageFormat::Gif);
    assert_eq!(detect_format(b"RIFF\0\0\0\0WEBPVP8 "), ImageFormat::WebP);
    assert_eq!(detect_format(b"%PDF-1.4"), ImageFormat::Pdf);
    assert_eq!(detect_format(b"hello"), ImageFormat::Unknown);
    assert_eq!(
        ImageFormat::Tiff {
            compression: TiffCompression::G4
        }
        .iff(),
        8
    );
}

#[test]
fn pnm_small() {
    let img = &decode(b"P5\n# c\n3 1\n15\n\x00\x07\x0f").unwrap()[0];
    assert_eq!((img.depth, img.values()), (4, vec![0, 7, 15]));
    assert_eq!(img.to_pix().to_gray().data, vec![0, 119, 255]);
    let img = &decode(b"P1\n4 1\n1 0 1 1\n").unwrap()[0];
    assert_eq!(img.values(), vec![1, 0, 1, 1]);
    assert_eq!(img.to_pix().to_gray().data, vec![0, 255, 0, 0]);
    let img = &decode(b"P6 1 1 255\n\x01\x02\x03").unwrap()[0];
    assert_eq!(img.values(), vec![0x0102_0300]);
    assert!(decode(b"P5 3 1 100\n\0\0\0").is_err()); // maxval 100 is not supported
}

#[test]
fn bmp_small() {
    // 2x1 24 bit, bottom-up
    let mut f = Vec::new();
    f.extend_from_slice(b"BM");
    f.extend_from_slice(&(54u32 + 8).to_le_bytes());
    f.extend_from_slice(&[0; 4]);
    f.extend_from_slice(&54u32.to_le_bytes());
    f.extend_from_slice(&40u32.to_le_bytes());
    f.extend_from_slice(&2i32.to_le_bytes());
    f.extend_from_slice(&1i32.to_le_bytes());
    f.extend_from_slice(&1u16.to_le_bytes());
    f.extend_from_slice(&24u16.to_le_bytes());
    f.extend_from_slice(&[0; 24]);
    f.extend_from_slice(&[1, 2, 3, 4, 5, 6, 0, 0]);
    let img = &decode(&f).unwrap()[0];
    assert_eq!(img.values(), vec![0x0302_01ff, 0x0605_04ff]);
    assert!(matches!(img.to_pix(), crate::Pix::Rgb(_)));
}

#[test]
fn png_matches_decode_png() {
    // Image::to_pix must be identical to Pix::decode_png for PNG
    let enc = |w: u32,
               h: u32,
               ct: ::png::ColorType,
               bd: ::png::BitDepth,
               data: &[u8],
               pal: Option<&[u8]>,
               trns: Option<&[u8]>| {
        let mut out = Vec::new();
        {
            let mut e = ::png::Encoder::new(&mut out, w, h);
            e.set_color(ct);
            e.set_depth(bd);
            if let Some(p) = pal {
                e.set_palette(p.to_vec());
            }
            if let Some(t) = trns {
                e.set_trns(t.to_vec());
            }
            e.write_header().unwrap().write_image_data(data).unwrap();
        }
        out
    };
    use ::png::{BitDepth as B, ColorType as C};
    let pal = [255, 0, 0, 0, 0, 255, 9, 9, 9, 200, 200, 200];
    let cases = vec![
        enc(8, 1, C::Grayscale, B::One, &[0b1010_0000], None, None),
        enc(4, 1, C::Grayscale, B::Two, &[0b00_01_10_11], None, None),
        enc(2, 1, C::Grayscale, B::Four, &[0x3f], None, None),
        enc(
            2,
            1,
            C::Grayscale,
            B::Sixteen,
            &[0x12, 0xff, 0xab, 0x01],
            None,
            None,
        ),
        enc(2, 1, C::Grayscale, B::Eight, &[0, 10], None, Some(&[0, 0])),
        enc(
            2,
            1,
            C::GrayscaleAlpha,
            B::Eight,
            &[0, 128, 50, 255],
            None,
            None,
        ),
        enc(1, 1, C::Rgb, B::Eight, &[255, 0, 0], None, None),
        enc(1, 1, C::Rgb, B::Eight, &[7, 7, 7], None, None),
        enc(
            2,
            1,
            C::Rgba,
            B::Eight,
            &[0, 0, 0, 0, 10, 20, 30, 99],
            None,
            None,
        ),
        enc(2, 1, C::Indexed, B::Eight, &[0, 1], Some(&pal[..6]), None),
        enc(2, 1, C::Indexed, B::Eight, &[1, 0], Some(&pal[6..]), None),
        enc(2, 1, C::Indexed, B::Four, &[0x01], Some(&pal[..6]), None),
        enc(
            4,
            1,
            C::Indexed,
            B::Two,
            &[0b00_01_10_11],
            Some(&pal),
            Some(&[128]),
        ),
        enc(
            8,
            1,
            C::Indexed,
            B::One,
            &[0b1010_0000],
            Some(&pal[..6]),
            None,
        ),
        enc(
            8,
            1,
            C::Indexed,
            B::One,
            &[0b1010_0000],
            Some(&[0, 0, 0, 255, 255, 255]),
            None,
        ),
        enc(
            8,
            1,
            C::Indexed,
            B::One,
            &[0b1010_0000],
            Some(&[40, 40, 40, 255, 255, 255]),
            None,
        ),
    ];
    for (i, c) in cases.iter().enumerate() {
        let a = decode(c).unwrap()[0].to_pix();
        let b = crate::Pix::decode_png(c).unwrap();
        let same = match (&a, &b) {
            (crate::Pix::Gray(x), crate::Pix::Gray(y)) => x.data == y.data,
            (crate::Pix::Rgb(x), crate::Pix::Rgb(y)) => x.data == y.data,
            _ => false,
        };
        assert!(same, "case {i}: {a:?} != {b:?}");
    }
}

#[test]
fn orientation_helpers() {
    for depth in [4u8, 8, 16, 32] {
        let mut img = Image::from_values(3, 2, depth, &[1, 2, 3, 4, 5, 6]);
        let cw = img.rotate90("x", 1).unwrap();
        assert_eq!((cw.w, cw.h, cw.values()), (2, 3, vec![4, 1, 5, 2, 6, 3]));
        let ccw = img.rotate90("x", -1).unwrap();
        assert_eq!(ccw.values(), vec![3, 6, 2, 5, 1, 4]);
        img.flip_tb();
        assert_eq!(img.values(), vec![4, 5, 6, 1, 2, 3]);
        img.flip_lr();
        assert_eq!(img.values(), vec![6, 5, 4, 3, 2, 1]);
    }
    // 1 bpp: invert keeps the row padding 0, flips work on bits
    let mut img = Image::from_values(
        11,
        2,
        1,
        &[
            1, 0, 0, 1, 1, 0, 1, 0, 0, 0, 1, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 1,
        ],
    );
    img.invert();
    assert_eq!(
        img.values(),
        vec![
            0, 1, 1, 0, 0, 1, 0, 1, 1, 1, 0, 1, 0, 0, 1, 1, 1, 1, 1, 1, 1, 0
        ]
    );
    padding_is_zero(&img).unwrap();
    img.flip_lr();
    assert_eq!(
        img.values(),
        vec![
            0, 1, 1, 1, 0, 1, 0, 0, 1, 1, 0, 0, 1, 1, 1, 1, 1, 1, 1, 0, 0, 1
        ]
    );
    padding_is_zero(&img).unwrap();
}

/// PNG IHDR (+ truncated IDAT) — CRCs correct; the fuzz minimizations ref/qa/fuzz-crashes/min/png-{3,4}.bin
/// (160 x 2424845 RGB and 159 x 4294377490 RGBA; the fuzz build does not check the CRC) have these headers.
fn png_header(w: u32, h: u32, depth: u8, color: u8) -> Vec<u8> {
    png_start(w, h, depth, color, &[])
}

/// [`png_header`] with `chunks` (type, data) between the IHDR and the IDAT.
fn png_start(w: u32, h: u32, depth: u8, color: u8, chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut v = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let mut ihdr = w.to_be_bytes().to_vec();
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([depth, color, 0, 0, 0]);
    for (name, data) in [(b"IHDR", &ihdr[..])].iter().chain(chunks) {
        v.extend(png_chunk(name, data));
    }
    // truncated IDAT
    v.extend([0, 0, 0x0c, 0xcb, b'I', b'D', b'A', b'T', 0x78, 0x9c, 0xed]);
    v
}

/// A chunk with its length and CRC.
fn png_chunk(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let body = [&name[..], data].concat();
    let len = (data.len() as u32).to_be_bytes();
    [&len[..], &body, &png::crc32(&body).to_be_bytes()].concat()
}

/// Optional chunks that are damaged, repeated or in the wrong place do not matter: libpng only warns about them. The
/// first intact resolution and transparency count.
#[test]
fn png_damaged_optional_chunks() {
    let encode = |color, palette: &[u8], data: &[u8]| {
        let mut out = vec![];
        let mut e = ::png::Encoder::new(&mut out, 2, 1);
        e.set_color(color);
        if !palette.is_empty() {
            e.set_palette(palette.to_vec());
        }
        let mut w = e.write_header().unwrap();
        w.write_image_data(data).unwrap();
        w.finish().unwrap();
        out
    };
    let insert = |file: &[u8], at: usize, chunks: &[Vec<u8>]| {
        [&file[..at], &chunks.concat(), &file[at..]].concat()
    };
    let phys = |x: u32, unit: u8| {
        png_chunk(
            b"pHYs",
            &[&x.to_be_bytes()[..], &x.to_be_bytes(), &[unit]].concat(),
        )
    };
    let crc_error = |mut chunk: Vec<u8>| {
        *chunk.last_mut().unwrap() ^= 1;
        chunk
    };
    let after_ihdr = 33;
    let mut damaged = vec![
        png_chunk(b"tEXt", b"no separator"),
        png_chunk(b"tEXt", &[b'K'; 100]),
        png_chunk(b"zTXt", b"Title\0\x07data"),
        png_chunk(b"iTXt", b"Title\0\x05\0en\0T\0abc"),
        png_chunk(b"iTXt", b"Title\0\0\0en\0T\0\xff\xfe"),
        png_chunk(b"gAMA", b"\0"),
        png_chunk(b"gAMA", b"\0\0\xb1\x8f"),
        png_chunk(b"gAMA", b"\0\0\xb1\x8f"),
        png_chunk(b"sRGB", b"\x09"),
        png_chunk(b"cHRM", b"\0"),
        png_chunk(b"acTL", b"\0"),
        png_chunk(b"iCCP", b"x"),
        png_chunk(b"pHYs", b"\0"),
        crc_error(phys(5906, 1)),
        phys(11811, 1),
        phys(23622, 1),
    ];
    let palette = [9, 9, 9, 200, 100, 50];
    use ::png::ColorType::*;
    for (file, trns) in [
        (encode(Grayscale, &[], &[7, 8]), &b"\0"[..]),
        (encode(Grayscale, &[], &[7, 8]), b"\0\x07\0"),
        (encode(Rgb, &[], &[1, 2, 3, 4, 5, 6]), b"\0\x01"),
        (encode(Rgba, &[], &[1, 2, 3, 255, 4, 5, 6, 0]), b"\0\x01"),
        (encode(Indexed, &palette, &[0, 1]), b"\0"), // before the palette
    ] {
        damaged.push(png_chunk(b"tRNS", trns));
        let got = insert(&file, after_ihdr, &damaged);
        damaged.pop();
        let pix = |b: &[u8]| crate::Pix::decode_png(b).unwrap().to_gray().data;
        assert_eq!(pix(&got), pix(&file));
        let (got, want) = (decode_first(&got).unwrap(), decode_first(&file).unwrap());
        assert_eq!(
            (got.depth, got.spp, &got.cmap),
            (want.depth, want.spp, &want.cmap)
        );
        assert_eq!(got.values(), want.values());
        assert_eq!((got.xres, got.yres), (300, 300));
    }
    // an unknown unit: no resolution, also if there is another chunk
    let gray = encode(Grayscale, &[], &[7, 8]);
    let f = insert(&gray, after_ihdr, &[phys(5906, 2), phys(11811, 1)]);
    assert_eq!(decode_first(&f).unwrap().xres, 0);
    // transparency of a palette: no values, more than colours, a CRC error; the last one is used
    let file = encode(Indexed, &palette, &[0, 1]);
    let idat = file.windows(4).position(|w| w == b"IDAT").unwrap() - 4;
    let mut trns = vec![
        png_chunk(b"tRNS", &[]),
        png_chunk(b"tRNS", &[0; 3]),
        crc_error(png_chunk(b"tRNS", &[0; 2])),
    ];
    assert_eq!(decode_first(&insert(&file, idat, &trns)).unwrap().spp, 1);
    trns.push(png_chunk(b"tRNS", &[5, 6]));
    let img = decode_first(&insert(&file, idat, &trns)).unwrap();
    assert_eq!((img.spp, img.values()), (4, vec![0x0909_0905, 0xc864_3206]));
}

/// The dimensions in the header are rejected by the libpng + Leptonica limits before any buffer is allocated (previously: a giant allocation).
#[test]
fn png_size_limits_before_alloc() {
    let msg = |b: &[u8]| match crate::Pix::decode_png(b) {
        Err(e) => e.to_string(),
        Ok(_) => "ok".into(),
    };
    let m = msg(&png_header(160, 0x0025_000d, 8, 2));
    assert!(m.contains("Image height exceeds user limit in IHDR"), "{m}");
    let m = msg(&png_header(0x9f, 0xfff7_0012, 8, 6));
    assert!(
        m.contains("PNG unsigned integer out of range") || m.contains("Invalid"),
        "{m}"
    );
    // below the libpng limit, above the Leptonica pixCreate limit (2^31 bytes)
    let m = msg(&png_header(30000, 30000, 8, 2));
    assert!(m.contains("requested bytes >= 2^31"), "{m}");
    let e = decode(&png_header(30000, 30000, 8, 6))
        .unwrap_err()
        .to_string();
    assert!(e.contains("requested bytes >= 2^31"), "{e}");
    // the same size at 1 bpp fits in Leptonica: the header passes, the failure is missing data
    let m = msg(&png_header(30000, 30000, 1, 0));
    assert!(!m.contains("2^31") && m != "ok", "{m}");
}

/// A palette or gray image with tRNS becomes 32 bpp: the limit applies to that size, not to the stored depth (a
/// 40000 x 40000 1 bpp image of a few hundred kilobytes asked for 6.4 GB).
#[test]
fn png_trns_size_limit() {
    let both = |b: &[u8]| {
        [
            decode(b).map(|_| ()).unwrap_err().to_string(),
            crate::Pix::decode_png(b)
                .map(|_| ())
                .unwrap_err()
                .to_string(),
        ]
    };
    let (pal, alpha) = (&[0u8, 0, 0, 255, 255, 255][..], &[0u8, 128][..]);
    for depth in [1, 2, 4, 8] {
        let palette = [(b"PLTE", pal), (b"tRNS", alpha)];
        for m in both(&png_start(40000, 40000, depth, 3, &palette)) {
            assert!(
                m.contains("requested bytes >= 2^31 (w = 40000, h = 40000, d = 32)"),
                "{m}"
            );
        }
        // without tRNS the packed image fits: the error is the missing data
        for m in both(&png_start(40000, 40000, depth, 3, &palette[..1])) {
            assert!(!m.contains("2^31"), "{m}");
        }
        for m in both(&png_start(40000, 40000, depth, 0, &[(b"tRNS", &[0, 0])])) {
            assert!(m.contains("requested bytes >= 2^31"), "{m}");
        }
    }
}

/// The colormap removal of a 1 bpp image gives 8 or 32 bpp.
#[test]
fn remove_colormap_size_limit() {
    for (blue, d) in [(40, 8), (90, 32)] {
        let expand = |w| {
            let mut img = Image::new(w, 1, 1);
            img.cmap = Some(vec![[40, 40, blue, 255], [255; 4]]);
            img.remove_colormap_based_on_src("x")
                .map(|i| (i.w, i.depth as usize))
        };
        let w = (1 << 29) / d; // 2^24 words per row
        let e = expand(w).unwrap_err().to_string();
        assert!(e.contains("wpl >= 2^24"), "{e}");
        assert_eq!(expand(w - 32).unwrap(), (w - 32, d));
    }
}

#[test]
fn gif_raster_limit() {
    // 65535 x 65535 at 1 bpp fits in a Pix, the giflib raster (1 byte per pixel) does not
    let mut g = b"GIF89a\xff\xff\xff\xff\x80\0\0\0\0\0\xff\xff\xff".to_vec();
    g.extend(b",\0\0\0\0\xff\xff\xff\xff\0\x02\x02\x44\x01\0;");
    let e = decode(&g).map(|_| ()).unwrap_err().to_string();
    assert!(e.contains("image too large (65535x65535)"), "{e}");
}

/// `try_to_pix` / `try_into_pix`: 2^31 bytes is too large, whatever the size of the packed image.
#[test]
fn converted_size_limits() {
    let sized = |w, h, depth, cmap: Option<Vec<[u8; 4]>>| {
        // the limit is checked before the pixels are used
        let mut i = Image::new(1, 1, depth).header_only();
        (i.w, i.h, i.cmap) = (w, h, cmap);
        i
    };
    let color: Vec<[u8; 4]> = vec![[1, 2, 3, 255]; 256];
    for img in [
        sized(65536, 32768, 1, None),
        sized(65536, 32768, 1, Some(color[..2].to_vec())),
        sized(65536, 32768, 2, None),
        sized(65536, 32768, 4, Some(color[..16].to_vec())),
        // 3 bytes per pixel
        sized(26755, 26755, 8, Some(color.clone())),
    ] {
        let e = img.try_to_pix().map(|_| ()).unwrap_err().to_string();
        assert!(e.contains("2^31 bytes or more"), "{e}");
        let e = img.try_into_pix().map(|_| ()).unwrap_err().to_string();
        assert!(e.contains("2^31 bytes or more"), "{e}");
    }
    assert!(check_converted(26754, 26754, 3).is_ok());
    assert!(check_converted(usize::MAX, 2, 1).is_err());
}

/// Memory that is not available is an error, not an abort.
#[test]
fn allocation_failure() {
    let all = isize::MAX as usize;
    for m in [
        try_zeroed::<u8>("x", all).unwrap_err().to_string(),
        try_zeroed::<u32>("x", usize::MAX).unwrap_err().to_string(),
        try_with_capacity::<u8>("x", all).unwrap_err().to_string(),
    ] {
        assert!(m.contains("cannot allocate"), "{m}");
    }
    assert_eq!(try_zeroed::<u32>("x", 3).unwrap(), [0; 3]);
    assert!(try_zeroed::<u8>("x", 0).unwrap().is_empty());
    assert!(try_with_capacity::<u8>("x", 3).unwrap().capacity() >= 3);
}

#[test]
fn pix_create_limits() {
    assert!(check_pix_create("x", 1 << 24, 1, 32).is_err()); // wpl >= 2^24
    assert!(check_pix_create("x", 23171, 23171, 32).is_err());
    assert!(check_pix_create("x", 23170, 23170, 32).is_ok());
    assert!(check_pix_create("x", 20000, 20000, 8).is_ok());
    assert!(check_pix_create("x", 0, 5, 8).is_err());
}

/// Previous `to_pix` (tesseract_input copy + per-pixel `dyn Fn` conversion), the reference for the faster one.
fn old_to_pix(img: &Image) -> Pix {
    let t = img.tesseract_input();
    let (w, h) = (t.w, t.h);
    let tv = t.values();
    let gray = |f: &dyn Fn(u32) -> u8| {
        Pix::Gray(Gray {
            w,
            h,
            data: tv.iter().map(|&v| f(v)).collect(),
        })
    };
    match t.depth {
        1 => gray(&|v| if v & 1 != 0 { 0 } else { 255 }),
        2 | 4 | 8 => match &t.cmap {
            Some(cmap) => {
                let color = cmap.iter().any(|c| c[0] != c[1] || c[0] != c[2]);
                if t.depth == 8 && color {
                    let mut data = Vec::with_capacity(w * h * 3);
                    for &v in &tv {
                        let c = cmap.get(v as usize).copied().unwrap_or([0; 4]);
                        data.extend_from_slice(&c[..3]);
                    }
                    Pix::Rgb(Rgb { w, h, data })
                } else {
                    let gm = graymap(cmap, t.depth);
                    gray(&|v| gm[v as usize])
                }
            }
            None => {
                let k = match t.depth {
                    2 => 85,
                    4 => 17,
                    _ => 1,
                };
                gray(&|v| (v * k) as u8)
            }
        },
        16 => gray(&|v| (v >> 8) as u8),
        _ => {
            let mut data = Vec::with_capacity(w * h * 3);
            for &v in &tv {
                data.extend_from_slice(&[(v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8]);
            }
            if data.chunks_exact(3).all(|p| p[0] == p[1] && p[1] == p[2]) {
                Pix::Gray(Gray {
                    w,
                    h,
                    data: data.iter().step_by(3).copied().collect(),
                })
            } else {
                Pix::Rgb(Rgb { w, h, data })
            }
        }
    }
}

/// `to_pix` (no copy of the decoded image, monomorphized conversions) is identical to the previous version on the
/// whole reference corpus and on small synthetic images of every depth.
#[test]
fn to_pix_matches_previous() {
    let same = |a: &Pix, b: &Pix| match (a, b) {
        (Pix::Gray(x), Pix::Gray(y)) => x.w == y.w && x.h == y.h && x.data == y.data,
        (Pix::Rgb(x), Pix::Rgb(y)) => x.w == y.w && x.h == y.h && x.data == y.data,
        _ => false,
    };
    let mut imgs = Vec::new();
    for (d, n) in [(1u8, 2u32), (2, 4), (4, 16), (8, 256), (16, 65536)] {
        let vals: Vec<u32> = (0..15u32).map(|k| (k * 7919) % n).collect();
        let mut i = Image::from_values(5, 3, d, &vals);
        imgs.push(i.clone());
        if d <= 8 {
            i.cmap = Some(
                (0..n.min(256))
                    .map(|c| {
                        [
                            c as u8,
                            (c * 3) as u8,
                            if d == 8 { 9 } else { c as u8 },
                            255,
                        ]
                    })
                    .collect(),
            );
            imgs.push(i);
        }
    }
    let mut c = Image::from_words(
        4,
        2,
        vec![
            0x1122_3300,
            0x4444_4400,
            0x0102_03ff,
            0xffff_ff00,
            0,
            7,
            0x8080_8000,
            0x0101_0100,
        ],
    );
    imgs.push(c.clone());
    c.words_mut()
        .iter_mut()
        .for_each(|v| *v = (*v >> 24) * 0x0101_0100);
    imgs.push(c.clone());
    c.spp = 4;
    c.format = ImageFormat::Png;
    imgs.push(c);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .map(|a| a.join("ref/io"))
        .find(|p| p.join("files").is_dir());
    if let Some(dir) = dir {
        for sub in ["files", "files2"] {
            for e in std::fs::read_dir(dir.join(sub))
                .into_iter()
                .flatten()
                .flatten()
            {
                if let Ok(v) = read_images(e.path()) {
                    imgs.extend(v);
                }
            }
        }
    }
    for (k, i) in imgs.iter().enumerate() {
        assert!(
            same(&i.to_pix(), &old_to_pix(i)),
            "image {k}: depth {} cmap {}",
            i.depth,
            i.cmap.is_some()
        );
    }
}
