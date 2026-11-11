//! tesseroxide — a pure-Rust port of the Tesseract 5 OCR engine (LSTM).
//!
//! Reads Tesseract `.traineddata` models and reproduces Tesseract 5.5.4 / Leptonica 1.87 results: line
//! recognition, page layout analysis (all page segmentation modes), orientation and script detection, image
//! decoding and the txt/TSV/hOCR/ALTO/PAGE/box/PDF renderers. Models are not bundled.
//!
//! Entry points:
//! - [`Engine`] / [`Session`]: load a model, recognize lines ([`Session::recognize_line`]) or pages
//!   ([`Engine::recognize_page`], [`Engine::recognize_pages`]) with [`Options`] / [`PageOptions`];
//! - [`io::read_image`]: read PNG, JPEG, TIFF, BMP, PNM, GIF, WebP or JPEG 2000 into [`Pix`] pages;
//! - [`compat::TessApi`]: a `TessBaseAPI`-like layer with tessdata discovery, parameters and renderers;
//! - [`result::Page`]: the block → paragraph → line → word → symbol result hierarchy.
//!
//! ```no_run
//! use tesseroxide::{Engine, PageOptions};
//! # fn main() -> tesseroxide::Result<()> {
//! let engine = Engine::load("/usr/share/tesseract-ocr/5/tessdata/eng.traineddata")?;
//! let pages = tesseroxide::io::read_image("scan.tiff")?;
//! let page = engine.recognize_page(&pages[0], &PageOptions { psm: 3, ..Default::default() })?;
//! print!("{}", page.text());
//! # Ok(())
//! # }
//! ```
//!
//! The command line (`tesseroxide`, `tox`), the C ABI and the Python binding are described in the README.
pub mod act;
pub mod batch;
pub mod beam;
pub mod cli;
pub mod compat;
pub mod cxxsort;
pub mod dict;
pub mod engine;
pub mod decode;
pub mod error;
pub mod forward;
pub mod gemm;
mod gemm_neon;
pub mod image;
pub mod io;
pub mod layout;
pub mod memprof;
pub mod model;
pub mod multilang;
pub mod netinput;
pub mod osd;
pub mod page;
pub mod params;
pub mod platform;
pub mod preprocess;
pub mod reader;
pub mod render;
pub mod result;
mod simd;
pub mod tessdata;
pub mod trie;
pub mod unichar;
mod tables;
#[cfg(test)]
pub mod testutil;

pub use engine::{Engine, LineOutput, LinePart, Options, Session};
pub use error::{Error, Result};
pub use image::ImageRef;
pub use netinput::{Pix, Rgb};
pub use page::api::PageOptions;
pub use preprocess::Gray;
