// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/lstm/lstmrecognizer.cpp, src/ccmain/linerec.cpp
//   (C) Copyright 2013, Google Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! End-to-end line recognition: image -> (PSM 7 crop) -> preprocessing -> LSTM -> (inverted-colour retry if needed)
//! -> beam+dictionary -> words. Equivalent to LSTMRecognizer::RecognizeLine + RecodeBeamSearch::ExtractBestPathAsWords.
use crate::beam::{BeamSearch, LineResult, Recoder, Word};
use crate::dict::{Dict, UserDicts};
use crate::error::{Error, Result};
use crate::forward::{self, Ctx, Data, Prep, Tensor};
use crate::image::ImageRef;

use crate::model::Model;
use crate::netinput;
use std::time::Instant;

/// input.cpp kMaxInputHeight (in variable-height networks the PreScale target is at most this)
const MAX_INPUT_HEIGHT: usize = 48;

pub struct Engine {
    /// The model read from the traineddata. Its network weights (`model.net`) are released once packed into
    /// `prep` (the layer shapes stay); load a [`Model`] separately to inspect the weight values.
    pub model: Model,
    pub prep: Prep,
    pub recoder: Recoder,
    /// Feature view of the LSTM unicharset (direction, letter/digit/punctuation; for paragraph detection and the result)
    pub us: crate::unichar::UnicharsetExt,
    /// Parameters with the model's embedded configuration (traineddata `config` component) applied
    /// (Tesseract::init_tesseract_lang_data). [`Engine::load`] / [`Engine::from_bytes`] apply
    /// `lstm_use_matrix` (dictionary), `tessedit_char_blacklist`/`whitelist`/`unblacklist` (character
    /// filter) and `preserve_interword_spaces` (line text) from these; for the line options see
    /// [`Engine::options`]. The `tessedit_load_sublangs` sub-languages are in [`Engine::sublangs`].
    pub params: crate::params::Params,
    /// Language code (from the file name, e.g. "eng"; empty when loaded from memory)
    pub code: String,
    /// Embedded `tessedit_load_sublangs` sub-languages (Tesseract `sub_langs_`): [`Engine::load`] loads
    /// them from the model's directory (see [`Engine::load_sublangs`]). If present,
    /// [`Session::recognize_line`] applies Tesseract's language selection (`classify_word_and_language`);
    /// the `*_raw` methods use the base language only.
    pub sublangs: Vec<crate::multilang::Lang>,
}

/// Recognition options. The limits exist to reject corrupt/hostile inputs (e.g. a 5000x3 image scaled
/// up 12x and processed for minutes) with an error; 0 = unlimited.
#[derive(Clone, Debug)]
pub struct Options {
    /// Tesseract `invert_threshold` (default 0.7; 0 = off)
    pub invert_threshold: f32,
    /// Dictionary (dawg) usage; `false` corresponds to the dictionary-free beam in Tesseract.
    pub use_dict: bool,
    /// PSM 7 crop (Tesseract Otsu + blobs + line baseline/x-height + `kImagePadding`);
    /// `false` = PSM 13 (the whole image).
    pub tight_crop: bool,
    /// Maximum width of the network input (after the height is scaled to the model). Default 16384:
    /// a ~450:1 aspect ratio at 36 px height; a real text line is far below that.
    /// Time and memory grow linearly with this width.
    pub max_scaled_width: usize,
    /// Maximum pixel count of the input image (w*h). Default 50 million; the Tesseract-compatible interfaces (CLI, C,
    /// Python, `compat`) use Tesseract's limit of 32767 x 32767 instead.
    pub max_input_pixels: usize,
    /// Tesseract `lstm_choice_mode` (0: off, 1: alternatives per symbol, 2: per timestep)
    pub lstm_choice_mode: i32,
    /// Tesseract `lstm_choice_iterations`
    pub lstm_choice_iterations: i32,
}
/// The largest image Tesseract recognizes: 32767 x 32767 pixels.
pub(crate) const TESSERACT_MAX_PIXELS: usize = (i16::MAX as usize) * (i16::MAX as usize);

