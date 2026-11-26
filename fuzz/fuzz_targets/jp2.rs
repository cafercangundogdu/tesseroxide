//! JPEG 2000 reader (JP2 boxes + J2K codestream: headers, packet iterator, layer 1/2, wavelet):
//! a corrupt input must not panic, loop forever or use excessive memory. If the input does not start with a
//! JP2/J2K signature, a raw codestream signature is prepended (so the box-less form is exercised too).
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let jp2 = data.starts_with(&[0, 0, 0, 0x0c, 0x6a, 0x50, 0x20, 0x20])
        || data.starts_with(&[0xff, 0x4f, 0xff, 0x51]);
    let owned;
    let d = if jp2 {
        data
    } else {
        let mut v = vec![0xff, 0x4f, 0xff, 0x51];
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
