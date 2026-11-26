//! PNG decoder (bit-exact Leptonica path: palette/tRNS, 1/2/4/16 bit, alpha blending) + conversion to gray;
//! small images are also recognized with the real model (all color/gray preprocessing branches).
#![no_main]
use libfuzzer_sys::fuzz_target;
mod common;

fuzz_target!(|data: &[u8]| {
    let Ok(p) = tesseroxide::Pix::decode_png(data) else {
        return;
    };
    let (w, h) = (p.w(), p.h());
    if w.saturating_mul(h) > 1 << 22 {
        return;
    }
    let g = p.to_gray();
    assert_eq!(g.data.len(), g.w * g.h);
    if w * h <= 1 << 16 {
        let mut s = common::engine().session();
        let _ = s.recognize_line(&p, &common::tight_opts(true));
        let _ = s.recognize_line(&p, &common::tight_opts(false));
    }
});