impl Default for Options {
    fn default() -> Self {
        Options {
            invert_threshold: 0.7,
            use_dict: true,
            tight_crop: true,
            max_scaled_width: 16384,
            max_input_pixels: 50_000_000,
            lstm_choice_mode: 0,
            lstm_choice_iterations: 5,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct Timings {
    pub crop_ms: f64,
    pub prep_ms: f64,
    pub forward_ms: f64,
    pub decode_ms: f64,
}

/// Result of one recognition unit (the `LSTMRecognizeWord` call in PSM 7; the whole image in PSM 13).
#[derive(Debug, Clone)]
pub struct LinePart {
    /// crop box (x, y, w, h) in the source image
    pub crop: (usize, usize, usize, usize),
    pub inverted: bool,
    pub raw: LineResult,
    /// number of blanks in the unit's layout analysis (`WERD::space()`) and beginning of line (`W_BOL`):
    /// the blanks before the first word (`preserve_interword_spaces`)
    pub blanks: u8,
    pub bol: bool,
}

#[derive(Debug, Clone)]
pub struct LineOutput {
    /// Tesseract text: words separated by a single space (units left to right)
    pub text: String,
    /// Words (all units); the Tesseract TSV `conf` value is `words[i].confidence()`.
    pub words: Vec<Word>,
    /// whether the first unit was recognized with inverted colours
    pub inverted: bool,
    /// union of the crop boxes of all units (x, y, w, h)
    pub crop: (usize, usize, usize, usize),
    /// raw beam result of the first unit (most lines have a single unit; all of them are in `parts`)
    pub raw: LineResult,
    /// Recognition units. In Tesseract PSM 7 word groups whose size/spacing is incompatible (`ROW_RES`
    /// merge rules) are recognized separately; with `tight_crop = false` there is a single unit (the whole image).
    pub parts: Vec<LinePart>,
    pub timings: Timings,
}

impl Engine {
    /// Loads a `.traineddata` file.
    /// The model's embedded `tessedit_load_sublangs` sub-languages are loaded from the same directory
    /// (as in Tesseract; a sub-language that cannot be loaded is skipped).
    pub fn load(path: &str) -> Result<Engine> {
        Engine::load_with(path, None)
    }

    /// Loads with user dictionaries (counterparts of `user_words_file` / `user_patterns_file`):
    /// `Engine::load_with(path, Some(&UserDicts::from_files(Some(words), None)?))`.
    pub fn load_with(path: &str, user: Option<&UserDicts>) -> Result<Engine> {
        let bytes = std::fs::read(path).map_err(|e| Error::io(path, e))?;
        let mut e = Engine::from_bytes(&bytes, user).map_err(|e| match e {
            Error::Model(m) => Error::Model(format!("{path}: {m}")),
            e => e,
        })?;
        let p = std::path::Path::new(path);
        let code = p
            .file_name()
            .and_then(|f| f.to_str())
            .and_then(|f| f.strip_suffix(".traineddata"))
            .unwrap_or("")
            .to_string();
        let dir = p
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new("."));
        let _warnings = e.load_sublangs(dir, &code);
        Ok(e)
    }

    /// Loads the embedded `tessedit_load_sublangs` sub-languages from `datadir` (Tesseract::init_tesseract
    /// order and recursion; `code`: this model's language code, the prefix is passed to sub-languages).
    /// [`Engine::load`] calls this itself; for those loading via [`Engine::from_bytes`]. Returns: the
    /// warnings Tesseract would print (languages that failed to load).
    pub fn load_sublangs(&mut self, datadir: &std::path::Path, code: &str) -> Vec<String> {
        self.code = code.to_string();
        crate::multilang::load_sublangs(self, datadir)
    }

    /// From in-memory traineddata; the model's embedded configuration is applied (see [`Engine::params`]).
    pub fn from_bytes(bytes: &[u8], user: Option<&UserDicts>) -> Result<Engine> {
        let mut e = Engine::from_bytes_raw(bytes, user)?;
        let (p, _warn) = crate::params::lang_params(bytes, None, None, &[], &[]);
        if !p.bool("lstm_use_matrix") {
            e.model.dict = None;
        }
        let us = e.us.clone();
        crate::params::apply_charset_filter(&mut e, &us, &p);
        e.params = p;
        Ok(e)
    }

    /// Line recognition options from the model's parameters (`Params::line_options`: `tessedit_do_invert`,
    /// `invert_threshold`, `lstm_choice_*`, no crop if `tessedit_pageseg_mode` is 13).
    pub fn options(&self) -> Options {
        self.params.line_options()
    }

    /// WITHOUT applying the embedded configuration (parameters at their defaults): for callers that set
    /// parameters themselves, such as `MultiEngine`.
    pub fn from_bytes_raw(bytes: &[u8], user: Option<&UserDicts>) -> Result<Engine> {
        // The reader must not panic on a corrupt file; it is still caught and turned into an error.
        let mut model = std::panic::catch_unwind(|| Model::from_bytes(bytes))
            .map_err(|p| Error::Model(format!("could not read model ({})", panic_msg(&*p))))??;
        if let Some(u) = user {
            // BeamSearch caches the default dawgs, so this must be applied BEFORE the sessions.
            match model.dict.as_mut() {
                Some(d) => d.set_user_dicts(u)?,
                None => model.dict = Dict::from_traineddata(bytes, u)?,
            }
        }
        let prep = forward::try_prepare(&model.net)?;
        // the forward pass reads only the packed copies in `prep`
        model.net.release_weights();
        let recoder = Recoder::new(&model.encoder);
        let us = unicharset_ext(bytes, &model)?;
        Ok(Engine {
            model,
            prep,
            recoder,
            us,
            params: crate::params::Params::default(),
            code: String::new(),
            sublangs: Vec::new(),
        })
    }

    /// Maximum number of units forwarded together. In f32 (best) models the recurrent weights are
    /// large (e.g. eng Lfx512: 5 MB) and GEMV is memory-bandwidth bound: 8 units on a single thread is
    /// ~1.5x faster. In int8 (fast) models the weights are in L1/L2 and large groups spoil the locality
    /// of the intermediate tensors: 2 (measurement: M2 Pro, corpus; 1: 335, 2: 350, 8: 330 lines/s).
    pub fn max_batch(&self) -> usize {
        if self.model.int_mode { 2 } else { 8 }
    }

    pub fn session(&self) -> Session<'_> {
        Session {
            e: self,
            beam: None,
            beam_nodict: None,
            pool: Vec::new(),
            multi: None,
        }
    }

    /// Processes multiple lines in `threads` threads (one Session per thread; lines are distributed with
    /// an atomic counter). The results come back in input order and are bit-exact with a single-threaded
    /// run. An error or panic in one line affects only that line's result (`Err`); the other lines keep
    /// being processed.
    /// `imgs`: `&[Gray]` or `&[Pix]`.
    pub fn recognize_lines<T>(
        &self,
        imgs: &[T],
        opt: &Options,
        threads: usize,
    ) -> Vec<Result<LineOutput>>
    where
        T: Sync,
        for<'a> &'a T: Into<ImageRef<'a>>,
    {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let next = AtomicUsize::new(0);
        let threads = threads.max(1).min(imgs.len().max(1));
        let chunk = batch_chunk(imgs.len(), threads, self.max_batch());
        let parts: Vec<Vec<(usize, Result<LineOutput>)>> = std::thread::scope(|sc| {
            let hs: Vec<_> = (0..threads)
                .map(|_| {
                    sc.spawn(|| {
                        crate::platform::worker_qos();
                        let mut s = self.session();
                        let mut done = Vec::new();
                        loop {
                            // lines are recognized together in groups of `chunk` (LSTM steps use GEMM)
                            let i0 = next.fetch_add(chunk, Ordering::Relaxed);
                            if i0 >= imgs.len() {
                                break;
                            }
                            let i1 = (i0 + chunk).min(imgs.len());
                            let refs: Vec<ImageRef<'_>> =
                                imgs[i0..i1].iter().map(|x| x.into()).collect();
                            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                s.recognize_batch(&refs, opt)
                            })) {
                                Ok(rs) => done.extend((i0..i1).zip(rs)),
                                Err(_) => {
                                    // one line in the group panicked: redo the lines one by one (only that line is Err)
                                    s = self.session(); // buffers may be inconsistent after a panic
                                    for i in i0..i1 {
                                        let r =
                                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                                                || s.recognize_line(&imgs[i], opt),
                                            ));
                                        let r = r.unwrap_or_else(|p| {
                                            s = self.session();
                                            Err(Error::Panic(panic_msg(&*p)))
                                        });
                                        done.push((i, r));
                                    }
                                }
                            }
                        }
                        done
                    })
                })
                .collect();
            hs.into_iter()
                .map(|h| h.join().unwrap_or_default())
                .collect()
        });
        let mut out: Vec<Option<Result<LineOutput>>> = (0..imgs.len()).map(|_| None).collect();
        for (i, r) in parts.into_iter().flatten() {
            out[i] = Some(r);
        }
        out.into_iter()
            .map(|r| {
                r.unwrap_or_else(|| Err(Error::Panic("worker thread produced no result".into())))
            })
            .collect()
    }
}

