//! TIFF reader (libtiff-exact CCITT / LZW / Deflate / PackBits decoders, strip fix-ups, RGBA error tolerance)
//! + the conversion to the recognition image. Every decoded page must be internally consistent.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() < 8 || !(data.starts_with(b"II") || data.starts_with(b"MM")) {
        return;
    }
    let Ok(pages) = tesseroxide::io::decode(data) else {
        return;
    };
    for p in &pages {
        assert_eq!(
            p.pixel_bytes(),
            tesseroxide::io::bytes_per_line(p.w, p.depth) * p.h
        );
        if p.depth < 8 && !(p.w * p.depth as usize).is_multiple_of(8) {
            // packed rows: the padding bits after the last pixel are 0
            let tail = (p.w * p.depth as usize) % 8;
            assert!(
                (0..p.h).all(|y| p.row(y)[p.bpl() - 1] & (0xff >> tail) == 0),
                "row padding set"
            );
        }
        if p.w.saturating_mul(p.h) <= 1 << 22 {
            let _ = p.to_pix();
        }
    }
});
