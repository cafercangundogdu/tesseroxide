// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/api/baseapi.cpp and related files listed in NOTICE
//   (C) Copyright 2006, Google Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! Tesseract compatibility layer: a stateful [`TessApi`] that mimics the behaviour of `TessBaseAPI`.
//! The CLI (`src/bin/tesseroxide.rs`), the C ABI (`capi/`) and the Python binding (`python/`) are built on it.
//!
//! All links to the rest of the engine (parameters, multi-language model, layout analysis, image formats,
//! output renderers) live in the [`adapter`] module.
//!
//! Messages are written to stderr as in Tesseract (`tprintf`); if the `debug_file` parameter is `/dev/null`
//! (e.g. the `quiet` config) they are suppressed, otherwise they are appended to that file.
//!
//! Model pool: `MultiEngine`s loaded for the same (tessdata, language, config, `-c`) are reused within the
//! process (in Python every call sets up a new `TessApi`). An engine belongs to only one `TessApi` at a time;
//! an engine modified with `SetVariable` after `Init` is not returned to the pool. `clear_engine_pool` empties it
//! (C API `TessBaseAPIClearPersistentCache`).
pub mod adapter;
pub mod batch;
mod leptread;
pub mod osd;
mod process;
pub use process::{Chain, DocumentWriter, PageSink};

use crate::error::{Error, Result};
use crate::multilang::MultiEngine;
use crate::netinput::{Pix, Rgb};
use crate::params::Value;
use crate::preprocess::Gray;
use crate::result::{BBox, Page};
use adapter::{OutputFormat, Params, RenderPage, SourceImage, psm};
use std::collections::HashMap;
use std::io::Write;
use std::sync::{Arc, Mutex};

static STDERR_WRITER: std::sync::OnceLock<fn(&[u8])> = std::sync::OnceLock::new();

/// Routes the messages this layer writes to stderr through `f` (process-wide; the first call wins).
/// The C ABI uses it to write through the C library's `stderr` stream, as Tesseract's `fprintf(stderr)`
/// does: programs that redirect or buffer that stream (`freopen`/`setbuf`, e.g. gosseract capturing the
/// `Init` errors) then see the messages the same way.
pub fn set_stderr_writer(f: fn(&[u8])) {
    let _ = STDERR_WRITER.set(f);
}

/// Writes `bytes` to stderr (through the [`set_stderr_writer`] hook if one is set).
pub(crate) fn write_stderr(bytes: &[u8]) {
    match STDERR_WRITER.get() {
        Some(f) => f(bytes),
        None => {
            let _ = std::io::stderr().lock().write_all(bytes);
        }
    }
}

/// `eprintln!` through [`write_stderr`].
macro_rules! errln {
    ($($t:tt)*) => {{
        let mut s = format!($($t)*);
        s.push('\n');
        $crate::compat::write_stderr(s.as_bytes());
    }};
}
pub(crate) use errln;

/// Simulated Tesseract version (CLI `--version`, hOCR `ocr-system`).
pub const TESSERACT_COMPAT_VERSION: &str = "5.5.4";

/// The version on the first line of `TessVersion()` / `tesseroxide --version`: `5.5.4+tesseroxide.<crate version>`.
/// The tesseroxide part is a PEP 440 local version label / SemVer build metadata, so version parsers see
/// 5.5.4: OCRmyPDF (`packaging` with a Tesseract-specific pattern) rejects `5.5.4-tesseroxide-<v>`, and
/// SemVer would order that form before 5.5.4 (pre-release).
pub fn version_string() -> &'static str {
    concat!("5.5.4+tesseroxide.", env!("CARGO_PKG_VERSION"))
}

/// Embedded copies of the configs Tesseract ships under tessdata/configs: so that `txt`, `tsv`, ... also work
/// when there is no `configs/` in the tessdata directory (e.g. when only model files were copied). If the file
/// is found, it is used (Tesseract search order); the embedded copy is applied before the `-c` values.
const BUILTIN_CONFIGS: &[(&str, &[(&str, &str)])] = &[
    ("txt", &[("tessedit_create_txt", "1")]),
    ("tsv", &[("tessedit_create_tsv", "1")]),
    (
        "hocr",
        &[("tessedit_create_hocr", "1"), ("hocr_font_info", "0")],
    ),
    ("alto", &[("tessedit_create_alto", "1")]),
    ("page", &[("tessedit_create_page_xml", "1")]),
    ("pdf", &[("tessedit_create_pdf", "1")]),
    ("makebox", &[("tessedit_create_boxfile", "1")]),
    ("lstmbox", &[("tessedit_create_lstmbox", "1")]),
    ("wordstrbox", &[("tessedit_create_wordstrbox", "1")]),
    ("unlv", &[("tessedit_write_unlv", "1")]),
    ("quiet", &[("debug_file", "/dev/null")]),
    ("digits", &[("tessedit_char_whitelist", "0123456789-.")]),
    ("batch", &[]),
    (
        "batch.nochop",
        &[("chop_enable", "0"), ("wordrec_enable_assoc", "0")],
    ),
    ("nobatch", &[]),
];