/// Batch recognition group size: `n` units over `threads` threads; at least ~4 groups per thread
/// (load balance), a group is at most `max` units ([`Engine::max_batch`]; `TESSEROXIDE_BATCH=k` forces it for measurement).
pub fn batch_chunk(n: usize, threads: usize, max: usize) -> usize {
    static M: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    let max = M
        .get_or_init(|| {
            std::env::var("TESSEROXIDE_BATCH")
                .ok()
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(max)
        .max(1);
    (n / (threads.max(1) * 4)).clamp(1, max)
}

/// The traineddata's LSTM unicharset (otherwise the embedded unicharset representations, without features).
fn unicharset_ext(bytes: &[u8], model: &Model) -> Result<crate::unichar::UnicharsetExt> {
    let comps = crate::model::split_traineddata(bytes).map_err(Error::Model)?;
    if let Some(u) = comps
        .get(crate::model::TESSDATA_LSTM_UNICHARSET)
        .and_then(|c| c.as_deref())
    {
        return crate::unichar::UnicharsetExt::parse(u).map_err(Error::Model);
    }
    let us = &model.unicharset;
    let mut t = format!("{}\n", us.len());
    for s in &us.s {
        t.push_str(if s == " " { "NULL" } else { s });
        t.push_str(" 0\n");
    }
    crate::unichar::UnicharsetExt::parse(t.as_bytes()).map_err(Error::Model)
}

fn panic_msg(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        s.to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".into()
    }
}

/// One session per thread (buffers are reused).
pub struct Session<'e> {
    e: &'e Engine,
    beam: Option<BeamSearch<'e>>,
    beam_nodict: Option<BeamSearch<'e>>,
    /// contexts per unit in batch recognition (their buffers are reused)
    pool: Vec<Ctx>,
    /// language-selection session in a sub-language engine (created on first use)
    multi: Option<Box<crate::multilang::MultiSession<'e>>>,
}

/// LSTMRecognizer::OutputStats -> mean confidence (0..1)
fn output_mean(o: &[f32], nc: usize, null_char: usize) -> f32 {
    let (mut sum, mut total) = (0i64, 0i64);
    for row in o.chunks(nc) {
        let (mut best, mut bs) = (usize::MAX, -f32::MAX);
        for (i, &v) in row.iter().enumerate() {
            if v > bs {
                bs = v;
                best = i;
            }
        }
        if best != null_char {
            let b = ((127.0f32 * bs) as i32).clamp(0, 127);
            sum += b as i64;
            total += 1;
        }
    }
    if total == 0 {
        return 0.0;
    }
    ((sum as f64 / total as f64) / 127.0) as f32
}

/// Float output the beam can read; int8 output (SoftmaxNoCTC in an int model) is not supported by
/// Tesseract either (`NetworkIO::f` assert), hence the error.
fn float_output(t: &Tensor) -> Result<&[f32]> {
    match &t.d {
        Data::F(v) => Ok(v),
        Data::I(_) => Err(Error::Unsupported("network output is int8 (SoftmaxNoCTC in an int model); Tesseract does not support it either".into())),
    }
}

/// Text unit: (blank count, beginning of line, (word, its language's unicharset)).
type TextUnit<'a> = (u8, bool, Vec<(&'a Word, &'a crate::unichar::UnicharsetExt)>);

/// The line's Tesseract text (`TessBaseAPI::GetUTF8Text`, single block/paragraph/line): the words are
/// ordered into reading order by [`crate::result::iter::ResultIter`] (bidi order and LRM/RLM marks in
/// RTL/mixed-direction lines); the trailing newline is dropped. Pre-word blanks come from
/// [`crate::params::interword_spaces`] (the unit's first word takes the unit's blank count).
fn tesseract_text(preserve: bool, units: &[TextUnit<'_>]) -> String {
    use crate::result;
    let plain: Vec<Vec<Word>> = units
        .iter()
        .map(|u| u.2.iter().map(|(w, _)| (*w).clone()).collect())
        .collect();
    let spec: Vec<(u8, bool, &[Word])> = units
        .iter()
        .zip(&plain)
        .map(|(u, v)| (u.0, u.1, v.as_slice()))
        .collect();
    let blanks = crate::params::interword_spaces(true, &spec);
    let mut words = Vec::with_capacity(blanks.len());
    for ((w, us), b) in units.iter().flat_map(|u| u.2.iter()).zip(blanks) {
        let symbols = w
            .unichar_ids
            .iter()
            .map(|&id| result::SymbolResult {
                text: us.id_to_unichar_ext(id).to_string(),
                direction: Some(us.direction(id) as u8),
                ..Default::default()
            })
            .collect();
        words.push(result::WordResult {
            text: w.text.clone(),
            symbols,
            blanks_before: b as i32,
            ..Default::default()
        });
    }
    if words.is_empty() {
        return String::new();
    }
    let mut para = result::Paragraph {
        lines: vec![result::TextLine {
            words,
            ..Default::default()
        }],
        ..Default::default()
    };
    para.ltr = para.is_ltr();
    let page = result::Page {
        blocks: vec![result::Block {
            paragraphs: vec![para],
            ..Default::default()
        }],
        ..Default::default()
    };
    let opts = crate::render::RenderOptions {
        preserve_interword_spaces: preserve,
        ..Default::default()
    };
    let mut t = crate::render::utf8_text(&page, &opts);
    while t.ends_with('\n') {
        t.pop();
    }
    t
}

/// Boxes of the Tesseract PSM 7 recognition units (x, y, w, h); with default layout parameters
/// [`crate::page::recog::line_units`] (identical to the page path).
pub fn tight_boxes<'a>(img: impl Into<ImageRef<'a>>) -> Vec<(usize, usize, usize, usize)> {
    crate::page::recog::line_units(
        img.into(),
        7,
        &crate::page::lparams::LayoutParams::default(),
    )
    .into_iter()
    .map(|u| u.crop)
    .collect()
}

