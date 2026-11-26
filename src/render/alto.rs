// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/api/altorenderer.cpp
//   (C) Copyright 2018
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! ALTO XML (v3): `TessBaseAPI::GetAltoText` + `TessAltoRenderer` (altorenderer.cpp).
use super::{Doc, PageInput, Renderer, TESSERACT_VERSION, hocr_escape};
use crate::result::Page;
use crate::result::iter::{Level, ResultIter};
use std::fmt::Write as _;
use std::io::Write;

/// `AddBoxToAlto`
fn add_box(it: &ResultIter, level: Level, s: &mut String) {
    let b = it.bounding_box(level).unwrap_or_default();
    let _ = write!(
        s,
        " HPOS=\"{}\" VPOS=\"{}\" WIDTH=\"{}\" HEIGHT=\"{}\"",
        b.left,
        b.top,
        b.width(),
        b.height()
    );
    if level == Level::Word {
        let wc = it.confidence(Level::Word) as i32;
        // 5.5.4 (#4616): `std::fixed << std::setprecision(2) << wc / 100.0f` (was `"0." << wc`)
        let _ = write!(s, " WC=\"{:.2}\"", f64::from(wc as f32 / 100.0f32));
    } else {
        s.push('>');
    }
}

/// `GetID`: on the first page only the counter, on later ones the page number too.
fn id(prefix: &str, page_number: i32, counter: i32) -> String {
    if page_number == 0 {
        format!("{prefix}_{counter}")
    } else {
        format!("{prefix}_{page_number}_{counter}")
    }
}

/// `GetAltoText(page_number)` (0-based).
pub fn alto_text(page: &Page, page_number: i32) -> String {
    let (mut lcnt, mut tcnt, mut bcnt, mut wcnt) = (0, 0, 0, 0);
    let r = page.rect();
    let mut s = String::new();
    let _ = write!(
        s,
        "\t\t<Page WIDTH=\"{w}\" HEIGHT=\"{h}\" PHYSICAL_IMG_NR=\"{page_number}\" ID=\"page_{page_number}\">\n\t\t\t<PrintSpace HPOS=\"0\" VPOS=\"0\" WIDTH=\"{w}\" HEIGHT=\"{h}\">\n",
        w = r.width(),
        h = r.height()
    );
    let mut it = ResultIter::new(page);
    while !it.empty(Level::Block) {
        if it.empty(Level::Word) {
            it.next(Level::Word);
            continue;
        }
        let kind = it.block_kind();
        if kind.is_image() {
            let _ = write!(
                s,
                "\t\t\t\t<Illustration ID=\"{}\"",
                id("cblock", page_number, bcnt)
            );
            bcnt += 1;
            add_box(&it, Level::Block, &mut s);
            s.push_str("</Illustration>\n");
            it.next(Level::Block);
            continue;
        }
        if kind.is_line() {
            let _ = write!(
                s,
                "\t\t\t\t<GraphicalElement ID=\"{}\"",
                id("cblock", page_number, bcnt)
            );
            bcnt += 1;
            add_box(&it, Level::Block, &mut s);
            s.push_str("</GraphicalElement >\n");
            it.next(Level::Block);
            continue;
        }
        if it.is_at_beginning_of(Level::Block) {
            let _ = write!(
                s,
                "\t\t\t\t<ComposedBlock ID=\"{}\"",
                id("cblock", page_number, bcnt)
            );
            add_box(&it, Level::Block, &mut s);
            s.push('\n');
        }
        if it.is_at_beginning_of(Level::Para) {
            let _ = write!(
                s,
                "\t\t\t\t\t<TextBlock ID=\"{}\"",
                id("block", page_number, tcnt)
            );
            add_box(&it, Level::Para, &mut s);
            s.push('\n');
        }
        if it.is_at_beginning_of(Level::TextLine) {
            let _ = write!(
                s,
                "\t\t\t\t\t\t<TextLine ID=\"{}\"",
                id("line", page_number, lcnt)
            );
            add_box(&it, Level::TextLine, &mut s);
            s.push('\n');
        }
        let _ = write!(
            s,
            "\t\t\t\t\t\t\t<String ID=\"{}\"",
            id("string", page_number, wcnt)
        );
        add_box(&it, Level::Word, &mut s);
        s.push_str(" CONTENT=\"");
        let last_word_in_line = it.is_at_final_element(Level::TextLine, Level::Word);
        let last_word_in_tblock = it.is_at_final_element(Level::Para, Level::Word);
        let last_word_in_cblock = it.is_at_final_element(Level::Block, Level::Word);
        let wb = it.bounding_box(Level::Word).unwrap_or_default();
        loop {
            if let Some(gr) = it.utf8_text(Level::Symbol).filter(|g| !g.is_empty()) {
                s.push_str(&hocr_escape(&gr));
            }
            it.next(Level::Symbol);
            if it.empty(Level::Block) || it.is_at_beginning_of(Level::Word) {
                break;
            }
        }
        s.push_str("\"/>");
        wcnt += 1;
        if last_word_in_line {
            s.push_str("\n\t\t\t\t\t\t</TextLine>\n");
            lcnt += 1;
        } else {
            let hpos = wb.right;
            let vpos = wb.top;
            // C++: if BoundingBox fails the previous values remain.
            let nb = it.bounding_box(Level::Word).unwrap_or(wb);
            let _ = writeln!(
                s,
                "<SP WIDTH=\"{}\" VPOS=\"{vpos}\" HPOS=\"{hpos}\"/>",
                nb.left - hpos
            );
        }
        if last_word_in_tblock {
            s.push_str("\t\t\t\t\t</TextBlock>\n");
            tcnt += 1;
        }
        if last_word_in_cblock {
            s.push_str("\t\t\t\t</ComposedBlock>\n");
            bcnt += 1;
        }
    }
    s.push_str("\t\t\t</PrintSpace>\n\t\t</Page>\n");
    s
}