/// Pool key: (tessdata, language, configs, -c values)
type PoolKey = (String, String, Vec<String>, Vec<(String, String)>);
/// Pooled engine + messages written during loading (also written on reuse, like Tesseract) + the initial PSM
type PoolEntry = (Box<MultiEngine>, Vec<String>, i32);
static ENGINE_POOL: Mutex<Option<HashMap<PoolKey, Vec<PoolEntry>>>> = Mutex::new(None);
/// Maximum number of engines kept in the pool per key.
const POOL_PER_KEY: usize = 8;

/// Releases all engines in the pool.
pub fn clear_engine_pool() {
    if let Ok(mut g) = ENGINE_POOL.lock() {
        *g = None;
    }
}

/// Equivalent of `TessBaseAPI`.
pub struct TessApi {
    datapath: Option<String>,
    init_lang: String,
    oem: i32,
    /// loaded languages (primary language `langs[0]`); parameters live inside per language. `Arc` so that
    /// the page-parallel batch mode ([`batch`]) can share the loaded model with its workers (read only);
    /// outside a running batch the `Arc` is unique and is mutated through [`TessApi::me_mut`].
    me: Option<Arc<MultiEngine>>,
    /// page-level parallel jobs for `ProcessPages` (1 = sequential, Tesseract behaviour; 0 = auto)
    jobs: usize,
    /// pool info: (key, load messages, initial PSM); if `dirty`, it is not returned to the pool
    pool: Option<(PoolKey, Vec<String>, i32)>,
    dirty: bool,
    /// the white/black list changed: reapplied before recognition
    charset_dirty: bool,
    /// parameters before `Init` (in Tesseract the first `Init` discards these)
    pre: Params,
    image: Option<Pix>,
    rect: Option<(usize, usize, usize, usize)>,
    source_res: i32,
    input_name: String,
    output_name: String,
    page: Option<Page>,
    /// original image for PDF (if read from a file); otherwise built from `image`
    source: Option<Arc<SourceImage>>,
    /// the original image when its pixels were handed to `image` (rebuilt on demand, see `SourceImage::split`)
    pix_source: Option<adapter::PixBackedSource>,
    /// horizontal resolution of the image (`pixGetXRes`; OSD `remove_nontext_regions`), 0 if unknown
    xres: i32,
    /// image is 1 bpp (Tesseract does not threshold binary input; raw bits)
    binary: bool,
    /// OSD (legacy `osd` language) state
    osd: osd::OsdState,
    /// tprintf messages of the last layout analysis (on an empty page Tesseract rewrites them)
    layout_msgs: Vec<String>,
}

impl Default for TessApi {
    fn default() -> Self {
        TessApi::new()
    }
}

impl Drop for TessApi {
    fn drop(&mut self) {
        self.release_engine();
    }
}

impl TessApi {
    pub fn new() -> TessApi {
        TessApi {
            datapath: None,
            init_lang: String::new(),
            oem: 3,
            me: None,
            jobs: batch::jobs_from_env().unwrap_or(1),
            pool: None,
            dirty: false,
            charset_dirty: false,
            pre: Params::default(),
            image: None,
            rect: None,
            source_res: 0,
            input_name: String::new(),
            output_name: String::new(),
            page: None,
            source: None,
            pix_source: None,
            xres: 0,
            binary: false,
            osd: osd::OsdState::default(),
            layout_msgs: Vec::new(),
        }
    }

    /// Equivalent of Tesseract `tprintf` (see the module note).
    pub fn log(&self, msg: &str) {
        self.log_bytes(msg.as_bytes())
    }

    /// [`TessApi::log`], as bytes (file names may not be UTF-8).
    pub fn log_bytes(&self, msg: &[u8]) {
        let mut line = msg.to_vec();
        line.push(b'\n');
        match self.params().str("debug_file") {
            "" => {
                write_stderr(&line);
            }
            "/dev/null" | "NUL" => {}
            f => {
                if let Ok(mut fp) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(f)
                {
                    let _ = fp.write_all(&line);
                }
            }
        }
    }

    fn release_engine(&mut self) {
        let Some(me) = self.me.take() else { return };
        let Some((key, msgs, psm0)) = self.pool.take() else {
            return;
        };
        if self.dirty {
            return;
        }
        // a unique Arc (no batch running) goes back to the pool
        let Ok(mut me) = Arc::try_unwrap(me) else {
            return;
        };
        me.set_page_seg_mode(psm0);
        if let Ok(mut g) = ENGINE_POOL.lock() {
            let v = g.get_or_insert_with(HashMap::new).entry(key).or_default();
            if v.len() < POOL_PER_KEY {
                v.push((Box::new(me), msgs, psm0));
            }
        }
    }

    // ------------------------------------------------------------ Init / parameters

