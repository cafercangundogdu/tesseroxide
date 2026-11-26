//! traineddata reader (TessdataManager + network + unicharset + recoder + dawgs) and, with the loaded model,
//! forward/beam on a small image. Expected: no panic/infinite loop/excessive memory; corrupt input gives `Err`.
#![no_main]
use libfuzzer_sys::fuzz_target;
mod common;

fuzz_target!(|data: &[u8]| {
    let Ok(e) = tesseroxide::Engine::from_bytes(data, None) else {
        return;
    };
    let img = common::probe_image();
    let mut s = e.session();
    let _ = s.recognize_line(&img, &common::tight_opts(false));
    let _ = s.recognize_line(&img, &common::tight_opts(true));
});
