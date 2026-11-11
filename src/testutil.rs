//! Helpers shared by unit tests: locate the local reference tree (`ref/`).
//!
//! Reference assets (Tesseract dumps, corpora, golden files) are **not** part of the repository; any
//! test that needs them must skip when the directory is missing. `TESSEROXIDE_REF` overrides the
//! search, otherwise the closest `ref/` next to or above the crate root is used.
use std::path::{Path, PathBuf};

/// Local `ref/` directory, or `None` when it cannot be found.
pub fn ref_dir() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("TESSEROXIDE_REF") {
        let p = PathBuf::from(p);
        if p.is_dir() {
            return Some(p);
        }
    }
    let mut d = Path::new(env!("CARGO_MANIFEST_DIR"));
    loop {
        for c in [d.join("ref"), d.join("../ref")] {
            if c.is_dir() {
                return Some(c);
            }
        }
        d = d.parent()?;
    }
}

/// `ref/<rel>` when it exists (tests skip otherwise).
pub fn ref_path(rel: &str) -> Option<PathBuf> {
    let p = ref_dir()?.join(rel);
    p.exists().then_some(p)
}
