// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/api/hocrrenderer.cpp
//   (C) Copyright 2006, Google Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! hOCR: `TessBaseAPI::GetHOCRText` + `TessHOcrRenderer` (hocrrenderer.cpp).
use super::fmt::{fma64, g};
use super::{Doc, PageInput, RenderOptions, Renderer, TESSERACT_VERSION, hocr_escape};
use crate::result::iter::{Level, ResultIter, StrongDirection};
use crate::result::{BlockKind, Orientation, Page};
use std::fmt::Write as _;
use std::io::Write;

/// `<< double` (precision 8)
fn d8(x: f64) -> String {
    g(x, 8)
}

/// `AddBaselineCoordsTohOCR`
fn add_baseline(it: &ResultIter, level: Level, s: &mut String) {
    let (o, ..) = it.orientation();
    if o != Orientation::PageUp {
        let _ = write!(s, "; textangle {}", 360 - o as i32 * 90);
        return;
    }
    let b = it.bounding_box(level).unwrap_or_default();
    let Some([mut x1, mut y1, mut x2, mut y2]) = it.baseline(level) else {
        return;
    };
    x1 -= b.left;
    x2 -= b.left;
    y1 -= b.bottom;
    y2 -= b.bottom;
    if x1 == x2 {
        return;
    }
    let p1 = (y2 - y1) as f64 / (x2 - x1) as f64;
    let p0 = fma64(-p1, x1 as f64, y1 as f64);
    let _ = write!(
        s,
        "; baseline {} {}",
        d8((p1 * 1000.0).round() / 1000.0),
        d8((p0 * 1000.0).round() / 1000.0)
    );
}

/// `AddBoxTohOCR`
fn add_box(it: &ResultIter, level: Level, s: &mut String) {
    let b = it.bounding_box(level).unwrap_or_default();
    let _ = write!(
        s,
        " title=\"bbox {} {} {} {}",
        b.left, b.top, b.right, b.bottom
    );
    if level == Level::TextLine {
        add_baseline(it, level, s);
        let (rh, de, asc) = it.row_attributes().unwrap_or_default();
        let _ = write!(
            s,
            "; x_size {}; x_descenders {}; x_ascenders {}",
            d8(rh as f64),
            d8(-de as f64),
            d8(asc as f64)
        );
    }
    s.push_str("\">");
}

/// `100 - lstm_rating_coefficient * score` (computed in double and assigned to float), clamped to [0, 100].
fn choice_conf(opts: &RenderOptions, v: f32) -> f32 {
    (fma64(-opts.lstm_rating_coefficient, v as f64, 100.0) as f32).clamp(0.0, 100.0)
}