    /// `TessBaseAPI::Init(datapath, language, oem, configs, vars_vec, vars_values, set_only_non_debug)`.
    /// if `oem` is not 3 (default) it is applied as `tessedit_ocr_engine_mode`; for 0/2 (legacy) tesseroxide
    /// warns and uses LSTM. On error, Tesseract messages have already been written.
    #[allow(clippy::result_unit_err)]
    pub fn init(
        &mut self,
        datapath: Option<&str>,
        language: Option<&str>,
        oem: i32,
        configs: &[String],
        vars: &[(String, String)],
    ) -> std::result::Result<(), ()> {
        self.clear();
        self.release_engine();
        let dd = crate::tessdata::resolve(datapath);
        for w in &dd.warnings {
            errln!("{w}");
        }
        self.datapath = Some(dd.path.clone());
        self.oem = oem;
        let lang = language
            .filter(|l| !l.is_empty())
            .unwrap_or("eng")
            .to_string();
        self.init_lang = lang.clone();
        // `osd` (legacy) language: if it is the primary language, OSD mode only; if a secondary language, removed from the LSTM load
        let (osd_main, osd_sub, lang) = osd::split_osd_lang(&lang);
        self.osd = osd::OsdState {
            main: osd_main,
            sub: osd_sub,
            model: None,
        };
        // configs: if the file is missing, the embedded copy (before -c)
        let mut cfgs = vec![];
        let mut all_vars: Vec<(String, String)> = vec![];
        for c in configs {
            let found =
                crate::params::resolve_config(Some(std::path::Path::new(&dd.path)), c).exists();
            match BUILTIN_CONFIGS.iter().find(|(n, _)| n == c) {
                Some((_, kv)) if !found => {
                    all_vars.extend(kv.iter().map(|(k, v)| (k.to_string(), v.to_string())))
                }
                _ => cfgs.push(c.clone()),
            }
        }
        all_vars.extend(vars.iter().cloned());
        if oem != 3 {
            all_vars.push(("tessedit_ocr_engine_mode".into(), oem.to_string()));
        }
        if oem == 0 || oem == 2 {
            errln!(
                "Warning: OEM {oem} needs the legacy engine, which tesseroxide does not have (like Tesseract built without it); using LSTM."
            );
        }
        if osd_main {
            return self.init_osd_main(&dd.path, &cfgs, &all_vars);
        }
        let key: PoolKey = (
            dd.path.clone(),
            lang.clone(),
            cfgs.clone(),
            all_vars.clone(),
        );
        let pooled = ENGINE_POOL.lock().ok().and_then(|mut g| {
            g.as_mut()
                .and_then(|m| m.get_mut(&key))
                .and_then(|v| v.pop())
        });
        let (me, msgs, psm0) = match pooled {
            Some(e) => e,
            None => {
                let (me, msgs) = adapter::load_languages(&dd.path, &lang, &cfgs, &all_vars);
                let msgs = with_tessdata_hint(msgs);
                match me {
                    Some(m) => {
                        let p0 = m.main_params().int("tessedit_pageseg_mode");
                        (Box::new(m), msgs, p0)
                    }
                    None => {
                        for m in &msgs {
                            errln!("{m}");
                        }
                        return Err(());
                    }
                }
            }
        };
        self.me = Some(Arc::from(me));
        for m in &msgs {
            self.log(m);
        }
        self.pool = Some((key, msgs, psm0));
        self.dirty = false;
        self.charset_dirty = false;
        Ok(())
    }

    /// `Init(data, data_size, language, oem, configs, vars...)`: model from memory (single language).
    #[allow(clippy::result_unit_err)]
    pub fn init_from_bytes(
        &mut self,
        data: &[u8],
        language: Option<&str>,
        configs: &[String],
        vars: &[(String, String)],
    ) -> std::result::Result<(), ()> {
        self.clear();
        self.release_engine();
        let lang = language
            .filter(|l| !l.is_empty())
            .unwrap_or("eng")
            .to_string();
        self.init_lang = lang.clone();
        // the language as given: an empty one resolves the data directory like a file-based Init
        match adapter::load_language_bytes(language.unwrap_or(""), data, configs, vars) {
            Ok((m, msgs)) => {
                self.me = Some(Arc::new(m));
                for w in &msgs {
                    self.log(w);
                }
                self.pool = None;
                self.dirty = false;
                Ok(())
            }
            Err(msgs) => {
                for w in &msgs {
                    errln!("{w}");
                }
                errln!("Tesseract couldn't load any languages!");
                Err(())
            }
        }
    }

    /// `ReadConfigFile`: into the primary language's parameters (Tesseract search order; embedded copy as fallback).
    pub fn read_config_file(&mut self, name: &str) {
        let dd = self.datapath.clone();
        let found =
            crate::params::resolve_config(dd.as_deref().map(std::path::Path::new), name).exists();
        let msgs = match (found, BUILTIN_CONFIGS.iter().find(|(n, _)| *n == name)) {
            (false, Some((_, kv))) => {
                for (k, v) in kv.iter() {
                    self.set_variable(k, v);
                }
                vec![]
            }
            _ => {
                self.mark_dirty(true);
                let p = self.params_mut();
                p.read_config_file(
                    dd.as_deref().map(std::path::Path::new),
                    name,
                    crate::params::Constraint::NonInitOnly,
                )
            }
        };
        for m in msgs {
            self.log(&m);
        }
    }

    fn mark_dirty(&mut self, charset: bool) {
        if self.me.is_some() {
            self.dirty = true;
            self.charset_dirty |= charset;
            self.page = None;
        }
    }

    fn params_mut(&mut self) -> &mut Params {
        if self.me.is_some() {
            &mut self.me_mut().unwrap().langs[0].params
        } else {
            &mut self.pre
        }
    }

