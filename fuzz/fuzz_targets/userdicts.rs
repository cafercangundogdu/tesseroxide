//! User dictionary (user_words) and pattern (user_patterns) readers: building the Trie + using it in the beam.
//! Input: `words \0 patterns` (word list up to the first 0 byte). Model is the real eng (fast).
#![no_main]
use libfuzzer_sys::fuzz_target;
use std::sync::{Mutex, OnceLock};
use tesseroxide::dict::UserDicts;
use tesseroxide::{Engine, Gray};
mod common;

fn engine() -> &'static Mutex<Engine> {
    static E: OnceLock<Mutex<Engine>> = OnceLock::new();
    E.get_or_init(|| Mutex::new(Engine::from_bytes(common::model_bytes(), None).unwrap()))
}

fn line() -> &'static Gray {
    static G: OnceLock<Gray> = OnceLock::new();
    G.get_or_init(common::probe_image)
}

fuzz_target!(|data: &[u8]| {
    let (w, p) = match data.iter().position(|&b| b == 0) {
        Some(i) => (&data[..i], &data[i + 1..]),
        None => (data, &[][..]),
    };
    let u = UserDicts {
        words: if w.is_empty() { None } else { Some(w.to_vec()) },
        patterns: if p.is_empty() { None } else { Some(p.to_vec()) },
    };
    let mut e = engine().lock().unwrap_or_else(|p| p.into_inner());
    let Some(d) = e.model.dict.as_mut() else {
        return;
    };
    let _ = d.set_user_dicts(&u);
    // The session beam caches the dawgs at session start: a new session per input.
    let mut s = e.session();
    let _ = s.recognize_line(line(), &common::tight_opts(false));
    drop(s);
    // from_lists path (UTF-8 split into lines)
    let ws = String::from_utf8_lossy(w);
    let ps = String::from_utf8_lossy(p);
    let wl: Vec<&str> = ws.lines().collect();
    let pl: Vec<&str> = ps.lines().collect();
    if let Some(d) = e.model.dict.as_mut() {
        let _ = d.set_user_dicts(&UserDicts::from_lists(&wl, &pl));
    }
});