/// `ChoiceIterator` (LSTM branch): (choices, timesteps) — with `filterSpaces` applied.
fn choice_iterator<'a>(
    it: &ResultIter<'a>,
) -> (
    Option<Vec<(&'a str, f32)>>,
    Option<&'a [Vec<(String, f32)>]>,
) {
    let Some(w) = it.word() else {
        return (None, None);
    };
    let bi = it.symbol_index();
    let mut blanks = it.blanks_before_word();
    let mut choices = None;
    if !w.lstm_choices.is_empty() {
        if w.lstm_choices[0].first().is_some_and(|c| c.0 != " ") {
            blanks = 0;
        }
        let index = bi as i64 + blanks as i64;
        if index >= 0 && (index as usize) < w.lstm_choices.len() {
            choices = Some(
                w.lstm_choices[index as usize]
                    .iter()
                    .filter(|c| c.0 != " ")
                    .map(|c| (c.0.as_str(), c.1))
                    .collect(),
            );
        }
    }
    let off = bi as i64 + blanks as i64;
    let ts = if off >= 0 && (off as usize) < w.lstm_timesteps.len() {
        Some(w.lstm_timesteps[off as usize].as_slice())
    } else {
        None
    };
    (choices, ts)
}

/// `GetHOCRText(page_number)`: `page_number` is 0-based (1-based in the ids).
pub fn hocr_text(
    page: &Page,
    page_number: i32,
    input_name: Option<&str>,
    opts: &RenderOptions,
) -> String {
    let (mut lcnt, mut bcnt, mut pcnt, mut wcnt, mut scnt, mut tcnt, mut ccnt) =
        (1, 1, 1, 1, 1, 1, 1);
    let page_id = page_number + 1;
    let mut para_is_ltr = true;
    let mut paragraph_lang: Option<&str> = None;
    let font_info = opts.hocr_font_info;
    let hocr_boxes = opts.hocr_char_boxes;
    let mut s = String::new();
    let r = page.rect();
    let _ = write!(
        s,
        "  <div class='ocr_page' id='page_{page_id}' title='image \""
    );
    match input_name {
        Some(n) if !n.is_empty() => s.push_str(&hocr_escape(n)),
        _ => s.push_str("unknown"),
    }
    let _ = writeln!(
        s,
        "\"; bbox {} {} {} {}; ppageno {page_number}; scan_res {} {}'>",
        r.left,
        r.top,
        r.width(),
        r.height(),
        page.dpi,
        page.dpi
    );
    let mut it = ResultIter::new(page);
    // Local variables uninitialized inside the loop in C++: keeps the values from the previous iteration.
    let (mut left, mut top, mut right, mut bottom) = (0, 0, 0, 0);
    while !it.empty(Level::Block) {
        let kind = it.block_kind();
        if kind.is_image() || kind.is_line() {
            if let Some(b) = it.bounding_box(Level::TextLine) {
                (left, top, right, bottom) = (b.left, b.top, b.right, b.bottom);
            }
            let cls = if kind.is_image() {
                "ocr_photo"
            } else {
                "ocr_separator"
            };
            let _ = writeln!(
                s,
                "   <div class='{cls}' id='block_{page_id}_{bcnt}' title=\"bbox {left} {top} {right} {bottom}\"></div>"
            );
            bcnt += 1;
            it.next(Level::Block);
            continue;
        }
        if it.empty(Level::Word) {
            it.next(Level::Word);
            continue;
        }
        if it.is_at_beginning_of(Level::Block) {
            para_is_ltr = true;
            let _ = write!(s, "   <div class='ocr_carea' id='block_{page_id}_{bcnt}'");
            add_box(&it, Level::Block, &mut s);
        }
        if it.is_at_beginning_of(Level::Para) {
            s.push_str("\n    <p class='ocr_par'");
            para_is_ltr = it.paragraph_is_ltr();
            if !para_is_ltr {
                s.push_str(" dir='rtl'");
            }
            let _ = write!(s, " id='par_{page_id}_{pcnt}'");
            paragraph_lang = it.word_recognition_language();
            if let Some(l) = paragraph_lang {
                let _ = write!(s, " lang='{l}'");
            }
            add_box(&it, Level::Para, &mut s);
        }
        if it.is_at_beginning_of(Level::TextLine) {
            s.push_str("\n     <span class='");
            s.push_str(match kind {
                BlockKind::HeadingText => "ocr_header",
                BlockKind::PullOutText => "ocr_textfloat",
                BlockKind::Caption => "ocr_caption",
                _ => "ocr_line",
            });
            let _ = write!(s, "' id='line_{page_id}_{lcnt}'");
            add_box(&it, Level::TextLine, &mut s);
        }
        let lstm_choice_mode = opts.lstm_choice_mode;
        let (ctc_map, raw_timesteps) = if lstm_choice_mode != 0 {
            (it.lstm_symbol_choices(), it.lstm_timesteps())
        } else {
            (None, None)
        };
        let _ = write!(
            s,
            "\n      <span class='ocrx_word' id='word_{page_id}_{wcnt}'"
        );
        if let Some(b) = it.bounding_box(Level::Word) {
            (left, top, right, bottom) = (b.left, b.top, b.right, b.bottom);
        }
        let font = it.word_font_attributes();
        let _ = write!(
            s,
            " title='bbox {left} {top} {right} {bottom}; x_wconf {}",
            it.confidence(Level::Word) as i32
        );
        if font_info {
            if let Some(n) = font.name {
                let _ = write!(s, "; x_font {}", hocr_escape(n));
            }
            let _ = write!(s, "; x_fsize {}", font.pointsize);
        }
        s.push('\'');
        let lang = it.word_recognition_language();
        if let Some(l) = lang
            && paragraph_lang != Some(l)
        {
            let _ = write!(s, " lang='{l}'");
        }
        match it.word_direction() {
            StrongDirection::LeftToRight if !para_is_ltr => s.push_str(" dir='ltr'"),
            StrongDirection::RightToLeft if para_is_ltr => s.push_str(" dir='rtl'"),
            _ => {}
        }
        s.push('>');
        let last_word_in_line = it.is_at_final_element(Level::TextLine, Level::Word);
        let last_word_in_para = it.is_at_final_element(Level::Para, Level::Word);
        let last_word_in_block = it.is_at_final_element(Level::Block, Level::Word);
        if font.bold {
            s.push_str("<strong>");
        }
        if font.italic {
            s.push_str("<em>");
        }
        loop {
            let grapheme = it.utf8_text(Level::Symbol);
            if let Some(gr) = grapheme.filter(|g| !g.is_empty()) {
                if hocr_boxes {
                    if let Some(b) = it.bounding_box(Level::Symbol) {
                        (left, top, right, bottom) = (b.left, b.top, b.right, b.bottom);
                    }
                    let _ = write!(
                        s,
                        "\n       <span class='ocrx_cinfo' title='x_bboxes {left} {top} {right} {bottom}; x_conf {}'>",
                        d8(it.confidence(Level::Symbol) as f64)
                    );
                }
                s.push_str(&hocr_escape(&gr));
                if hocr_boxes {
                    s.push_str("</span>");
                    let (choices, ts) = choice_iterator(&it);
                    if let (1, Some(ts)) = (lstm_choice_mode, ts) {
                        let _ = write!(
                            s,
                            "\n        <span class='ocr_symbol' id='symbol_{page_id}_{wcnt}_{scnt}'>"
                        );
                        for timestep in ts {
                            let _ = write!(
                                s,
                                "\n         <span class='ocrx_cinfo' id='timestep{page_id}_{wcnt}_{tcnt}'>"
                            );
                            for (t, v) in timestep {
                                let _ = write!(
                                    s,
                                    "\n          <span class='ocrx_cinfo' id='choice_{page_id}_{wcnt}_{ccnt}' title='x_confs {}'>{}</span>",
                                    (v * 100.0) as i32,
                                    hocr_escape(t)
                                );
                                ccnt += 1;
                            }
                            s.push_str("</span>");
                            tcnt += 1;
                        }
                        s.push_str("\n        </span>");
                        scnt += 1;
                    } else if lstm_choice_mode == 2 {
                        let _ = write!(
                            s,
                            "\n        <span class='ocrx_cinfo' id='lstm_choices_{page_id}_{wcnt}_{tcnt}'>"
                        );
                        if let Some(ch) = choices.filter(|c| !c.is_empty()) {
                            for (t, v) in ch {
                                let conf = choice_conf(opts, v);
                                let _ = write!(
                                    s,
                                    "\n         <span class='ocrx_cinfo' id='choice_{page_id}_{wcnt}_{ccnt}' title='x_confs {}'>{}</span>",
                                    d8(conf as f64),
                                    hocr_escape(t)
                                );
                                ccnt += 1;
                            }
                        }
                        s.push_str("\n        </span>");
                        tcnt += 1;
                    }
                }
            }
            it.next(Level::Symbol);
            if it.empty(Level::Block) || it.is_at_beginning_of(Level::Word) {
                break;
            }
        }
        if font.italic {
            s.push_str("</em>");
        }
        if font.bold {
            s.push_str("</strong>");
        }
        if lstm_choice_mode == 1 && !hocr_boxes {
            if let Some(raw) = raw_timesteps {
                for symbol in raw {
                    let _ = write!(
                        s,
                        "\n       <span class='ocr_symbol' id='symbol_{page_id}_{wcnt}_{scnt}'>"
                    );
                    for timestep in symbol {
                        let _ = write!(
                            s,
                            "\n        <span class='ocrx_cinfo' id='timestep{page_id}_{wcnt}_{tcnt}'>"
                        );
                        for (t, v) in timestep {
                            let _ = write!(
                                s,
                                "\n         <span class='ocrx_cinfo' id='choice_{page_id}_{wcnt}_{ccnt}' title='x_confs {}'>{}</span>",
                                (v * 100.0) as i32,
                                hocr_escape(t)
                            );
                            ccnt += 1;
                        }
                        s.push_str("</span>");
                        tcnt += 1;
                    }
                    s.push_str("</span>");
                    scnt += 1;
                }
            }
        } else if lstm_choice_mode == 2
            && !hocr_boxes
            && let Some(ctc) = ctc_map
        {
            for timestep in ctc {
                if !timestep.is_empty() {
                    let _ = write!(
                        s,
                        "\n       <span class='ocrx_cinfo' id='lstm_choices_{page_id}_{wcnt}_{tcnt}'>"
                    );
                    for (t, v) in timestep {
                        let conf = choice_conf(opts, *v);
                        let _ = write!(
                            s,
                            "\n        <span class='ocrx_cinfo' id='choice_{page_id}_{wcnt}_{ccnt}' title='x_confs {}'>{}</span>",
                            d8(conf as f64),
                            hocr_escape(t)
                        );
                        ccnt += 1;
                    }
                    s.push_str("</span>");
                    tcnt += 1;
                }
            }
        }
        if hocr_boxes || lstm_choice_mode > 0 {
            s.push_str("\n      ");
        }
        s.push_str("</span>");
        tcnt = 1;
        ccnt = 1;
        wcnt += 1;
        if last_word_in_line {
            s.push_str("\n     </span>");
            lcnt += 1;
        }
        if last_word_in_para {
            s.push_str("\n    </p>\n");
            pcnt += 1;
            para_is_ltr = true;
        }
        if last_word_in_block {
            s.push_str("   </div>\n");
            bcnt += 1;
        }
    }
    s.push_str("  </div>\n");
    let _ = para_is_ltr;
    s
}

/// `TessHOcrRenderer` (.hocr).
pub struct HocrRenderer<W: Write> {
    doc: Doc<W>,
    opts: RenderOptions,
}

impl<W: Write> HocrRenderer<W> {
    /// `font_info` = `opts.hocr_font_info` (the Tesseract CLI reads from the same variable).
    pub fn new(out: W, opts: RenderOptions) -> Self {
        HocrRenderer {
            doc: Doc::new(out),
            opts,
        }
    }
    pub fn into_inner(self) -> W {
        self.doc.out
    }
}

impl<W: Write> Renderer for HocrRenderer<W> {
    fn begin_document(&mut self, title: &str) -> std::io::Result<()> {
        self.doc.title = title.into();
        self.doc.imagenum = -1;
        let mut s = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.0 Transitional//EN\"\n    \"http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd\">\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xml:lang=\"en\" lang=\"en\">\n <head>\n  <title>",
        );
        s.push_str(title);
        let _ = write!(
            s,
            "</title>\n  <meta http-equiv=\"Content-Type\" content=\"text/html;charset=utf-8\"/>\n  <meta name='ocr-system' content='tesseract {TESSERACT_VERSION}' />\n  <meta name='ocr-capabilities' content='ocr_page ocr_carea ocr_par ocr_line ocrx_word ocrp_dir ocrp_lang ocrp_wconf"
        );
        if self.opts.hocr_font_info {
            s.push_str(" ocrp_font ocrp_fsize");
        }
        s.push_str("'/>\n </head>\n <body>\n");
        self.doc.put(&s)
    }
    fn add_page(&mut self, input: &PageInput) -> std::io::Result<()> {
        self.doc.imagenum += 1;
        let t = hocr_text(input.page, self.doc.imagenum, input.input_name, &self.opts);
        self.doc.put(&t)
    }
    fn end_document(&mut self) -> std::io::Result<()> {
        self.doc.put(" </body>\n</html>\n")?;
        self.doc.out.flush()
    }
}
