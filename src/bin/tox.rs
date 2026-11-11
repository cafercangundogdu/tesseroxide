//! `tox` — short name for the `tesseroxide` command line; identical code, different `argv[0]`.
//!
//! Usage: `tox img.png stdout -l eng`. Help texts take the program name from `argv[0]`, so the
//! output appears as `tox ...` (Tesseract also prints its own name this way).
fn main() -> std::process::ExitCode {
    tesseroxide::cli::run(std::env::args().collect())
}
