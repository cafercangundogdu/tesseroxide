// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/api/baseapi.cpp, src/api/lstmboxrenderer.cpp,
// src/api/wordstrboxrenderer.cpp
//   (C) Copyright 2006, Google Inc.
//   (C) Copyright 2019, Google Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! Box files: `GetBoxText` (baseapi.cpp), `GetLSTMBoxText` (lstmboxrenderer.cpp),
//! `GetWordStrBoxText` (wordstrboxrenderer.cpp). All traverse strictly left to right (`LTRResultIterator`);
//! the y axis is flipped bottom-up with the full image height (`image_height_` = [`Page::height`]).
use super::{Doc, PageInput, Renderer};
use crate::result::Page;
use crate::result::iter::{Level, ResultIter};
use std::fmt::Write as _;
use std::io::Write;

/// Tesseract `kTesseractReject`
const REJECT: char = '~';

/// `GetBoxText(page_number)`: per symbol "text left bottom right top page".
pub fn box_text(page: &Page, page_number: i32) -> String {
    let h = page.height;
    let mut s = String::new();
    let mut it = ResultIter::new_ltr(page);
    loop {
        if let Some(b) = it.bounding_box(Level::Symbol) {
            let t: String = it
                .utf8_text(Level::Symbol)
                .unwrap_or_default()
                .chars()
                .map(|c| if c == ' ' { REJECT } else { c })
                .collect();
            let _ = writeln!(
                s,
                "{t} {} {} {} {} {page_number}",
                b.left,
                h - b.bottom,
                b.right,
                h - b.top
            );
        }
        if !it.next(Level::Symbol) {
            break;
        }
    }
    s
}

fn add_box_to_lstm(
    right: i32,
    bottom: i32,
    top: i32,
    image_height: i32,
    page_num: i32,
    s: &mut String,
) {
    let _ = write!(
        s,
        " {} {} {} {page_num}",
        image_height - bottom,
        right + 5,
        image_height - top
    );
}

/// `GetLSTMBoxText(page_number)`: one line per symbol with the line box, word gap space,
/// end-of-line tab lines.
pub fn lstm_box_text(page: &Page, page_number: i32) -> String {
    let ih = page.height;
    let mut s = String::new();
    let mut first_word = true;
    let (mut left, mut top, mut right, mut bottom) = (0, 0, 0, 0);
    let mut it = ResultIter::new_ltr(page);
    while !it.empty(Level::Block) {
        if it.empty(Level::Symbol) {
            it.next(Level::Symbol);
            continue;
        }
        if !first_word {
            if !it.is_at_beginning_of(Level::TextLine) {
                if it.is_at_beginning_of(Level::Word) {
                    let _ = write!(s, "  {left}");
                    add_box_to_lstm(right, bottom, top, ih, page_number, &mut s);
                    s.push('\n');
                }
            } else {
                let _ = write!(s, "\t {left}");
                add_box_to_lstm(right, bottom, top, ih, page_number, &mut s);
                s.push('\n');
            }
        }
        first_word = false;
        if let Some(b) = it.bounding_box(Level::TextLine) {
            (left, top, right, bottom) = (b.left, b.top, b.right, b.bottom);
        }
        loop {
            s.push_str(&it.utf8_text(Level::Symbol).unwrap_or_default());
            it.next(Level::Symbol);
            if it.empty(Level::Block) || it.is_at_beginning_of(Level::Symbol) {
                break;
            }
        }
        let _ = write!(s, " {left}");
        add_box_to_lstm(right, bottom, top, ih, page_number, &mut s);
        s.push('\n');
    }
    if !first_word {
        let _ = write!(s, "\t {left}");
        add_box_to_lstm(right, bottom, top, ih, page_number, &mut s);
        s.push('\n');
    }
    s
}

/// `GetWordStrBoxText(page_number)`: per line "WordStr ... #text" and a tab line.
pub fn wordstr_box_text(page: &Page, page_number: i32) -> String {
    let ih = page.height;
    let mut s = String::new();
    let (mut left, mut top, mut right, mut bottom) = (0, 0, 0, 0);
    let mut first_line = true;
    let mut it = ResultIter::new_ltr(page);
    while !it.empty(Level::Block) {
        if it.empty(Level::Word) {
            it.next(Level::Word);
            continue;
        }
        if it.is_at_beginning_of(Level::TextLine) {
            if !first_line {
                let _ = write!(
                    s,
                    "\n\t {} {} {} {} {page_number}\n",
                    right + 1,
                    ih - bottom,
                    right + 5,
                    ih - top
                );
            } else {
                first_line = false;
            }
            if let Some(b) = it.bounding_box(Level::TextLine) {
                (left, top, right, bottom) = (b.left, b.top, b.right, b.bottom);
            }
            let _ = write!(
                s,
                "WordStr {left} {} {right} {} {page_number} #",
                ih - bottom,
                ih - top
            );
        }
        loop {
            s.push_str(&it.utf8_text(Level::Word).unwrap_or_default());
            s.push(' ');
            it.next(Level::Word);
            if it.empty(Level::Block) || it.is_at_beginning_of(Level::Word) {
                break;
            }
        }
    }
    if left != 0 && top != 0 && right != 0 && bottom != 0 {
        let _ = write!(
            s,
            "\n\t {} {} {} {} {page_number}\n",
            right + 1,
            ih - bottom,
            right + 5,
            ih - top
        );
    }
    s
}

macro_rules! box_renderer {
    ($(#[$m:meta])* $name:ident, $f:ident) => {
        $(#[$m])*
        pub struct $name<W: Write> {
            doc: Doc<W>,
        }
        impl<W: Write> $name<W> {
            pub fn new(out: W) -> Self { $name { doc: Doc::new(out) } }
            pub fn into_inner(self) -> W { self.doc.out }
        }
        impl<W: Write> Renderer for $name<W> {
            fn begin_document(&mut self, title: &str) -> std::io::Result<()> {
                self.doc.title = title.into();
                self.doc.imagenum = -1;
                Ok(())
            }
            fn add_page(&mut self, input: &PageInput) -> std::io::Result<()> {
                self.doc.imagenum += 1;
                let t = $f(input.page, self.doc.imagenum);
                self.doc.put(&t)
            }
            fn end_document(&mut self) -> std::io::Result<()> { self.doc.out.flush() }
        }
    };
}

box_renderer!(
    /// `TessBoxTextRenderer` (.box)
    BoxRenderer,
    box_text
);
box_renderer!(
    /// `TessLSTMBoxRenderer` (.box)
    LstmBoxRenderer,
    lstm_box_text
);
box_renderer!(
    /// `TessWordStrBoxRenderer` (.box)
    WordStrBoxRenderer,
    wordstr_box_text
);
