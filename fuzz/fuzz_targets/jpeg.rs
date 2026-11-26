//! JPEG reader (baseline/progressive/arithmetic/lossless, fast and general Huffman paths, single-scan
//! streaming, SIMD IDCT / upsampling / colour conversion) through `io::decode`: a corrupt input must not panic,
//! loop forever or use excessive memory. Inputs without the SOI marker get one prepended.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let owned;
    let d = if data.starts_with(&[0xff, 0xd8]) {
        data
    } else {
        let mut v = vec![0xff, 0xd8];
        v.extend_from_slice(data);
        owned = v;
        &owned
    };
    if let Ok(pages) = tesseroxide::io::decode(d) {
        for p in &pages {
            assert_eq!(
                p.pixel_bytes(),
                tesseroxide::io::bytes_per_line(p.w, p.depth) * p.h
            );
        }
    }
});
