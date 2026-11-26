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
//! # API stability
//!
//! The supported API is what the crate root re-exports, together with the modules [`compat`], [`engine`],
//! [`error`], [`io`], [`multilang`], [`params`], [`render`], [`result`] and [`tessdata`]. Changes to it follow
//! semantic versioning.
//!
//! The remaining modules are the engine's internals: the network forward pass, beam search, layout analysis,
//! SIMD kernels and so on. They are public so that tools and experiments can reach them, but they are hidden
//! from this documentation, are not covered by semantic versioning and may change in any release.
//!
//! The command line (`tesseroxide`, `tox`), the C ABI and the Python binding are described in the README.
// Supported API (see "API stability" above).
pub mod compat;
pub mod engine;
pub mod error;
pub mod io;
pub mod multilang;
pub mod params;
pub mod render;
pub mod result;
pub mod tessdata;

// Internals: public so that tools, tests and experiments can reach them, but not part of the supported
// API. They may change in any release.
#[doc(hidden)]
pub mod act;
#[doc(hidden)]
pub mod batch;
#[doc(hidden)]
pub mod beam;
#[doc(hidden)]
pub mod cli;
#[doc(hidden)]
pub mod cxxsort;
#[doc(hidden)]
pub mod decode;
#[doc(hidden)]
pub mod dict;
#[doc(hidden)]
pub mod forward;
#[doc(hidden)]
pub mod gemm;
#[doc(hidden)]
pub mod image;
#[doc(hidden)]
pub mod layout;
#[doc(hidden)]
pub mod memprof;
#[doc(hidden)]
pub mod model;
#[doc(hidden)]
pub mod netinput;
#[doc(hidden)]
pub mod osd;
#[doc(hidden)]
pub mod page;
#[doc(hidden)]
pub mod platform;
#[doc(hidden)]
pub mod preprocess;
#[doc(hidden)]
pub mod reader;
#[doc(hidden)]
pub mod trie;
#[doc(hidden)]
pub mod unichar;

mod gemm_neon;
mod simd;
mod tables;
#[cfg(test)]
pub mod testutil;

pub use engine::{Engine, LineOutput, LinePart, Options, Session};
pub use error::{Error, Result};
pub use image::ImageRef;
pub use netinput::{Pix, Rgb};
pub use page::api::PageOptions;
pub use preprocess::Gray;