impl<'e> Session<'e> {
    /// The session's engine
    pub fn engine(&self) -> &'e Engine {
        self.e
    }

    /// Recognizes a single line (Tesseract `--psm 7`; `--psm 13` when `tight_crop = false`). `img`: `&Gray` or
    /// `&Pix` (colour images are scaled in colour as in Tesseract).
    ///
    /// The result is identical to Tesseract: `text` is in `GetUTF8Text` order (reading order and
    /// LRM/RLM marks in RTL lines; see [`crate::result::iter::ResultIter`]) and if the model has
    /// embedded sub-languages ([`Engine::sublangs`]) language selection is done per unit. `words`/`parts`
    /// are the units' raw (left-to-right) results. For those who do not want sub-language and bidi
    /// ordering, see [`Session::recognize_line_raw`].
    ///
    /// Errors: `EmptyImage` (0 size), `ImageTooSmall` (the image for which Tesseract says "Image too
    /// small to scale" and returns empty, where the scaled size is below the network's minimum width),
    /// `ImageTooLarge` (`Options` limits), `Unsupported` (model/input shape mismatch). In PSM 7, if
    /// there are multiple units, very small units are silently skipped as in Tesseract.
    pub fn recognize_line<'a>(
        &mut self,
        img: impl Into<ImageRef<'a>>,
        opt: &Options,
    ) -> Result<LineOutput> {
        self.recognize_batch(&[img.into()], opt)
            .pop()
            .expect("single result")
    }

    /// Recognizes multiple lines; each line's result is identical to calling [`Session::recognize_line`]
    /// individually. Without sub-languages the units are forwarded together
    /// ([`Session::recognize_batch_raw`]); in a sub-language engine the lines are processed sequentially
    /// (Tesseract's language-order state is reset at the start of each line).
    pub fn recognize_batch(
        &mut self,
        imgs: &[ImageRef<'_>],
        opt: &Options,
    ) -> Vec<Result<LineOutput>> {
        if !self.e.sublangs.is_empty() {
            return imgs
                .iter()
                .map(|&img| self.recognize_line_multi(img, opt))
                .collect();
        }
        let preserve = self.e.params.bool("preserve_interword_spaces");
        let us = &self.e.us;
        let mut rs = self.recognize_batch_raw(imgs, opt);
        for o in rs.iter_mut().flatten() {
            let units: Vec<TextUnit<'_>> = o
                .parts
                .iter()
                .map(|p| {
                    (
                        p.blanks,
                        p.bol,
                        p.raw
                            .words
                            .iter()
                            .filter(|w| !w.text.trim().is_empty())
                            .map(|w| (w, us))
                            .collect(),
                    )
                })
                .collect();
            o.text = tesseract_text(preserve, &units);
        }
        rs
    }

    /// Line recognition in a sub-language engine: language selection per unit with `MultiSession`
    /// (base language + [`Engine::sublangs`]).
    fn recognize_line_multi(&mut self, img: ImageRef<'_>, opt: &Options) -> Result<LineOutput> {
        let e = self.e;
        let psm = if opt.tight_crop { 7 } else { 13 };
        let ms = self.multi.get_or_insert_with(|| {
            let mut langs = vec![crate::multilang::LangRef {
                engine: e,
                params: &e.params,
                us: &e.us,
            }];
            langs.extend(e.sublangs.iter().map(|l| crate::multilang::LangRef {
                engine: &l.engine,
                params: &l.params,
                us: &l.us,
            }));
            Box::new(crate::multilang::MultiSession::new(langs, None))
        });
        ms.set_main_override(psm, opt.clone());
        let t0 = Instant::now();
        let r = ms.recognize_line(img)?;
        let mut units: Vec<TextUnit<'_>> = Vec::with_capacity(r.units.len());
        let mut parts = Vec::with_capacity(r.units.len());
        let mut words = Vec::new();
        for u in &r.units {
            let ws: Vec<(&Word, &crate::unichar::UnicharsetExt)> = u
                .words
                .iter()
                .filter(|w| !w.failed && !w.word.text.trim().is_empty())
                .map(|w| (&w.word, ms.unicharset(w.lang)))
                .collect();
            words.extend(ws.iter().map(|(w, _)| (*w).clone()));
            units.push((u.blanks, u.bol, ws));
            // raw result of the unit: main language (or the first language tried if untried)
            if let Some(p) = u.parts.iter().flatten().next() {
                parts.push(LinePart {
                    blanks: u.blanks,
                    bol: u.bol,
                    ..p.clone()
                });
            }
        }
        let text = tesseract_text(e.params.bool("preserve_interword_spaces"), &units);
        let (w, h) = (img.width(), img.height());
        let crop = if r.units.is_empty() {
            (0, 0, 0, 0)
        } else {
            let (x0, y0) = (
                r.units.iter().map(|u| u.crop.0).min().unwrap_or(0),
                r.units.iter().map(|u| u.crop.1).min().unwrap_or(0),
            );
            let (x1, y1) = (
                r.units
                    .iter()
                    .map(|u| u.crop.0 + u.crop.2)
                    .max()
                    .unwrap_or(w),
                r.units
                    .iter()
                    .map(|u| u.crop.1 + u.crop.3)
                    .max()
                    .unwrap_or(h),
            );
            (x0, y0, x1 - x0, y1 - y0)
        };
        let (inverted, raw) = parts.first().map_or((false, LineResult::default()), |p| {
            (p.inverted, p.raw.clone())
        });
        let timings = Timings {
            crop_ms: t0.elapsed().as_secs_f64() * 1e3,
            ..Timings::default()
        };
        Ok(LineOutput {
            text,
            words,
            inverted,
            crop,
            raw,
            parts,
            timings,
        })
    }

    /// Raw line recognition: base language only, `text` is the units' words left to right (LSTM output
    /// order; visual order in RTL lines, no bidi ordering). Otherwise identical to [`Session::recognize_line`].
    pub fn recognize_line_raw<'a>(
        &mut self,
        img: impl Into<ImageRef<'a>>,
        opt: &Options,
    ) -> Result<LineOutput> {
        self.recognize_batch_raw(&[img.into()], opt)
            .pop()
            .expect("single result")
    }

    /// Raw-recognizes multiple lines together (see [`Session::recognize_line_raw`]); each line's result
    /// is bit-exact with calling [`Session::recognize_line_raw`] individually. All recognition units of
    /// all lines are forwarded together
    /// ([`forward::forward_batch`]: GEMM instead of per-step GEMV in 1D LSTM layers, weights are read
    /// once per step); units needing an inverted-colour retry are processed in a second batched pass.
    /// Memory grows linearly with the number of units: the caller should split long lists into parts
    /// (e.g. 4-16 lines).
    pub fn recognize_batch_raw(
        &mut self,
        imgs: &[ImageRef<'_>],
        opt: &Options,
    ) -> Vec<Result<LineOutput>> {
        let n = imgs.len();
        let mut tms: Vec<Timings> = vec![Timings::default(); n];
        // 1) recognition units per line
        // Tesseract layout (SegmentPage + TextordPage, PSM 7) with the model's layout parameters
        let lp = if opt.tight_crop {
            crate::page::lparams::LayoutParams::from_params(&self.e.params)
        } else {
            Default::default()
        };
        let units: Vec<Result<Vec<LineUnit>>> = imgs
            .iter()
            .zip(tms.iter_mut())
            .map(|(&img, tm)| {
                let t0 = Instant::now();
                let u = line_units(img, opt, &lp);
                tm.crop_ms = t0.elapsed().as_secs_f64() * 1e3;
                u
            })
            .collect();
        // 2) input preparation per unit (RecognizeLine: SetRandomSeed -> PreScale -> PreparePixInput)
        let mut jobs: Vec<Job> = Vec::new();
        for (i, u) in units.iter().enumerate() {
            let Ok(u) = u else { continue };
            for crop in u.iter().map(|u| u.crop) {
                let t1 = Instant::now();
                let mut ctx = self.take_ctx();
                let st = self.prepare_crop(imgs[i], crop, opt, &mut ctx);
                tms[i].prep_ms += t1.elapsed().as_secs_f64() * 1e3;
                jobs.push(match st {
                    Ok((scaled, input)) => Job {
                        line: i,
                        crop,
                        st: Ok(JobData {
                            scaled,
                            ctx,
                            out: input,
                            inverted: false,
                        }),
                    },
                    Err(e) => {
                        self.pool.push(ctx);
                        Job {
                            line: i,
                            crop,
                            st: Err(e),
                        }
                    }
                });
            }
        }
        // 3) batched forward pass + inverted-colour retry
        let t2 = Instant::now();
        self.forward_jobs(&mut jobs, opt);
        let fw = t2.elapsed().as_secs_f64() * 1e3 / jobs.len().max(1) as f64;
        // 4) beam and line results (recognize_line's unit error rules)
        let mut parts: Vec<Vec<Result<LinePart>>> = (0..n).map(|_| Vec::new()).collect();
        for j in jobs {
            tms[j.line].forward_ms += fw;
            let t3 = Instant::now();
            let r = j.st.and_then(|d| {
                let raw = self.decode(&d.out, opt);
                self.pool.push(d.ctx);
                Ok(LinePart {
                    crop: j.crop,
                    inverted: d.inverted,
                    raw: raw?,
                    blanks: 0,
                    bol: true,
                })
            });
            tms[j.line].decode_ms += t3.elapsed().as_secs_f64() * 1e3;
            parts[j.line].push(r);
        }
        units
            .into_iter()
            .zip(parts)
            .zip(tms)
            .enumerate()
            .map(|(i, ((u, p), tm))| self.assemble_line(imgs[i], u?, p, tm))
            .collect()
    }

    /// A forward-pass context from the pool (or a new one); its buffers are reused across lines.
    fn take_ctx(&mut self) -> Ctx {
        self.pool
            .pop()
            .unwrap_or_else(|| Ctx::new(self.e.model.sample_iteration))
    }

    /// The unit's network input: the RNG reset happens BEFORE input preparation (fixed-width padding
    /// noise advances the RNG). Returns: the image after PreScale (for the inverted-colour retry) + input.
    fn prepare_crop(
        &self,
        img: ImageRef<'_>,
        crop: Rect,
        opt: &Options,
        ctx: &mut Ctx,
    ) -> Result<(netinput::Pix, Tensor)> {
        let m = &self.e.model;
        let (w, h) = (img.width(), img.height());
        let (cw, ch) = (crop.2, crop.3);
        // Time/memory guard: the expected network width BEFORE scaling
        let th = if m.input_height() == 0 {
            ch.min(MAX_INPUT_HEIGHT)
        } else {
            m.input_height()
        };
        let exp_w = ((th as f32 / ch as f32 * cw as f32) as f64 + 0.5) as usize;
        if opt.max_scaled_width > 0 && exp_w > opt.max_scaled_width {
            return Err(Error::ImageTooLarge {
                w,
                h,
                reason: format!(
                    "scaled width {exp_w} > max_scaled_width {}",
                    opt.max_scaled_width
                ),
            });
        }
        // Fixed-input-width model (Input layer width != 0): the network pads and scales every line to
        // this width; the cost grows with this width independently of the image.
        let (_, fixed_w, _) = m.input_shape();
        if opt.max_scaled_width > 0 && fixed_w > opt.max_scaled_width {
            return Err(Error::ImageTooLarge {
                w,
                h,
                reason: format!(
                    "fixed model input width {fixed_w} > max_scaled_width {}",
                    opt.max_scaled_width
                ),
            });
        }
        let pix = img.crop_pix(crop.0, crop.1, cw, ch);
        ctx.reset(m.sample_iteration);
        let (scaled, _) = netinput::pre_scale(&pix, m.input_height());
        let min_width = m.x_scale_factor();
        if scaled.w() < min_width || scaled.h() < min_width {
            return Err(Error::ImageTooSmall {
                w: cw,
                h: ch,
                scaled_w: scaled.w(),
                min_width,
            });
        }
        let input = netinput::prepare_pix_input(&scaled, m.input_shape(), m.int_mode, &mut ctx.rng)
            .map_err(Error::Unsupported)?;
        Ok((scaled, input))
    }

    /// Batch-forwards the inputs (`out`) of the `jobs[idx]` jobs and replaces them with the outputs.
    fn run_jobs(&self, jobs: &mut [Job], idx: &[usize]) {
        if idx.is_empty() {
            return;
        }
        let mut xs = Vec::with_capacity(idx.len());
        let mut ctxs = Vec::with_capacity(idx.len());
        for &i in idx {
            let Ok(d) = &mut jobs[i].st else {
                unreachable!("only ready jobs")
            };
            xs.push(std::mem::replace(
                &mut d.out,
                Tensor {
                    h: 0,
                    w: 0,
                    c: 0,
                    d: Data::F(Vec::new()),
                },
            ));
            ctxs.push(std::mem::replace(&mut d.ctx, Ctx::new(0)));
        }
        let ys = forward::forward_batch(&self.e.prep, xs, &mut ctxs);
        for ((&i, y), c) in idx.iter().zip(ys).zip(ctxs) {
            let Ok(d) = &mut jobs[i].st else {
                unreachable!()
            };
            d.out = y;
            d.ctx = c;
        }
    }

    /// Batch-forwards the prepared units; those below `invert_threshold` are retried with inverted
    /// colours in a second batched pass and their output is taken if it is better (LSTMRecognizer::RecognizeLine).
    fn forward_jobs(&mut self, jobs: &mut [Job], opt: &Options) {
        let m = &self.e.model;
        let nc = m.null_char as usize;
        let live: Vec<usize> = (0..jobs.len()).filter(|&i| jobs[i].st.is_ok()).collect();
        self.run_jobs(jobs, &live);
        if opt.invert_threshold <= 0.0 {
            return;
        }
        let mut inv: Vec<Job> = Vec::new();
        let mut inv_of: Vec<(usize, f32)> = Vec::new();
        for &i in &live {
            let Ok(d) = &jobs[i].st else { unreachable!() };
            let pos_mean = match float_output(&d.out) {
                Ok(o) => output_mean(o, d.out.c, nc),
                Err(err) => {
                    self.fail_job(&mut jobs[i], err);
                    continue;
                }
            };
            if pos_mean < opt.invert_threshold {
                let mut ctx = self.take_ctx();
                ctx.reset(m.sample_iteration);
                match netinput::prepare_pix_input(
                    &d.scaled.invert(),
                    m.input_shape(),
                    m.int_mode,
                    &mut ctx.rng,
                ) {
                    Ok(input) => {
                        inv.push(Job {
                            line: jobs[i].line,
                            crop: jobs[i].crop,
                            st: Ok(JobData {
                                scaled: netinput::Pix::Gray(crate::Gray::new(0, 0)),
                                ctx,
                                out: input,
                                inverted: true,
                            }),
                        });
                        inv_of.push((i, pos_mean));
                    }
                    Err(err) => {
                        self.pool.push(ctx);
                        self.fail_job(&mut jobs[i], Error::Unsupported(err));
                    }
                }
            }
        }
        let all: Vec<usize> = (0..inv.len()).collect();
        self.run_jobs(&mut inv, &all);
        for (j, (i, pos_mean)) in inv.into_iter().zip(inv_of) {
            let Ok(d) = j.st else { unreachable!() };
            let better = float_output(&d.out).map(|o| output_mean(o, d.out.c, nc) > pos_mean);
            self.pool.push(d.ctx);
            match better {
                Ok(true) => {
                    let Ok(cur) = &mut jobs[i].st else {
                        unreachable!()
                    };
                    cur.out = d.out;
                    cur.inverted = true;
                }
                Ok(false) => {}
                Err(err) => self.fail_job(&mut jobs[i], err),
            }
        }
    }

    fn fail_job(&mut self, j: &mut Job, err: Error) {
        if let Ok(d) = std::mem::replace(&mut j.st, Err(err)) {
            self.pool.push(d.ctx);
        }
    }

    /// Beam result from the unit's network output.
    fn decode(&mut self, out: &Tensor, opt: &Options) -> Result<LineResult> {
        let probs = float_output(out)?;
        let slot = if opt.use_dict {
            &mut self.beam
        } else {
            &mut self.beam_nodict
        };
        let bs = slot
            .get_or_insert_with(|| BeamSearch::new(&self.e.model, &self.e.recoder, opt.use_dict));
        bs.set_choice_mode(opt.lstm_choice_mode, opt.lstm_choice_iterations);
        bs.decode(probs, out.c);
        Ok(bs.result())
    }

    /// Line result from the unit results. Unit errors: with multiple units `ImageTooSmall` is silently
    /// skipped; the first other error is the line's error (units left to right).
    fn assemble_line(
        &self,
        img: ImageRef<'_>,
        units: Vec<LineUnit>,
        results: Vec<Result<LinePart>>,
        tm: Timings,
    ) -> Result<LineOutput> {
        let (w, h) = (img.width(), img.height());
        if units.is_empty() {
            // Tesseract considered the line noise and deleted it (`clean_noise_from_row`): empty text
            return Ok(LineOutput {
                text: String::new(),
                words: vec![],
                inverted: false,
                crop: (0, 0, 0, 0),
                raw: LineResult::default(),
                parts: vec![],
                timings: tm,
            });
        }
        let mut parts = Vec::with_capacity(units.len());
        let mut spaces = Vec::with_capacity(units.len());
        let mut first_err = None;
        for (u, r) in units.iter().zip(results) {
            match r {
                Ok(mut p) => {
                    (p.blanks, p.bol) = (u.blanks, u.bol);
                    parts.push(p);
                    spaces.push((u.blanks, u.bol));
                }
                Err(e @ Error::ImageTooSmall { .. }) if units.len() > 1 => {
                    first_err.get_or_insert(e);
                }
                Err(e) => return Err(e),
            }
        }
        if parts.is_empty() {
            return Err(first_err.unwrap_or(Error::EmptyImage { w, h }));
        }
        // Tesseract text output: only whitespace-only words are dropped; if `preserve_interword_spaces`
        // (the model's configuration) is on, the pre-word blank counts are preserved (the unit's WERD::space()/W_BOL).
        let per_unit: Vec<Vec<Word>> = parts
            .iter()
            .map(|p| {
                p.raw
                    .words
                    .iter()
                    .filter(|w| !w.text.trim().is_empty())
                    .cloned()
                    .collect()
            })
            .collect();
        let words: Vec<Word> = per_unit.iter().flatten().cloned().collect();
        let units_ws: Vec<(u8, bool, &[Word])> = per_unit
            .iter()
            .enumerate()
            .map(|(i, v)| (spaces[i].0, spaces[i].1, v.as_slice()))
            .collect();
        let text =
            crate::params::line_text(self.e.params.bool("preserve_interword_spaces"), &units_ws);
        let (x0, y0) = (
            units.iter().map(|u| u.crop.0).min().unwrap_or(0),
            units.iter().map(|u| u.crop.1).min().unwrap_or(0),
        );
        let (x1, y1) = (
            units.iter().map(|u| u.crop.0 + u.crop.2).max().unwrap_or(w),
            units.iter().map(|u| u.crop.1 + u.crop.3).max().unwrap_or(h),
        );
        let crop = (x0, y0, x1 - x0, y1 - y0);
        Ok(LineOutput {
            text,
            words,
            inverted: parts[0].inverted,
            crop,
            raw: parts[0].raw.clone(),
            parts,
            timings: tm,
        })
    }
}