    /// Mutable access to the loaded languages. The `Arc` is shared only while a page-parallel batch is
    /// running (workers hold read-only clones and are joined before `process_pages` returns), and nothing
    /// mutates the engine from inside a batch, so it is always unique here.
    fn me_mut(&mut self) -> Option<&mut MultiEngine> {
        self.me
            .as_mut()
            .map(|m| Arc::get_mut(m).expect("TessApi engine mutated while shared by a batch"))
    }

    /// `SetVariable`: unknown name -> `false`. After `Init` applied to the primary language; global (`*_VAR`) parameters
    /// are applied to all languages (Tesseract GlobalParams).
    pub fn set_variable(&mut self, name: &str, value: &str) -> bool {
        let Some(me) = self.me_mut() else {
            return self.pre.set(name, value);
        };
        let global = crate::params::find(name).is_some_and(|d| d.global);
        let ok = if global {
            let mut ok = false;
            for l in &mut me.langs {
                ok |= l.params.set(name, value);
            }
            ok
        } else {
            me.langs[0].params.set(name, value)
        };
        if ok {
            self.mark_dirty(name.starts_with("tessedit_char_"));
        }
        ok
    }

    /// `GetVariableAsString`
    pub fn get_variable(&self, name: &str) -> Option<String> {
        self.params().get_as_string(name)
    }
    /// Value with type information (`GetIntVariable` / `GetBoolVariable` / `GetDoubleVariable`).
    pub fn get_value(&self, name: &str) -> Option<&Value> {
        self.params().get(name)
    }
    /// Primary language's parameters (before Init: pending values).
    pub fn params(&self) -> &Params {
        match self.me.as_ref() {
            Some(m) => m.main_params(),
            None => &self.pre,
        }
    }
    /// `PrintVariables` (excluding the header line)
    pub fn print_variables(&self) -> String {
        self.params().print_parameters()
    }

    /// `SetPageSegMode`: only the primary language's `tessedit_pageseg_mode` value (like Tesseract).
    pub fn set_page_seg_mode(&mut self, mode: i32) {
        match self.me_mut() {
            Some(m) => m.set_page_seg_mode(mode),
            None => {
                self.pre.set("tessedit_pageseg_mode", &mode.to_string());
            }
        }
        self.page = None;
    }
    pub fn page_seg_mode(&self) -> i32 {
        self.params().int("tessedit_pageseg_mode")
    }
    /// `Oem()`: the last requested OCR engine mode.
    pub fn oem(&self) -> i32 {
        self.oem
    }

    /// `GetDatapath` (ends with a separator).
    pub fn datapath(&self) -> Option<&str> {
        self.datapath.as_deref()
    }
    /// `GetInitLanguagesAsString`
    pub fn init_languages(&self) -> &str {
        &self.init_lang
    }
    /// `GetLoadedLanguagesAsVector`
    pub fn loaded_languages(&self) -> Vec<String> {
        self.me.as_ref().map_or_else(Vec::new, |m| {
            m.langs.iter().map(|l| l.code.clone()).collect()
        })
    }
    /// `GetAvailableLanguagesAsVector`
    pub fn available_languages(&self) -> Vec<String> {
        let dd = self
            .datapath
            .clone()
            .unwrap_or_else(|| crate::tessdata::resolve(None).path);
        crate::tessdata::list_langs(&dd).unwrap_or_default()
    }
    pub fn is_initialized(&self) -> bool {
        self.me.is_some() || self.osd.main
    }
    /// Loaded languages (primary language first).
    pub fn multi(&self) -> Option<&MultiEngine> {
        self.me.as_deref()
    }

    pub fn set_input_name(&mut self, name: &str) {
        self.input_name = name.to_string();
    }
    pub fn input_name(&self) -> &str {
        &self.input_name
    }
    pub fn set_output_name(&mut self, name: &str) {
        self.output_name = name.to_string();
    }

    // ------------------------------------------------------------ image

    /// Equivalent of `SetImage(Pix*)` (the previous result and rectangle are reset).
    pub fn set_image(&mut self, pix: Pix) {
        self.xres = 0;
        self.binary = false;
        self.image = Some(pix);
        self.source = None;
        self.pix_source = None;
        self.rect = None;
        self.page = None;
    }

    /// `SetImage` with a decoded file page (`pixRead` output; `file`: the bytes of a single-page file for PDF
    /// embedding): the recognition image, resolution, binary flag and the source image for PDF output (whose
    /// pixels are shared with the recognition image when that is exact, see `SourceImage::split`).
    pub(crate) fn set_decoded_image(
        &mut self,
        image: crate::io::Image,
        file: Option<Arc<Vec<u8>>>,
    ) -> Result<()> {
        let (xres, binary) = (image.xres, image.depth == 1);
        let (pix, source) = SourceImage::split(image, file)?;
        self.set_image(pix);
        self.xres = xres;
        self.binary = binary;
        match source {
            Ok(s) => self.source = Some(Arc::new(s)),
            Err(p) => self.pix_source = Some(p),
        }
        Ok(())
    }

    /// [`TessApi::set_decoded_image`] for a page that is recognized as a whole: an image over the recognition limits
    /// is refused before its pixels are converted, after the messages `Recognize` writes first.
    pub(crate) fn set_page_image(
        &mut self,
        image: crate::io::Image,
        file: Option<Arc<Vec<u8>>>,
    ) -> Result<()> {
        if let Err(e) = adapter::check_page_size(self.main_params(), image.w, image.h) {
            self.before_recognition(true)?;
            return Err(e);
        }
        self.set_decoded_image(image, file)
    }

