// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/api/baseapi.cpp, src/ccmain/osdetect.cpp, src/api/renderer.cpp
//   (C) Copyright 2006, Google Inc.
//   (C) Copyright 2008, Google Inc.
//   (C) Copyright 2011, Google Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! The orientation and script detection (OSD) part of `TessApi`: initialization with `-l osd` (legacy
//! `osd.traineddata`), `TessBaseAPI::DetectOS` / `DetectOrientationScript` / `GetOsdText`, the CLI's PSM 0
//! `ProcessPages` path (`TessOsdRenderer`: `outputbase.osd` or stdout), and the OSD context given to page
//! layout in PSM 1/12 (`osd_tesseract_`: `osd.traineddata` from tessdata, allowed scripts from the recognition languages).
//!
//! Tesseract behaviors:
//! - `-l osd` (main language): OSD only; recognition requires the legacy engine (absent in tesseroxide).
//! - `-l eng --psm 0`: CLI "Error, OSD requires a model for the legacy engine" ([`TessApi::any_tess_lang`]).
//! - `-l eng+osd --psm 0`: since the main language is LSTM the classifier stays empty; if there are enough blobs Tesseract
//!   throws `std::out_of_range` (CLI "exception: vector"); tesseroxide returns `Error::Panic("vector")`.
use super::TessApi;
use crate::Pix;
use crate::error::{Error, Result};
use crate::osd::{OsdCtx, OsdModel, OsdParams, OsdResult};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// OSD state (per `Init`).
#[derive(Clone, Default)]
pub struct OsdState {
    /// main language is `osd`
    pub main: bool,
    /// `osd` was requested as a sub-language (excluded from the LSTM load)
    pub sub: bool,
    /// the model loaded while the main language is `osd`
    pub model: Option<Arc<OsdModel>>,
}

/// Separates `osd` from the `-l` string: (is the main language osd, is it present as a sub-language, LSTM languages).
pub fn split_osd_lang(lang: &str) -> (bool, bool, String) {
    let parts: Vec<&str> = lang.split('+').filter(|s| !s.is_empty()).collect();
    let main = parts.first() == Some(&"osd");
    let sub = !main && parts.contains(&"osd");
    let rest: Vec<&str> = parts.iter().copied().filter(|&p| p != "osd").collect();
    let rest = if rest.is_empty() {
        lang.to_string()
    } else {
        rest.join("+")
    };
    (main, sub, rest)
}

/// In-process `osd.traineddata` cache (path -> model).
static OSD_CACHE: Mutex<Option<HashMap<PathBuf, Arc<OsdModel>>>> = Mutex::new(None);

/// Loads `<datapath>/osd.traineddata` (from the cache). Error: Tesseract's loading messages.
pub fn load_osd_model(datapath: &str) -> std::result::Result<Arc<OsdModel>, Vec<String>> {
    let path = Path::new(datapath).join("osd.traineddata");
    if let Some(m) = OSD_CACHE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().and_then(|c| c.get(&path).cloned()))
    {
        return Ok(m);
    }
    let fail = |extra: Option<String>| {
        let mut v = vec![];
        if !path.exists() {
            v.push(format!("Error opening data file {}", path.display()));
            v.push("Please make sure the TESSDATA_PREFIX environment variable is set to your \"tessdata\" directory.".into());
        }
        // Tesseract 5.5.4's own messages for a rejected component come before "Failed loading language"
        let tess = extra.as_deref().and_then(|e| {
            crate::osd::model::tesseract_load_messages(e, &path.display().to_string())
        });
        let known = tess.is_some();
        v.extend(tess.into_iter().flatten());
        v.push("Failed loading language 'osd'".into());
        if !known {
            v.extend(extra);
        }
        v
    };
    let bytes = std::fs::read(&path).map_err(|_| fail(None))?;
    let m = Arc::new(OsdModel::from_bytes(&bytes).map_err(|e| fail(Some(e)))?);
    if let Ok(mut g) = OSD_CACHE.lock() {
        g.get_or_insert_with(HashMap::new).insert(path, m.clone());
    }
    Ok(m)
}

/// `ImageThresholder::ThresholdToPix`: the message for an image over 32767 pixels per side, which fails there.
pub(super) fn too_large(w: usize, h: usize) -> Option<String> {
    (w.max(h) > i16::MAX as usize).then(|| format!("Image too large: ({w}, {h})"))
}

impl TessApi {
    /// `Init` with main language `osd`: parameters from `osd.traineddata` (+ configs, `-c`), no LSTM engine.
    pub(super) fn init_osd_main(
        &mut self,
        datapath: &str,
        configs: &[String],
        vars: &[(String, String)],
    ) -> std::result::Result<(), ()> {
        let path = Path::new(datapath).join("osd.traineddata");
        match load_osd_model(datapath) {
            Ok(m) => {
                let bytes = std::fs::read(&path).unwrap_or_default();
                let (p, warn) = crate::params::lang_params(
                    &bytes,
                    None,
                    Some(Path::new(datapath)),
                    configs,
                    vars,
                );
                for w in &warn {
                    self.log(w);
                }
                self.pre = p;
                self.osd.model = Some(m);
                self.pool = None;
                self.dirty = false;
                Ok(())
            }
            Err(msgs) => {
                for m in &msgs {
                    super::errln!("{m}");
                }
                super::errln!("Tesseract couldn't load any languages!");
                self.osd = OsdState::default();
                Err(())
            }
        }
    }