/// Crop box (x, y, w, h)
type Rect = (usize, usize, usize, usize);
use crate::page::recog::{LineUnit, UnitWerd};

/// The line's recognition units (PSM 7 crop or the whole image) and the input limits. Empty list:
/// Tesseract considered the line noise and deleted it.
fn line_units(
    img: ImageRef<'_>,
    opt: &Options,
    lp: &crate::page::lparams::LayoutParams,
) -> Result<Vec<LineUnit>> {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return Err(Error::EmptyImage { w, h });
    }
    if opt.max_input_pixels > 0 && w.saturating_mul(h) > opt.max_input_pixels {
        return Err(Error::ImageTooLarge {
            w,
            h,
            reason: format!(
                "{} pixels > max_input_pixels {}",
                w * h,
                opt.max_input_pixels
            ),
        });
    }
    if !opt.tight_crop {
        return Ok(vec![LineUnit {
            crop: (0, 0, w, h),
            blanks: 0,
            bol: true,
            werd: UnitWerd::from_crop((0, 0, w, h)),
        }]);
    }
    if w > i16::MAX as usize || h > i16::MAX as usize {
        // ThresholdToPix / find_components: "Image too large"
        return Err(Error::ImageTooLarge {
            w,
            h,
            reason: "size > 32767 for PSM 7 crop".into(),
        });
    }
    Ok(crate::page::recog::line_units(img, 7, lp))
}

