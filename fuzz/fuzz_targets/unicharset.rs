//! Unicharset text readers (model::Unicharset — network/beam view; unichar::UnicharsetExt — dictionary
//! view) and encoding helpers (encode_word, unichar_to_id, step).
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = tesseroxide::model::Unicharset::parse(&String::from_utf8_lossy(data));
    let Ok(us) = tesseroxide::unichar::UnicharsetExt::parse(data) else {
        return;
    };
    // Encode the last line of the same data as a word
    let tail = data.rsplit(|&b| b == b'\n').next().unwrap_or(&[]);
    let _ = us.encode_word(tail);
    let _ = us.encode_string(tail);
    let _ = us.unichar_to_id(tail);
    if !tail.is_empty() {
        let _ = us.step(tail);
    }
    for id in 0..us.len().min(64) as i32 {
        let _ = us.id_to_unichar_ext(id);
        let _ = us.is_rtl(id);
        let _ = us.mirror(id);
    }
});
