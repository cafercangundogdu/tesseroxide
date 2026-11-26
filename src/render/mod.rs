// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/api/renderer.cpp, src/api/baseapi.cpp
//   (C) Copyright 2011, Google Inc.
//   (C) Copyright 2006, Google Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! Output renderers: a bit-exact port of Tesseract's `TessResultRenderer` family (renderer.cpp,
//! hocrrenderer.cpp, altorenderer.cpp, pagerenderer.cpp, lstmboxrenderer.cpp,
//! wordstrboxrenderer.cpp, pdfrenderer.cpp and baseapi.cpp `GetUTF8Text`/`GetTSVText`/`GetBoxText`).
//!
//! Given the same [`Page`] result the outputs are **byte-for-byte identical** to Tesseract 5.5.4 (except
//! the timestamped PAGE XML `<Created>` and PDF `/CreationDate` — those can be pinned with
//! [`RenderOptions::timestamp`]). For the PAGE XML RTL line polygons (undefined in 5.5.3, fixed in 5.5.4) see `pagexml.rs`.
//!
//! Two usage forms:
//! - Single-page text functions (counterparts of Tesseract `TessBaseAPI::Get*Text`):
//!   [`utf8_text`], [`tsv_text`], [`hocr_text`], [`alto_text`], [`page_xml_text`], [`box_text`],
//!   [`lstm_box_text`], [`wordstr_box_text`].
//! - Document renderers (the [`Renderer`] trait: `begin_document` / `add_page` / `end_document`),
//!   manage title/end suffixes, page numbers and identifiers in multi-page documents like Tesseract:
//!   [`TextRenderer`], [`TsvRenderer`], [`HocrRenderer`], [`AltoRenderer`], [`PageXmlRenderer`],
//!   [`BoxRenderer`], [`LstmBoxRenderer`], [`WordStrBoxRenderer`], [`pdf::PdfRenderer`].
// The structure of the C/C++ source (indexed loops, do-while conditions) is deliberately preserved.
#![allow(
    clippy::needless_range_loop,
    clippy::nonminimal_bool,
    clippy::type_complexity
)]
use crate::result::Page;
use std::io::Write;

mod alto;
mod boxes;
pub mod fmt;
pub(crate) mod g4;
mod hocr;
pub(crate) mod jpegenc;
mod pagexml;
pub mod pdf;
mod text;
mod tsv;
pub mod zlib;

pub use alto::{AltoRenderer, alto_text};
pub use boxes::{
    BoxRenderer, LstmBoxRenderer, WordStrBoxRenderer, box_text, lstm_box_text, wordstr_box_text,
};
pub use hocr::{HocrRenderer, hocr_text};
/// JPEG encoder entry point for benchmarks (`examples/iobench.rs`)
#[cfg(feature = "dev-tools")]
#[doc(hidden)]
pub use jpegenc::encode_pix as bench_jpeg_encode;
pub use pagexml::{PageXmlRenderer, page_xml_text};
pub use text::{TextRenderer, utf8_text};
pub use tsv::{TsvRenderer, tsv_text};

/// Tesseract version string (`TessBaseAPI::Version()` / `TESSERACT_VERSION_STR`).
pub const TESSERACT_VERSION: &str = "5.5.4";

/// Tesseract parameters affecting the output (defaults are Tesseract's).
#[derive(Clone, Debug)]
pub struct RenderOptions {
    /// `preserve_interword_spaces` (interword space count is preserved in txt output)
    pub preserve_interword_spaces: bool,
    /// `page_separator` (txt: before the page from the second page on), default "\f"
    pub page_separator: String,
    /// `hocr_font_info` (font info in hOCR and TSV)
    pub hocr_font_info: bool,
    /// `hocr_char_boxes` (hOCR `ocrx_cinfo` character boxes)
    pub hocr_char_boxes: bool,
    /// `lstm_choice_mode` (0: none, 1: time step, 2: CTC choices)
    pub lstm_choice_mode: i32,
    /// `lstm_rating_coefficient` (default 5)
    pub lstm_rating_coefficient: f64,
    /// `page_xml_polygon` (default true)
    pub page_xml_polygon: bool,
    /// `page_xml_level` (0: line, 1: word)
    pub page_xml_level: i32,
    /// `textonly_pdf`
    pub textonly_pdf: bool,
    /// `jpg_quality` (JPEG re-encoding quality in PDF, default 85)
    pub jpg_quality: i32,
    /// Timestamp pinning (test/reproducibility): for PAGE XML `<Created>`
    /// "%Y-%m-%dT%H:%M:%S" (UTC), for PDF `/CreationDate` the Leptonica `l_getFormattedDate` format.
    /// `None` means the current time.
    pub timestamp: Option<Timestamp>,
}