/// A recognition unit in batch recognition.
struct Job {
    line: usize,
    crop: Rect,
    st: Result<JobData>,
}
struct JobData {
    /// Image after PreScale (for the inverted-colour retry)
    scaled: netinput::Pix,
    /// the unit's context (RNG state after input preparation)
    ctx: Ctx,
    /// input before the forward pass, output after it
    out: Tensor,
    inverted: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preprocess::Gray;

    /// The system's eng.traineddata (test skipped if absent).
    fn engine() -> Option<Engine> {
        let mut c: Vec<std::path::PathBuf> = std::env::var_os("TESSDATA_PREFIX")
            .map(std::path::PathBuf::from)
            .into_iter()
            .collect();
        c.extend(
            [
                "/opt/homebrew/share/tessdata",
                "/usr/local/share/tessdata",
                "/usr/share/tesseract-ocr/5/tessdata",
                "/usr/share/tessdata",
            ]
            .map(std::path::PathBuf::from),
        );
        let p = c
            .into_iter()
            .map(|d| d.join("eng.traineddata"))
            .find(|p| p.is_file())?;
        Some(Engine::load(p.to_str()?).expect("could not load eng"))
    }

    #[test]
    fn tesseract_psm7_boxes() {
        // Tesseract 5.5.3 PSM 7 LSTMRecognizeWord crop boxes (after GetRectImage; taken with an
        // instrumented linerec.cpp): (x, y, w, h) top-down
        let cases: &[(&str, &[(usize, usize, usize, usize)])] = &[
            ("eng000.png", &[(7, 10, 695, 46)]),
            ("eng001.png", &[(0, 2, 463, 25)]),
            ("eng002.png", &[(1, 5, 328, 24)]),
            ("eng003.png", &[(13, 27, 906, 59)]),
            ("eng004.png", &[(15, 18, 1090, 61)]),
            ("eng005.png", &[(26, 4, 446, 29)]),
            ("hard00.png", &[(9, 14, 1403, 58)]),
            ("hard01.png", &[(6, 10, 357, 45)]),
            ("hard02.png", &[(11, 6, 450, 66)]),
            ("hard03.png", &[(7, 3, 203, 28)]),
            ("hard04.png", &[(8, 14, 475, 63)]),
            ("hard05.png", &[(7, 7, 214, 31)]),
            ("sc02.png", &[(4, 9, 385, 61)]),
            ("sc03.png", &[(12, 22, 763, 114)]),
            ("sc04.png", &[(7, 14, 532, 82)]),
            ("sc07.png", &[(0, 2, 194, 34)]),
            ("tur000.png", &[(27, 1, 327, 31)]),
            ("tur001.png", &[(28, 22, 340, 37)]),
            ("tur002.png", &[(15, 13, 770, 46)]),
            ("tur003.png", &[(26, 4, 471, 29)]),
            ("tur004.png", &[(6, 0, 227, 28)]),
            ("tur005.png", &[(2, 2, 939, 43)]),
        ];
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
        for (f, want) in cases {
            let p = dir.join(f);
            let Ok(pix) = crate::netinput::Pix::open(p.to_str().unwrap()) else {
                continue;
            };
            let g = pix.to_gray();
            assert_eq!(tight_boxes(&g), want.to_vec(), "{f}");
        }
    }