    /// Horizontal resolution of the image (Leptonica `pixGetXRes`; after `SetImage(Pix*)`). OSD's
    /// line-finding resolution comes from this.
    pub fn set_image_xres(&mut self, xres: i32) {
        self.xres = xres;
    }

    /// Is the image 1 bpp (after `SetImage(Pix*)`; Tesseract does not threshold binary input).
    pub fn set_image_binary(&mut self, binary: bool) {
        self.binary = binary;
    }

    /// `Tesseract::AnyTessLang`: is there a language with the legacy (OSD) model loaded (CLI PSM 0 check).
    pub fn any_tess_lang(&self) -> bool {
        self.osd.main || self.osd.sub
    }

    fn osd_params(&self) -> OsdParams {
        let p = self.params();
        OsdParams {
            min_characters_to_try: p.int("min_characters_to_try"),
            min_orientation_margin: p.double("min_orientation_margin"),
        }
    }

    /// PSM 1/12: the OSD context to be given to page layout (`FindLines`'s `osd_tesseract_` setup).
    /// If the model cannot be loaded a Tesseract warning is written and processing continues without OSD.
    pub(super) fn osd_ctx_for_layout(&mut self) -> Option<Arc<OsdCtx>> {
        let me = self.me.as_ref()?;
        let datapath = self.datapath.clone().unwrap_or_default();
        match load_osd_model(&datapath) {
            Ok(model) => {
                // AddAllScriptsConverted(unicharset) + sub-languages
                let mut allowed = vec![];
                for l in &me.langs {
                    let names: Vec<&str> = l.engine.model.unicharset.scripts().collect();
                    allowed.extend(model.allowed_scripts(names));
                }
                let params = self.osd_params();
                Some(Arc::new(OsdCtx {
                    model,
                    allowed_scripts: allowed,
                    params,
                }))
            }
            Err(msgs) => {
                for m in &msgs {
                    self.log(m);
                }
                self.log("Tesseract couldn't load any languages!");
                self.log("Warning: Auto orientation and script detection requested, but osd language failed to load");
                None
            }
        }
    }

    /// PSM 0 `ProcessPage` -> `FindLines` -> `SegmentPage` -> `AutoPageSeg(PSM_OSD_ONLY)`: the resolution estimate and
    /// `os_detect_blobs` messages are written (the result is unused; orientation is also computed by `GetOsdText`).
    fn osd_layout_pass(&self) {
        let Some(img) = self.image.as_ref() else {
            return;
        };
        let img = self.osd_region(img);
        // SegmentPage reads a UNLV zone file in PSM 0 too (whatever the OSD model); with zones it runs
        // PSM_SINGLE_BLOCK (no OSD pass)
        if let Some((msg, zones)) = crate::page::uzn::segment_page_zones(
            Some(&self.input_name),
            crate::page::textord::psm::OSD_ONLY,
            img.h() as i32,
        ) {
            self.log(&msg);
            if !zones.is_empty() {
                return;
            }
        }
        let Some(model) = self.osd.model.clone() else {
            return;
        };
        let mut opt = crate::page::api::PageOptions::from_params(self.params(), self.dpi());
        opt.threshold.binary_input = self.binary;
        let edpi = crate::page::thresh::effective_dpi(opt.source_dpi, opt.user_dpi);
        let bin = crate::page::thresh::threshold(&img, edpi, &opt.threshold);
        let msgs = crate::page::lparams::Messages::default();
        let mut lp = crate::page::lparams::LayoutParams::from_params(self.params());
        // osd_tess == this: scripts are not restricted
        lp.osd = Some(Arc::new(OsdCtx {
            model,
            allowed_scripts: vec![],
            params: self.osd_params(),
        }));
        lp.messages = Some(msgs.clone());
        let _ = crate::page::api::segment_page(
            &bin,
            edpi,
            crate::page::textord::psm::OSD_ONLY,
            false,
            &lp,
        );
        for m in msgs.take() {
            self.log(&m);
        }
    }

