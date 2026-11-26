// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/api/baseapi.cpp, src/api/renderer.cpp
//   (C) Copyright 2006, Google Inc.
//   (C) Copyright 2011, Google Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! TSV: `TessBaseAPI::GetTSVText` + `TessTsvRenderer`.
use super::fmt::f6;
use super::{Doc, PageInput, Renderer};
use crate::result::iter::{Level, ResultIter};
use crate::result::{BBox, Page};
use std::fmt::Write as _;
use std::io::Write;

/// TSV header line (`BeginDocumentHandler`).
pub const TSV_HEADER: &str = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n";

fn row(s: &mut String, level: i32, ids: [i32; 5], b: BBox) {
    let _ = write!(
        s,
        "{level}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        ids[0],
        ids[1],
        ids[2],
        ids[3],
        ids[4],
        b.left,
        b.top,
        b.width(),
        b.height()
    );
}

/// `GetTSVText(page_number)`: `page_number` is 0-based (1-based in the output).
pub fn tsv_text(page: &Page, page_number: i32) -> String {
    let page_num = page_number + 1;
    let (mut block_num, mut par_num, mut line_num, mut word_num) = (0, 0, 0, 0);
    let mut s = String::new();
    let r = page.rect();
    let _ = writeln!(
        s,
        "1\t{page_num}\t0\t0\t0\t0\t{}\t{}\t{}\t{}\t-1\t",
        r.left,
        r.top,
        r.width(),
        r.height()
    );
    let mut it = ResultIter::new(page);
    let bb = |it: &ResultIter, l| it.bounding_box(l).unwrap_or_default();
    while !it.empty(Level::Block) {
        if it.empty(Level::Word) {
            it.next(Level::Word);
            continue;
        }
        if it.is_at_beginning_of(Level::Block) {
            block_num += 1;
            par_num = 0;
            line_num = 0;
            word_num = 0;
            row(
                &mut s,
                2,
                [page_num, block_num, par_num, line_num, word_num],
                bb(&it, Level::Block),
            );
            s.push_str("\t-1\t\n");
        }
        if it.is_at_beginning_of(Level::Para) {
            par_num += 1;
            line_num = 0;
            word_num = 0;
            row(
                &mut s,
                3,
                [page_num, block_num, par_num, line_num, word_num],
                bb(&it, Level::Para),
            );
            s.push_str("\t-1\t\n");
        }
        if it.is_at_beginning_of(Level::TextLine) {
            line_num += 1;
            word_num = 0;
            row(
                &mut s,
                4,
                [page_num, block_num, par_num, line_num, word_num],
                bb(&it, Level::TextLine),
            );
            s.push_str("\t-1\t\n");
        }
        word_num += 1;
        row(
            &mut s,
            5,
            [page_num, block_num, par_num, line_num, word_num],
            bb(&it, Level::Word),
        );
        s.push('\t');
        s.push_str(&f6(it.confidence(Level::Word) as f64));
        s.push('\t');
        loop {
            s.push_str(&it.utf8_text(Level::Symbol).unwrap_or_default());
            it.next(Level::Symbol);
            if it.empty(Level::Block) || it.is_at_beginning_of(Level::Word) {
                break;
            }
        }
        s.push('\n');
    }
    s
}

/// `TessTsvRenderer` (.tsv). (`font_info` does not change the output in Tesseract 5.5.4.)
pub struct TsvRenderer<W: Write> {
    doc: Doc<W>,
}

impl<W: Write> TsvRenderer<W> {
    pub fn new(out: W) -> Self {
        TsvRenderer { doc: Doc::new(out) }
    }
    pub fn into_inner(self) -> W {
        self.doc.out
    }
}

impl<W: Write> Renderer for TsvRenderer<W> {
    fn begin_document(&mut self, title: &str) -> std::io::Result<()> {
        self.doc.title = title.into();
        self.doc.imagenum = -1;
        self.doc.put(TSV_HEADER)
    }
    fn add_page(&mut self, input: &PageInput) -> std::io::Result<()> {
        self.doc.imagenum += 1;
        let t = tsv_text(input.page, self.doc.imagenum);
        self.doc.put(&t)
    }
    fn end_document(&mut self) -> std::io::Result<()> {
        self.doc.out.flush()
    }
}
