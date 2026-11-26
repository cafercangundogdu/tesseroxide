//! Shared helpers for the fuzz targets.
#![allow(dead_code)]
use std::path::PathBuf;
use std::sync::OnceLock;
use tesseroxide::{Engine, Gray, Options};

/// The real model used by the recognition targets: `TESSEROXIDE_FUZZ_MODEL` or, searched upward,
/// `ref/tessdata/fast/eng.traineddata` (the system tessdata if not found).
pub fn model_path() -> PathBuf {
    if let Some(p) = std::env::var_os("TESSEROXIDE_FUZZ_MODEL") {
        return PathBuf::from(p);
    }
    let mut d = std::env::current_dir().unwrap();
    loop {
        let c = d.join("ref/tessdata/fast/eng.traineddata");
        if c.is_file() {
            return c;
        }
        if !d.pop() {
            break;
        }
    }
    PathBuf::from("/opt/homebrew/share/tessdata/eng.traineddata")
}

pub fn model_bytes() -> &'static [u8] {
    static B: OnceLock<Vec<u8>> = OnceLock::new();
    B.get_or_init(|| {
        std::fs::read(model_path()).expect("could not read fuzz model (TESSEROXIDE_FUZZ_MODEL)")
    })
}

pub fn engine() -> &'static Engine {
    static E: OnceLock<Engine> = OnceLock::new();
    E.get_or_init(|| Engine::from_bytes(model_bytes(), None).expect("could not load fuzz model"))
}

/// A small fixed "text line" image (vertical bars): to run forward in the model targets.
pub fn probe_image() -> Gray {
    let (w, h) = (96usize, 24usize);
    let mut d = vec![255u8; w * h];
    for x in 0..w {
        if (x / 3) % 3 == 0 {
            for y in 5..19 {
                d[y * w + x] = 20;
            }
        }
    }
    Gray::from_raw(w, h, d).unwrap()
}

/// Tight limits so the run time stays bounded on malicious inputs.
pub fn tight_opts(tight_crop: bool) -> Options {
    Options {
        tight_crop,
        max_scaled_width: 4096,
        max_input_pixels: 1 << 20,
        ..Options::default()
    }
}
