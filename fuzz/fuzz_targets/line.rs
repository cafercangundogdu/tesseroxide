//! End-to-end `recognize_line` on random small gray images (PSM 7 crop/textord, scaling,
//! forward, inverted-color retry, beam + dictionary, option modes).
//! Input: [w, h, flags, ...pixels]; w 1..=256, h 1..=96; missing pixels repeat cyclically.
#![no_main]
use libfuzzer_sys::fuzz_target;
use tesseroxide::{Gray, Options};
mod common;

fuzz_target!(|data: &[u8]| {
    if data.len() < 4 {
        return;
    }
    let w = 1 + data[0] as usize;
    let h = 1 + (data[1] as usize % 96);
    let f = data[2];
    let px = &data[3..];
    let buf: Vec<u8> = (0..w * h).map(|i| px[i % px.len()]).collect();
    let Ok(img) = Gray::from_raw(w, h, buf) else {
        return;
    };
    let opt = Options {
        tight_crop: f & 1 == 0,
        use_dict: f & 2 == 0,
        invert_threshold: if f & 4 == 0 { 0.7 } else { 0.0 },
        lstm_choice_mode: ((f >> 3) % 3) as i32,
        max_scaled_width: 4096,
        max_input_pixels: 1 << 20,
        ..Options::default()
    };
    let mut s = common::engine().session();
    let _ = s.recognize_line(&img, &opt);
});
