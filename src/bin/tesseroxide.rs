//! `tesseroxide` — command line compatible with Tesseract 5.5 (short name: `tox`).
//!
//! The implementation lives in the library ([`tesseroxide::cli`]); this file is only the entry
//! point, so that the same code builds under two binary names (`tesseroxide`, `tox`). Usage: `tesseroxide img.png stdout -l eng`.
fn main() -> std::process::ExitCode {
    tesseroxide::cli::run(std::env::args().collect())
}