    /// `SetImage(imagedata, width, height, bytes_per_pixel, bytes_per_line)`:
    /// 0 = 1 bpp (MSB first, **1 = white**), 1 = gray, 3 = RGB, 4 = RGBA (alpha ignored; like Tesseract).
    pub fn set_image_raw(
        &mut self,
        data: &[u8],
        w: usize,
        h: usize,
        bytes_per_pixel: usize,
        bytes_per_line: usize,
    ) -> Result<()> {
        let pix = raw_to_pix(data, w, h, bytes_per_pixel, bytes_per_line)?;
        self.set_image(pix);
        self.binary = bytes_per_pixel == 0;
        Ok(())
    }

    /// From a file (first page) — `pixRead` + `SetImage`.
    pub fn set_image_file(&mut self, path: &str) -> Result<()> {
        let bytes = std::fs::read(path).map_err(|e| Error::Io {
            path: path.to_string(),
            source: e,
        })?;
        self.set_image_bytes(&bytes)?;
        self.input_name = path.to_string();
        Ok(())
    }

    /// From an encoded image in memory (first page).
    pub fn set_image_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        match adapter::decode_first_page(bytes)? {
            Some((image, more)) => {
                let dpi = image.yres;
                // single-page file: kept for direct PDF embedding
                self.set_decoded_image(image, (!more).then(|| Arc::new(bytes.to_vec())))?;
                if dpi > 0 {
                    self.source_res = dpi;
                }
                Ok(())
            }
            None => Err(Error::Unsupported("unknown image format".into())),
        }
    }

    pub fn image_size(&self) -> Option<(usize, usize)> {
        self.image.as_ref().map(|p| (p.w(), p.h()))
    }

    /// `SetSourceResolution`
    pub fn set_source_resolution(&mut self, ppi: i32) {
        self.source_res = ppi;
    }

    /// `SetRectangle(left, top, width, height)` — cropped to the image.
    pub fn set_rectangle(&mut self, left: i32, top: i32, width: i32, height: i32) {
        let Some((iw, ih)) = self.image_size() else {
            return;
        };
        let l = left.clamp(0, iw as i32) as usize;
        let t = top.clamp(0, ih as i32) as usize;
        let r = (left.saturating_add(width)).clamp(l as i32, iw as i32) as usize;
        let b = (top.saturating_add(height)).clamp(t as i32, ih as i32) as usize;
        self.rect = Some((l, t, r - l, b - t));
        self.page = None;
    }

    // ------------------------------------------------------------ recognition

    fn dpi(&self) -> i32 {
        let u = self.params().int("user_defined_dpi");
        if u > 0 { u } else { self.source_res }
    }

    /// `Recognize`: the result is cached (`GetUTF8Text` etc. do not recognize again).
    pub fn recognize(&mut self) -> Result<&Page> {
        if self.page.is_none() {
            let page = self.recognize_uncached(false)?;
            self.page = Some(page);
        }
        Ok(self.page.as_ref().unwrap())
    }

    /// What `Recognize` / `AnalyseLayout` do before they look at the image: the engine and image checks, the OSD model
    /// of PSM 1/12 (returned; messages if it cannot be loaded) and the `TessBaseAPI::Threshold` resolution warning.
    fn before_recognition(&mut self, has_image: bool) -> Result<Option<Arc<crate::osd::OsdCtx>>> {
        if self.me.is_none() {
            if self.osd.main {
                return Err(Error::Unsupported("the legacy engine (language 'osd') is not implemented; only OSD (psm 0) works with it".into()));
            }
            return Err(Error::InvalidInput(
                "Please call Init before attempting to recognize".into(),
            ));
        }
        if !has_image {
            return Err(Error::InvalidInput(
                "Please call SetImage before attempting recognition.".into(),
            ));
        }
        // PSM 0 is OSD only (DetectOrientationScript / GetOsdText); 1/12: OSD during layout analysis.
        let osd_ctx = match self.page_seg_mode() {
            psm::OSD_ONLY => {
                return Err(Error::Unsupported("page segmentation mode 0 (OSD only) has no recognition result; use DetectOrientationScript / GetOsdText".into()));
            }
            psm::AUTO_OSD | psm::SPARSE_TEXT_OSD => self.osd_ctx_for_layout(),
            _ => None,
        };
        // TessBaseAPI::Threshold: if there is no user dpi and the source resolution is implausible (except 0), a warning
        if let Some(w) = resolution_warning(self.params(), self.dpi()) {
            self.log(&w);
        }
        Ok(osd_ctx)
    }

    /// `layout_only`: `AnalyseLayout` instead of `Recognize` (see [`adapter::analyse_layout_page`]).
    pub(crate) fn recognize_uncached(&mut self, layout_only: bool) -> Result<Page> {
        let osd_ctx = self.before_recognition(self.image.is_some())?;
        let dpi = self.dpi();
        if self.charset_dirty {
            self.me_mut().unwrap().apply_charset_filter();
            self.charset_dirty = false;
        }
        let me = self.me.as_deref().unwrap();
        let img = self.image.as_ref().unwrap();
        if let Some((l, t, w, h)) = self.rect
            && (l, t, w, h) != (0, 0, img.w(), img.h())
            && (w == 0 || h == 0)
        {
            return Err(Error::EmptyImage { w, h });
        }
        // layout analysis tprintf messages (resolution estimate, "Empty page!!", OSD) in Tesseract order
        let msgs = crate::page::lparams::Messages::default();
        let r = if layout_only {
            adapter::analyse_layout_page(me, img, dpi, self.binary, Some(msgs.clone())).map(|r| {
                let mut p = r.page;
                p.width = img.w() as i32;
                p.height = img.h() as i32;
                p
            })
        } else {
            recognize_image(
                me,
                img,
                self.rect,
                dpi,
                osd_ctx,
                self.binary,
                None,
                &msgs,
                &self.input_name,
            )
        };
        self.layout_msgs = msgs.take();
        for m in &self.layout_msgs {
            self.log(m);
        }
        r
    }

    /// Last recognition result (if any).
    pub fn page(&self) -> Option<&Page> {
        self.page.as_ref()
    }
    /// Original image for PDF: from the file if it was read from one, otherwise built from the recognized image.
    pub fn source(&mut self) -> Option<Arc<SourceImage>> {
        if self.source.is_none() {
            self.source = self.source_for_render();
            self.pix_source = None;
        }
        self.source.clone()
    }

    /// The source image for PDF output without caching it (see [`TessApi::source`]).
    pub(crate) fn source_for_render(&self) -> Option<Arc<SourceImage>> {
        if let Some(s) = &self.source {
            return Some(s.clone());
        }
        let p = self.image.as_ref()?;
        Some(Arc::new(match &self.pix_source {
            Some(ps) => ps.rebuild(p),
            None => SourceImage::from_pix(p),
        }))
    }

    fn render_page(&self) -> RenderPage<'_> {
        RenderPage {
            page: self.page.as_ref().unwrap(),
            image_name: &self.input_name,
            source: self.source.as_deref(),
        }
    }

    /// Renders the last page in the requested format (recognizing first if needed).
    pub fn render_text(&mut self, fmt: OutputFormat, page_number: usize) -> Result<String> {
        self.recognize()?;
        adapter::render_single(fmt, &self.render_page(), page_number, self.params())
    }

    /// Full document from the last page (the bytes the CLI would write to `outputbase.<extension>`: TSV header,
    /// hOCR header/trailer included).
    pub fn render_document(&mut self, fmt: OutputFormat) -> Result<Vec<u8>> {
        self.recognize()?;
        if fmt == OutputFormat::Pdf {
            self.source();
        }
        let title = self.params().str("document_title").to_string();
        adapter::render(
            fmt,
            &[self.render_page()],
            &title,
            self.params(),
            self.datapath.as_deref(),
        )
    }

    /// `GetUTF8Text`
    pub fn utf8_text(&mut self) -> Result<String> {
        self.render_text(OutputFormat::Txt, 0)
    }
    /// `GetTSVText(page_number)` (0-based)
    pub fn tsv_text(&mut self, page_number: usize) -> Result<String> {
        self.render_text(OutputFormat::Tsv, page_number)
    }
    /// `GetHOCRText(page_number)`
    pub fn hocr_text(&mut self, page_number: usize) -> Result<String> {
        self.render_text(OutputFormat::Hocr, page_number)
    }
    /// `GetBoxText(page_number)`
    pub fn box_text(&mut self, page_number: usize) -> Result<String> {
        self.render_text(OutputFormat::Box, page_number)
    }

    /// `AllWordConfidences`
    pub fn all_word_confidences(&mut self) -> Result<Vec<i32>> {
        let p = self.recognize()?;
        Ok(words(p).map(|w| w.confidence as i32).collect())
    }

    /// `MeanTextConf`: the integer mean of the `AllWordConfidences` integers; 0 if there are no words.
    pub fn mean_text_conf(&mut self) -> Result<i32> {
        let c = self.all_word_confidences()?;
        Ok(if c.is_empty() {
            0
        } else {
            c.iter().sum::<i32>() / c.len() as i32
        })
    }

    /// `Clear`: the image and results are released (models stay).
    pub fn clear(&mut self) {
        self.image = None;
        self.rect = None;
        self.page = None;
        self.source = None;
        self.pix_source = None;
    }

    /// `End`: everything is released; a new `init` is required.
    pub fn end(&mut self) {
        self.clear();
        self.release_engine();
        self.pre = Params::default();
    }

    pub fn image(&self) -> Option<&Pix> {
        self.image.as_ref()
    }
}