/// `TessAltoRenderer` (.xml).
pub struct AltoRenderer<W: Write> {
    doc: Doc<W>,
    begin_document: bool,
}

impl<W: Write> AltoRenderer<W> {
    pub fn new(out: W) -> Self {
        AltoRenderer {
            doc: Doc::new(out),
            begin_document: false,
        }
    }
    pub fn into_inner(self) -> W {
        self.doc.out
    }
}

impl<W: Write> Renderer for AltoRenderer<W> {
    fn begin_document(&mut self, title: &str) -> std::io::Result<()> {
        self.doc.title = title.into();
        self.doc.imagenum = -1;
        self.begin_document = true;
        Ok(())
    }
    fn add_page(&mut self, input: &PageInput) -> std::io::Result<()> {
        self.doc.imagenum += 1;
        if self.begin_document {
            let mut s = String::from(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<alto xmlns=\"http://www.loc.gov/standards/alto/ns-v3#\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:schemaLocation=\"http://www.loc.gov/standards/alto/ns-v3# http://www.loc.gov/alto/v3/alto-3-0.xsd\">\n\t<Description>\n\t\t<MeasurementUnit>pixel</MeasurementUnit>\n\t\t<sourceImageInformation>\n\t\t\t<fileName>",
            );
            s.push_str(&hocr_escape(input.input_name.unwrap_or(""))); // 5.5.4 (#4652): escaped
            let _ = write!(
                s,
                "</fileName>\n\t\t</sourceImageInformation>\n\t\t<OCRProcessing ID=\"OCR_0\">\n\t\t\t<ocrProcessingStep>\n\t\t\t\t<processingSoftware>\n\t\t\t\t\t<softwareName>Tesseract</softwareName>\n\t\t\t\t\t<softwareVersion>{TESSERACT_VERSION}</softwareVersion>\n\t\t\t\t</processingSoftware>\n\t\t\t</ocrProcessingStep>\n\t\t</OCRProcessing>\n\t</Description>\n\t<Layout>\n"
            );
            self.doc.put(&s)?;
            self.begin_document = false;
        }
        let t = alto_text(input.page, self.doc.imagenum);
        self.doc.put(&t)
    }
    fn end_document(&mut self) -> std::io::Result<()> {
        self.doc.put("\t</Layout>\n</alto>\n")?;
        self.doc.out.flush()
    }
}