impl RenderOptions {
    /// From Tesseract parameters (`-c var=val`, config files; see [`crate::params::Params`]).
    pub fn from_params(p: &crate::params::Params) -> RenderOptions {
        RenderOptions {
            preserve_interword_spaces: p.bool("preserve_interword_spaces"),
            page_separator: p.str("page_separator").to_string(),
            hocr_font_info: p.bool("hocr_font_info"),
            hocr_char_boxes: p.bool("hocr_char_boxes"),
            lstm_choice_mode: p.int("lstm_choice_mode"),
            lstm_rating_coefficient: p.double("lstm_rating_coefficient"),
            page_xml_polygon: p.bool("page_xml_polygon"),
            page_xml_level: p.int("page_xml_level"),
            textonly_pdf: p.bool("textonly_pdf"),
            jpg_quality: p.int("jpg_quality"),
            timestamp: None,
        }
    }
}

/// Fixed timestamps (see [`RenderOptions::timestamp`]).
#[derive(Clone, Debug, Default)]
pub struct Timestamp {
    /// PAGE XML `<Created>`/`<LastChange>` text, e.g. "2026-09-29T14:39:14"
    pub page_xml: String,
    /// Text inside PDF `/CreationDate (D:...)`, e.g. "20260929173914+03'00'"
    pub pdf: String,
}

impl Default for RenderOptions {
    fn default() -> Self {
        RenderOptions {
            preserve_interword_spaces: false,
            page_separator: "\u{c}".into(),
            hocr_font_info: false,
            hocr_char_boxes: false,
            lstm_choice_mode: 0,
            lstm_rating_coefficient: 5.0,
            page_xml_polygon: true,
            page_xml_level: 0,
            textonly_pdf: false,
            jpg_quality: 85,
            timestamp: None,
        }
    }
}

/// The input given to an output renderer for one page.
#[derive(Clone, Copy)]
pub struct PageInput<'a> {
    /// recognition result
    pub page: &'a Page,
    /// input file name (`SetInputName`; in hOCR/ALTO/PAGE headers, in the JPEG pass for PDF)
    pub input_name: Option<&'a str>,
    /// page image for PDF (`GetInputImage`); other renderers do not use it
    pub image: Option<&'a pdf::PdfImage>,
}

impl<'a> PageInput<'a> {
    pub fn new(page: &'a Page) -> Self {
        PageInput {
            page,
            input_name: None,
            image: None,
        }
    }
}

/// Tesseract `TessResultRenderer`: document begin, page add, document end.
pub trait Renderer {
    /// `BeginDocument(title)`
    fn begin_document(&mut self, title: &str) -> std::io::Result<()>;
    /// `AddImage(api)`: adds one page (the page number is counted inside the renderer, 0-based).
    fn add_page(&mut self, input: &PageInput) -> std::io::Result<()>;
    /// `EndDocument()`
    fn end_document(&mut self) -> std::io::Result<()>;
}

/// Runs multiple renderers in sequence (Tesseract's `insert` chain).
#[derive(Default)]
pub struct RendererChain<'r> {
    pub renderers: Vec<Box<dyn Renderer + 'r>>,
}

impl<'r> RendererChain<'r> {
    pub fn push(&mut self, r: impl Renderer + 'r) {
        self.renderers.push(Box::new(r));
    }
}

impl Renderer for RendererChain<'_> {
    fn begin_document(&mut self, title: &str) -> std::io::Result<()> {
        self.renderers
            .iter_mut()
            .try_for_each(|r| r.begin_document(title))
    }
    fn add_page(&mut self, input: &PageInput) -> std::io::Result<()> {
        self.renderers
            .iter_mut()
            .try_for_each(|r| r.add_page(input))
    }
    fn end_document(&mut self) -> std::io::Result<()> {
        self.renderers.iter_mut().try_for_each(|r| r.end_document())
    }
}