    /// The part of the image OSD works on: the rectangle, if one is set.
    fn osd_region<'a>(&self, img: &'a Pix) -> Cow<'a, Pix> {
        match self.rect {
            Some((l, t, w, h)) if (l, t, w, h) != (0, 0, img.w(), img.h()) => {
                Cow::Owned(super::crop_pix(img, l, t, w, h))
            }
            _ => Cow::Borrowed(img),
        }
    }

    /// `TessBaseAPI::Threshold` warning (if the source resolution is implausible, except 0).
    pub(super) fn threshold_warning(&self) {
        let dpi = self.dpi();
        if self.params().int("user_defined_dpi") == 0 && dpi != 0 && !(70..=2400).contains(&dpi) {
            self.log(&format!(
                "Warning: Invalid resolution {dpi} dpi. Using 70 instead."
            ));
        }
    }

    /// `TessBaseAPI::DetectOrientationScript`: `Ok(None)` = not enough characters (Tesseract `false`).
    /// `Unsupported` if the main language is not `osd` and `osd` is not a sub-language (no legacy model).
    pub fn detect_orientation_script(&mut self) -> Result<Option<OsdResult>> {
        let Some(img) = self.image.as_ref() else {
            return Err(Error::InvalidInput(
                "Please call SetImage before attempting recognition.".into(),
            ));
        };
        if !self.is_initialized() {
            return Err(Error::InvalidInput(
                "Please call Init before attempting to recognize".into(),
            ));
        }
        self.threshold_warning();
        let img = self.osd_region(img);
        if let Some(m) = too_large(img.w(), img.h()) {
            self.log(&m);
            return Ok(None);
        }
        let dpi = self.dpi();
        let mut opt = crate::page::api::PageOptions::from_params(self.params(), dpi);
        opt.threshold.binary_input = self.binary;
        let edpi = crate::page::thresh::effective_dpi(opt.source_dpi, opt.user_dpi);
        let bin = crate::page::thresh::threshold(&img, edpi, &opt.threshold);
        let params = self.osd_params();
        let det = match self.osd.model.clone() {
            Some(model) => {
                crate::osd::orientation_and_script_detection(&model, &bin, self.xres, &params)?
            }
            None if self.osd.sub => {
                // main language LSTM: classifier empty -> every blob is a speckle option (script -1)
                let pb = crate::osd::prepare_page_blobs(&bin, self.xres);
                for m in &pb.messages {
                    self.log(m.trim_end());
                }
                let n = crate::osd::os_detect_filter(&pb.heap, &[pb.to_block]).len() as i32;
                if n.min(5 * params.min_characters_to_try) < params.min_characters_to_try / 2 {
                    self.log("Too few characters. Skipping this page");
                    return Ok(None);
                }
                return Err(Error::Panic("vector".into()));
            }
            None => {
                return Err(Error::Unsupported(
                    "OSD requires a model for the legacy engine".into(),
                ));
            }
        };
        for m in &det.messages {
            self.log(m.trim_end());
        }
        if det.blobs_evaluated == 0 {
            return Ok(None);
        }
        let model = self.osd.model.as_ref().unwrap();
        Ok(Some(OsdResult::from_osr(model, &det.osr)))
    }

    /// `TessBaseAPI::GetOsdText(page_number)`; `Ok(None)` = OSD failed (Tesseract `nullptr`).
    pub fn osd_text(&mut self, page_number: i32) -> Result<Option<String>> {
        Ok(self
            .detect_orientation_script()?
            .map(|r| r.to_tesseract_text(page_number)))
    }

    /// CLI PSM 0 `ProcessPages` (`TessOsdRenderer`): for each page `GetOsdText(page number)` is
    /// appended to `outputbase.osd` (or to stdout if `-`/`stdout`). Stops at a failing page and
    /// returns `false` (the caller writes "Error during processing."). `Err`: Tesseract exception.
    pub fn process_pages_osd(&mut self, filename: &str, outputbase: &str) -> Result<bool> {
        let stdout = outputbase == "-" || outputbase == "stdout";
        let out: Option<Box<dyn std::io::Write>> = if stdout {
            Some(Box::new(std::io::stdout()))
        } else {
            std::fs::File::create(format!("{outputbase}.osd"))
                .ok()
                .map(|f| Box::new(f) as Box<dyn std::io::Write>)
        };
        let mut sink = OsdSink {
            out,
            imagenum: 0,
            err: None,
        };
        let ok = self.process_pages_sink(filename, &mut sink);
        match sink.err {
            Some(e) => Err(e),
            None => Ok(ok),
        }
    }
}

/// `TessOsdRenderer`
struct OsdSink {
    out: Option<Box<dyn std::io::Write>>,
    imagenum: i32,
    /// Tesseract exception (returned to the caller as `Err`)
    err: Option<Error>,
}

impl super::PageSink for OsdSink {
    fn begin_document(&mut self, _api: &mut TessApi) -> bool {
        self.out.is_some()
    }
    fn add_image(&mut self, api: &mut TessApi) -> bool {
        // ProcessPage: FindLines' thresholding (result unused), then AddImage -> GetOsdText(imagenum)
        api.threshold_warning();
        api.osd_layout_pass();
        let n = self.imagenum;
        self.imagenum += 1;
        match api.osd_text(n) {
            Ok(Some(t)) => {
                let Some(o) = self.out.as_mut() else {
                    return false;
                };
                o.write_all(t.as_bytes()).and_then(|_| o.flush()).is_ok()
            }
            Ok(None) => false,
            Err(e) => {
                self.err = Some(e);
                false
            }
        }
    }
    fn end_document(&mut self, _api: &mut TessApi) -> bool {
        self.out.is_some()
    }
}
