// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/api/baseapi.cpp, src/api/renderer.cpp
//   (C) Copyright 2006, Google Inc.
//   (C) Copyright 2011, Google Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! Plain text: `TessBaseAPI::GetUTF8Text` + `TessTextRenderer`.
use super::{Doc, PageInput, RenderOptions, Renderer};
use crate::result::Page;
use crate::result::iter::{Level, ResultIter};
use std::io::Write;

/// `GetUTF8Text()`: text in paragraph-by-paragraph reading order (image/line blocks skipped).
pub fn utf8_text(page: &Page, opts: &RenderOptions) -> String {
    let mut text = String::new();
    let mut it = ResultIter::new(page);
    it.set_preserve_interword_spaces(opts.preserve_interword_spaces);
    loop {
        if !it.empty(Level::Para) {
            let k = it.block_kind();
            if !(k.is_image() || k.is_line() || k == crate::result::BlockKind::Noise) {
                text.push_str(&it.utf8_text(Level::Para).unwrap_or_default());
            }
        }
        if !it.next(Level::Para) {
            break;
        }
    }
    text
}

/// `TessTextRenderer` (.txt): `page_separator` between pages.
pub struct TextRenderer<W: Write> {
    doc: Doc<W>,
    opts: RenderOptions,
}

impl<W: Write> TextRenderer<W> {
    pub fn new(out: W, opts: RenderOptions) -> Self {
        TextRenderer {
            doc: Doc::new(out),
            opts,
        }
    }
    pub fn into_inner(self) -> W {
        self.doc.out
    }
}

impl<W: Write> Renderer for TextRenderer<W> {
    fn begin_document(&mut self, title: &str) -> std::io::Result<()> {
        self.doc.title = title.into();
        self.doc.imagenum = -1;
        Ok(())
    }
    fn add_page(&mut self, input: &PageInput) -> std::io::Result<()> {
        self.doc.imagenum += 1;
        let t = utf8_text(input.page, &self.opts);
        if !self.opts.page_separator.is_empty() && self.doc.imagenum > 0 {
            let sep = self.opts.page_separator.clone();
            self.doc.put(&sep)?;
        }
        self.doc.put(&t)
    }
    fn end_document(&mut self) -> std::io::Result<()> {
        self.doc.out.flush()
    }
}