/// `TessBaseAPI::Threshold` warning: no user dpi and an implausible source resolution (0 = unknown is fine).
fn resolution_warning(p: &Params, dpi: i32) -> Option<String> {
    (p.int("user_defined_dpi") == 0 && dpi != 0 && !(70..=2400).contains(&dpi))
        .then(|| format!("Warning: Invalid resolution {dpi} dpi. Using 70 instead."))
}

/// Recognition of one image (or its `rect` region, which must not be empty): layout analysis messages
/// go to `msgs`. `threads`: in-page thread budget (`None` = [`adapter::page_threads`] policy). Shared by
/// [`TessApi::recognize`] and the batch workers ([`batch`]), so both produce the same page.
#[allow(clippy::too_many_arguments)]
fn recognize_image(
    me: &MultiEngine,
    img: &Pix,
    rect: Option<(usize, usize, usize, usize)>,
    dpi: i32,
    osd_ctx: Option<Arc<crate::osd::OsdCtx>>,
    binary: bool,
    threads: Option<usize>,
    msgs: &crate::page::lparams::Messages,
    input_name: &str,
) -> Result<Page> {
    let name = Some(input_name);
    let rec = |p: &Pix| match threads {
        None => adapter::recognize_page(
            me,
            p,
            dpi,
            osd_ctx.clone(),
            binary,
            Some(msgs.clone()),
            name,
        ),
        Some(n) => adapter::recognize_page_threads(
            me,
            p,
            dpi,
            osd_ctx.clone(),
            binary,
            Some(msgs.clone()),
            n,
            name,
        ),
    };
    let r = match rect {
        Some((l, t, w, h)) if (l, t, w, h) != (0, 0, img.w(), img.h()) => {
            let sub = crop_pix(img, l, t, w, h);
            rec(&sub).map(|r| {
                let mut p = r.page;
                shift_page(&mut p, l as i32, t as i32);
                p.rect = Some(BBox {
                    left: l as i32,
                    top: t as i32,
                    right: (l + w) as i32,
                    bottom: (t + h) as i32,
                });
                p
            })
        }
        _ => rec(img).map(|r| r.page),
    };
    let mut page = r?;
    page.width = img.w() as i32;
    page.height = img.h() as i32;
    if page.dpi == 0 {
        page.dpi = dpi;
    }
    Ok(page)
}