/// Output format (Tesseract CLI config names: txt, tsv, hocr, alto, page, pdf, makebox, lstmbox,
/// wordstrbox).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    Txt,
    Tsv,
    Hocr,
    Alto,
    PageXml,
    Pdf,
    Box,
    LstmBox,
    WordStrBox,
}

impl Format {
    /// File extension (`outputbase.<ext>`).
    pub fn extension(self) -> &'static str {
        match self {
            Format::Txt => "txt",
            Format::Tsv => "tsv",
            Format::Hocr => "hocr",
            Format::Alto => "xml",
            Format::PageXml => "page.xml",
            Format::Pdf => "pdf",
            Format::Box | Format::LstmBox | Format::WordStrBox => "box",
        }
    }
}

/// Renderer for the given format (`datadir`: `pdf.ttf` lookup for PDF).
pub fn renderer<'w, W: Write + 'w>(
    fmt: Format,
    out: W,
    opts: &RenderOptions,
    datadir: Option<&std::path::Path>,
) -> Box<dyn Renderer + 'w> {
    let o = opts.clone();
    match fmt {
        Format::Txt => Box::new(TextRenderer::new(out, o)),
        Format::Tsv => Box::new(TsvRenderer::new(out)),
        Format::Hocr => Box::new(HocrRenderer::new(out, o)),
        Format::Alto => Box::new(AltoRenderer::new(out)),
        Format::PageXml => Box::new(PageXmlRenderer::new(out, o)),
        Format::Pdf => Box::new(pdf::PdfRenderer::new(out, o, datadir)),
        Format::Box => Box::new(BoxRenderer::new(out)),
        Format::LstmBox => Box::new(LstmBoxRenderer::new(out)),
        Format::WordStrBox => Box::new(WordStrBoxRenderer::new(out)),
    }
}

/// Renders the whole document in a single format (`BeginDocument` + `AddImage`* + `EndDocument`).
pub fn render_document(
    fmt: Format,
    pages: &[PageInput],
    title: &str,
    opts: &RenderOptions,
    datadir: Option<&std::path::Path>,
) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    {
        let mut r = renderer(fmt, &mut buf, opts, datadir);
        r.begin_document(title)?;
        for p in pages {
            r.add_page(p)?;
        }
        r.end_document()?;
    }
    Ok(buf)
}

/// API text of a single page (`GetUTF8Text`, `GetTSVText(n)`, `GetHOCRText(n)`, `GetAltoText(n)`,
/// `GetPAGEText(n)`, `GetBoxText(n)`, `GetLSTMBoxText(n)`, `GetWordStrBoxText(n)`); `None` for PDF.
pub fn page_text(
    fmt: Format,
    input: &PageInput,
    page_number: i32,
    opts: &RenderOptions,
) -> Option<String> {
    let p = input.page;
    Some(match fmt {
        Format::Txt => utf8_text(p, opts),
        Format::Tsv => tsv_text(p, page_number),
        Format::Hocr => hocr_text(p, page_number, input.input_name, opts),
        Format::Alto => alto_text(p, page_number),
        Format::PageXml => page_xml_text(p, page_number, input.input_name, opts),
        Format::Box => box_text(p, page_number),
        Format::LstmBox => lstm_box_text(p, page_number),
        Format::WordStrBox => wordstr_box_text(p, page_number),
        Format::Pdf => return None,
    })
}

/// Shared document state: output stream and page counter (`imagenum`).
pub(crate) struct Doc<W: Write> {
    pub out: W,
    pub imagenum: i32,
    pub title: String,
}

impl<W: Write> Doc<W> {
    pub fn new(out: W) -> Self {
        Doc {
            out,
            imagenum: -1,
            title: String::new(),
        }
    }
    pub fn put(&mut self, s: &str) -> std::io::Result<()> {
        self.out.write_all(s.as_bytes())
    }
}

/// Tesseract `HOcrEscape`: `< > & " '` escapes.
pub fn hocr_escape(s: &str) -> String {
    let mut r = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => r.push_str("&lt;"),
            '>' => r.push_str("&gt;"),
            '&' => r.push_str("&amp;"),
            '"' => r.push_str("&quot;"),
            '\'' => r.push_str("&#39;"),
            _ => r.push(c),
        }
    }
    r
}

#[cfg(test)]
mod tests;