    /// The embedded configuration (chi_sim: preserve_interword_spaces 1; hin: tessedit_char_blacklist) is
    /// applied on the library path as well.
    #[test]
    fn embedded_configuration() {
        let d = std::path::Path::new("/opt/homebrew/share/tessdata");
        if let Ok(e) = Engine::load(d.join("chi_sim.traineddata").to_str().unwrap()) {
            assert!(e.params.bool("preserve_interword_spaces"));
        }
        if let Ok(e) = Engine::load(d.join("hin.traineddata").to_str().unwrap()) {
            assert!(!e.params.str("tessedit_char_blacklist").is_empty());
        }
        if let Ok(e) = Engine::load(d.join("eng.traineddata").to_str().unwrap()) {
            assert!(!e.params.bool("preserve_interword_spaces"));
            assert!(e.params.str("tessedit_char_blacklist").is_empty());
        }
    }

    #[test]
    fn load_errors() {
        assert!(matches!(
            Engine::load("/nonexistent/dir/missing.traineddata"),
            Err(Error::Io { .. })
        ));
        assert!(matches!(
            Engine::from_bytes(b"corrupt data", None),
            Err(Error::Model(_))
        ));
        assert!(matches!(
            Engine::from_bytes(&[], None),
            Err(Error::Model(_))
        ));
    }