/// Error text: for `Unsupported`/`InvalidInput`/`Png`/`Model`, only the inner message (Tesseract-style
/// English output; without `Display`'s Turkish prefix).
pub fn err_msg(e: &Error) -> String {
    match e {
        Error::Unsupported(m) | Error::InvalidInput(m) | Error::Png(m) | Error::Model(m) => {
            m.clone()
        }
        e => e.to_string(),
    }
}

/// Writes the TESSDATA_PREFIX hint after Tesseract's "Error opening data file X" line
/// (`TessdataManager::Init`); appended if it is not in the engine's message list.
pub(crate) fn with_tessdata_hint(msgs: Vec<String>) -> Vec<String> {
    const HINT: &str = "Please make sure the TESSDATA_PREFIX environment variable is set to your \"tessdata\" directory.";
    let mut out: Vec<String> = Vec::with_capacity(msgs.len() + 2);
    let mut it = msgs.into_iter().peekable();
    while let Some(m) = it.next() {
        let open_err = m.starts_with("Error opening data file");
        out.push(m);
        if open_err && it.peek().map(|s| s.as_str()) != Some(HINT) {
            out.push(HINT.to_string());
        }
    }
    out
}

fn words(p: &Page) -> impl Iterator<Item = &crate::result::WordResult> {
    p.blocks
        .iter()
        .flat_map(|b| b.paragraphs.iter())
        .flat_map(|pa| pa.lines.iter())
        .flat_map(|l| l.words.iter())
}

