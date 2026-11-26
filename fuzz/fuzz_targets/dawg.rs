//! SquishedDawg reader + traversal (edge_char_of / next_node / end_of_word). First byte is the dawg type,
//! then 4 bytes of traversal seed, the rest is dawg data.
#![no_main]
use libfuzzer_sys::fuzz_target;
use tesseroxide::dict::{DawgType, SquishedDawg};

fuzz_target!(|data: &[u8]| {
    if data.len() < 5 {
        return;
    }
    let ty = match data[0] % 4 {
        0 => DawgType::Punctuation,
        1 => DawgType::Word,
        2 => DawgType::Number,
        _ => DawgType::Pattern,
    };
    let mut seed = u32::from_le_bytes([data[1], data[2], data[3], data[4]]);
    let Ok(d) = SquishedDawg::load(&data[5..], ty, 1) else {
        return;
    };
    // Random walk from the root node: a few unichar ids are tried at each step.
    let mut node = 0i64;
    for _ in 0..64 {
        let mut next = None;
        for _ in 0..8 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let uid = (seed >> 16) as i32 % 512;
            for eow in [false, true] {
                let e = d.edge_char_of(node, uid, eow);
                if e >= 0 {
                    let _ = d.end_of_word(e);
                    next = Some(d.next_node(e));
                }
            }
        }
        match next {
            Some(n) if n > 0 => node = n,
            _ => break,
        }
    }
});