    #[test]
    fn input_limits_and_empty_image() {
        let Some(e) = engine() else { return };
        let mut s = e.session();
        let opt = Options::default();
        // 0 size
        assert!(matches!(
            s.recognize_line(&Gray::new(0, 5), &opt),
            Err(Error::EmptyImage { .. })
        ));
        assert!(matches!(
            s.recognize_line(&Gray::new(5, 0), &opt),
            Err(Error::EmptyImage { .. })
        ));
        // 5000x3: would be scaled 12x into 60000 columns -> fast error
        let t = std::time::Instant::now();
        let long = Gray {
            w: 5000,
            h: 3,
            data: vec![0; 15000],
        };
        let tight = Options {
            tight_crop: false,
            ..Options::default()
        };
        assert!(matches!(
            s.recognize_line(&long, &tight),
            Err(Error::ImageTooLarge { .. })
        ));
        assert!(t.elapsed().as_secs_f64() < 1.0);
        // pixel limit
        let small_px = Options {
            max_input_pixels: 100,
            ..Options::default()
        };
        assert!(matches!(
            s.recognize_line(&Gray::new(20, 20), &small_px),
            Err(Error::ImageTooLarge { .. })
        ));
        // too small: the scaled width is below the network's minimum width
        let tiny = Gray {
            w: 1,
            h: 200,
            data: vec![128; 200],
        };
        assert!(matches!(
            s.recognize_line(&tiny, &tight),
            Err(Error::ImageTooSmall { .. })
        ));
        // blank (white) line: not an error
        let blank = Gray {
            w: 100,
            h: 30,
            data: vec![255; 3000],
        };
        assert!(s.recognize_line(&blank, &opt).is_ok());
    }

    /// `recognize_batch` is bit-exact with `recognize_line` on every line (all fields derived from the
    /// softmax output: certainties, scores, timesteps; the `Debug` format prints f32 losslessly). With
    /// fast (int8) models and — if `TESSEROXIDE_REF` is set — best (f32) models; including inverted
    /// colour, multi-unit and failing lines.
    #[test]
    fn batch_recognition_matches_individual() {
        let mut engines: Vec<Engine> = engine().into_iter().collect();
        if let Some(r) = std::env::var_os("TESSEROXIDE_REF") {
            let p = std::path::Path::new(&r).join("tessdata/best/eng.traineddata");
            if let Ok(e) = Engine::load(p.to_str().unwrap()) {
                engines.push(e);
            }
        }
        let mut imgs: Vec<crate::netinput::Pix> = vec![];
        if let Some(r) = std::env::var_os("TESSEROXIDE_REF") {
            let d = std::path::Path::new(&r).join("data");
            let mut ps: Vec<_> = std::fs::read_dir(&d)
                .map(|it| it.flatten().map(|e| e.path()).collect())
                .unwrap_or_default();
            ps.sort();
            for p in ps
                .iter()
                .filter(|p| p.extension().is_some_and(|x| x == "png"))
                .take(24)
            {
                if let Ok(i) = crate::netinput::Pix::open(p.to_str().unwrap()) {
                    imgs.push(i);
                }
            }
        }
        // synthetic: blank, very small, inverted colours (dark background), different widths
        let bar = |w: usize, h: usize, bg: u8, fg: u8| {
            let mut g = Gray {
                w,
                h,
                data: vec![bg; w * h],
            };
            for y in h / 3..2 * h / 3 {
                for x in (w / 10..w - w / 10).filter(|x| (x / 4) % 3 != 0) {
                    g.data[y * w + x] = fg;
                }
            }
            crate::netinput::Pix::Gray(g)
        };
        imgs.extend([
            bar(200, 30, 255, 0),
            bar(60, 24, 20, 230),
            bar(900, 40, 250, 10),
            bar(1, 200, 128, 128),
            bar(30, 30, 255, 255),
        ]);
        for e in &engines {
            for opt in [
                Options::default(),
                Options {
                    tight_crop: false,
                    ..Options::default()
                },
                Options {
                    invert_threshold: 0.0,
                    use_dict: false,
                    ..Options::default()
                },
            ] {
                let mut s = e.session();
                let one: Vec<String> = imgs
                    .iter()
                    .map(|i| {
                        format!(
                            "{:?}",
                            s.recognize_line(i, &opt).map(|o| (
                                o.text,
                                o.parts
                                    .iter()
                                    .map(|p| (p.crop, p.inverted, format!("{:?}", p.raw)))
                                    .collect::<Vec<_>>()
                            ))
                        )
                    })
                    .collect();
                let refs: Vec<ImageRef<'_>> = imgs.iter().map(|i| i.into()).collect();
                for chunk in [1usize, 3, 8, refs.len()] {
                    let mut got = vec![];
                    for c in refs.chunks(chunk) {
                        got.extend(s.recognize_batch(c, &opt).into_iter().map(|r| {
                            format!(
                                "{:?}",
                                r.map(|o| (
                                    o.text,
                                    o.parts
                                        .iter()
                                        .map(|p| (p.crop, p.inverted, format!("{:?}", p.raw)))
                                        .collect::<Vec<_>>()
                                ))
                            )
                        }));
                    }
                    for (i, (a, b)) in one.iter().zip(&got).enumerate() {
                        assert_eq!(a, b, "line {i}, group {chunk}");
                    }
                }
            }
        }
    }

    #[test]
    fn batch_api_line_error_does_not_affect_others() {
        let Some(e) = engine() else { return };
        let imgs = vec![
            Gray::new(0, 0),
            Gray {
                w: 100,
                h: 30,
                data: vec![255; 3000],
            },
            Gray::new(3, 0),
        ];
        let r = e.recognize_lines(&imgs, &Options::default(), 2);
        assert_eq!(r.len(), 3);
        assert!(r[0].is_err() && r[1].is_ok() && r[2].is_err());
    }
}