/// `strerror` text ("No such file or directory"), without Rust's " (os error N)" suffix.
pub fn io_strerror(e: &std::io::Error) -> String {
    let s = e.to_string();
    match s.find(" (os error") {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

/// Raw buffer -> Pix (Tesseract `ImageThresholder::SetImage(const unsigned char*...)`). An image over Leptonica's
/// size limits is an error (Tesseract does not check the result of its `pixCreate`).
pub fn raw_to_pix(data: &[u8], w: usize, h: usize, bpp: usize, bpl: usize) -> Result<Pix> {
    if w == 0 || h == 0 {
        return Err(Error::EmptyImage { w, h });
    }
    // bytes per row, depth of the Leptonica image, bytes per pixel of the result
    let (row_need, depth, channels) = match bpp {
        0 => (w.div_ceil(8), 1, 1),
        1 => (w, 8, 1),
        3 | 4 => (w.saturating_mul(bpp), 32, 3),
        _ => {
            return Err(Error::InvalidInput(format!(
                "Cannot convert RAW image to Pix with bpp = {}",
                bpp * 8
            )));
        }
    };
    let need = bpl.checked_mul(h - 1).and_then(|n| n.checked_add(row_need));
    if bpl < row_need || need.is_none_or(|n| data.len() < n) {
        return Err(Error::InvalidInput(format!(
            "image buffer too small: {} bytes for {w}x{h}, {bpp} bytes/pixel, {bpl} bytes/line",
            data.len()
        )));
    }
    crate::io::check_pix_create("image", w, h, depth)?;
    crate::io::check_converted(w, h, channels)?;
    let row = |y: usize| &data[y * bpl..y * bpl + row_need];
    Ok(match bpp {
        0 => {
            let mut v = crate::io::try_zeroed("image", w * h)?;
            for y in 0..h {
                let r = row(y);
                for x in 0..w {
                    // bit 1 = white (the bit is cleared in Leptonica)
                    v[y * w + x] = if r[x / 8] & (0x80 >> (x % 8)) != 0 {
                        255
                    } else {
                        0
                    };
                }
            }
            Pix::Gray(Gray { w, h, data: v })
        }
        1 => {
            let mut v = crate::io::try_with_capacity("image", w * h)?;
            for y in 0..h {
                v.extend_from_slice(row(y));
            }
            Pix::Gray(Gray { w, h, data: v })
        }
        _ => {
            let mut v = crate::io::try_with_capacity("image", w * h * 3)?;
            for y in 0..h {
                for px in row(y).chunks_exact(bpp) {
                    v.extend_from_slice(&px[..3]);
                }
            }
            collapse_rgb(Rgb { w, h, data: v })
        }
    })
}

/// gray if r==g==b (same reduction as image.rs; the result is bit-exact).
fn collapse_rgb(c: Rgb) -> Pix {
    if c.data.chunks_exact(3).all(|p| p[0] == p[1] && p[1] == p[2]) {
        Pix::Gray(Gray {
            w: c.w,
            h: c.h,
            data: c.data.iter().step_by(3).copied().collect(),
        })
    } else {
        Pix::Rgb(c)
    }
}

fn crop_pix(p: &Pix, l: usize, t: usize, w: usize, h: usize) -> Pix {
    match p {
        Pix::Gray(g) => Pix::Gray(g.crop(l, t, w, h)),
        Pix::Rgb(c) => {
            let mut v = Vec::with_capacity(w * h * 3);
            for y in t..t + h {
                v.extend_from_slice(&c.data[(y * c.w + l) * 3..(y * c.w + l + w) * 3]);
            }
            Pix::Rgb(Rgb { w, h, data: v })
        }
    }
}

fn shift_page(p: &mut Page, dx: i32, dy: i32) {
    let sh = |b: &mut BBox| {
        b.left += dx;
        b.right += dx;
        b.top += dy;
        b.bottom += dy;
    };
    for b in &mut p.blocks {
        sh(&mut b.bbox);
        for pa in &mut b.paragraphs {
            sh(&mut pa.bbox);
            for l in &mut pa.lines {
                sh(&mut l.bbox);
                l.baseline_offset += dy as f32 - l.baseline_slope * dx as f32;
                let shb = |b: &mut Option<[i32; 4]>| {
                    if let Some(v) = b {
                        *v = [v[0] + dx, v[1] + dy, v[2] + dx, v[3] + dy];
                    }
                };
                shb(&mut l.baseline);
                for w in &mut l.words {
                    sh(&mut w.bbox);
                    shb(&mut w.baseline);
                    for s in &mut w.symbols {
                        sh(&mut s.bbox);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_formats() {
        // 1 bpp: 1 = white
        let p = raw_to_pix(&[0b1000_0000, 0], 2, 2, 0, 1).unwrap();
        match p {
            Pix::Gray(g) => assert_eq!(g.data, vec![255, 0, 0, 0]),
            _ => panic!(),
        }
        // RGBA: alpha ignored, gray reduction
        let p = raw_to_pix(&[7, 7, 7, 0, 9, 9, 9, 255], 2, 1, 4, 8).unwrap();
        match p {
            Pix::Gray(g) => assert_eq!(g.data, vec![7, 9]),
            _ => panic!(),
        }
        assert!(raw_to_pix(&[0; 3], 2, 2, 1, 2).is_err());
        assert!(raw_to_pix(&[0; 8], 2, 2, 2, 4).is_err());
    }

    /// `SetImage` with sizes no Leptonica image can have, or whose result is too large.
    #[test]
    fn raw_size_limits() {
        let e = |data: &[u8], w, h, bpp, bpl| {
            let r = raw_to_pix(data, w, h, bpp, bpl);
            err_msg(&r.map(|_| ()).unwrap_err())
        };
        // 32 bpp rows of 2^24 words
        let data = vec![0; 1 << 26];
        let m = e(&data, 1 << 24, 1, 4, 1 << 26);
        assert!(m.contains("wpl >= 2^24"), "{m}");
        let m = e(&data, 1 << 24, 1, 3, 1 << 26);
        assert!(m.contains("wpl >= 2^24"), "{m}");
        // 1 bpp: the result is 8 times as large
        let data = vec![0; 8192 * 32768];
        let m = e(&data, 65536, 32768, 0, 8192);
        assert!(m.contains("2^31 bytes or more"), "{m}");
        // sizes that overflow
        for (w, h, bpl) in [
            (2, usize::MAX, usize::MAX),
            (usize::MAX, 1, usize::MAX),
            (1 << 31, 1 << 31, 1 << 33),
        ] {
            let m = e(&[0; 8], w, h, 3, bpl);
            assert!(m.contains("image buffer too small"), "{m}");
        }
    }

    #[test]
    fn params_and_hint() {
        // SetVariable before Init goes to the pending parameters
        let mut api = TessApi::new();
        assert!(api.set_variable("tessedit_create_tsv", "1"));
        assert!(!api.set_variable("no_such_param", "1"));
        assert!(api.params().bool("tessedit_create_tsv"));
        assert_eq!(api.requested_formats(), vec![OutputFormat::Tsv]);
        assert_eq!(
            version_string(),
            concat!("5.5.4+tesseroxide.", env!("CARGO_PKG_VERSION"))
        );
        let m = with_tessdata_hint(vec![
            "Error opening data file /x/zzz.traineddata".into(),
            "Failed loading language 'zzz'".into(),
        ]);
        assert_eq!(m.len(), 3);
        assert!(m[1].starts_with("Please make sure"));
    }
}
