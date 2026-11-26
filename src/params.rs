// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/ccutil/params.cpp, src/ccutil/params.h, src/ccmain/tessedit.cpp
//   (C) Copyright 1991, Hewlett-Packard Ltd.
//   (C) Copyright 1992, Hewlett-Packard Ltd.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! Tesseract parameters (roadmap 3.6).
//!
//! - Type-aware registration: all `*_VAR` / `*_MEMBER` parameters of Tesseract 5.5.4 (name, type, default,
//!   description) are in `params_table.rs`; the table is generated from source with `ref/lang/gen_params.py` and its order
//!   is the registration order of `tesseract --print-parameters`.
//! - `ParamUtils::SetParam` semantics are bit-exact: a string parameter may take an empty value; integer/decimal
//!   are parsed with the rules of `std::stringstream >>` (libc++) (an invalid value becomes 0!), a boolean value
//!   looks only at the first character (`TtYy1` / `FfNn0`).
//! - Config files: `ParamUtils::ReadParamsFromFp` (lines starting with `#`, `\r`, `\n` are skipped; the name up to the first
//!   space/tab, the value up to end of line with leading spaces skipped — trailing spaces are preserved)
//!   and the `Tesseract::read_config_file` search order (`<datadir>/configs/`, `<datadir>/tessconfigs/`, name).
//! - `print_parameters`: `ParamUtils::PrintParams` format (`name\tvalue\tdescription`, decimals with `%g`).
//! - Engine wiring: [`Params::line_options`] (`engine::Options`), [`load_engine`] (user
//!   dictionaries, `lstm_use_matrix`), [`apply_charset_filter`] (whitelist/blacklist), [`interword_spaces`]
//!   (`preserve_interword_spaces`).
//! - `load_system_dawg` / `load_punc_dawg` / `load_number_dawg`: in Tesseract 5.5.4 the LSTM dictionary
//!   is built with `new Dict(&ccutil_)` using LSTMRecognizer's OWN parameters and only `user_words_*` /
//!   `user_patterns_*` are copied from the Tesseract parameters (`LoadDictionary` -> `ResetFrom`). Therefore
//!   `-c load_system_dawg=0` does NOT affect the LSTM path (verified with the CLI: output byte-for-byte identical to the default);
//!   tesseroxide does not apply it either (classified as legacy). The `Dict::load_selected` API can additionally be used.
//!
//! In Tesseract global (`*_VAR`) parameters are shared by all languages, member (`*_MEMBER`) parameters are per
//! language; see `multilang::MultiEngine::load`.
use crate::beam::Word;
use crate::dict::{DawgSelection, Dict, StopperParams, UserDicts};
use crate::engine::{Engine, Options};
use crate::error::{Error, Result};
use crate::model::{TESSDATA_LSTM_UNICHARSET, split_traineddata};
use crate::unichar::UnicharsetExt;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[path = "params_table.rs"]
mod table;

/// TessdataType TESSDATA_LANG_CONFIG (the language config inside traineddata)
pub const TESSDATA_LANG_CONFIG: usize = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamType {
    Int,
    Bool,
    Str,
    Double,
}

/// A parameter declaration (from the Tesseract source).
#[derive(Debug)]
pub struct ParamDef {
    pub name: &'static str,
    pub ty: ParamType,
    /// default value in `print-parameters` format
    pub default: &'static str,
    pub desc: &'static str,
    /// source file where it is declared (relative to ref/tesseract/src)
    pub file: &'static str,
    /// `*_INIT_MEMBER`: settable only at initialization
    pub init_only: bool,
    /// `*_VAR` (global; shared by all languages)
    pub global: bool,
}

impl ParamDef {
    /// Param::is_debug: the name contains "debug" or "display"
    pub fn is_debug(&self) -> bool {
        self.name.contains("debug") || self.name.contains("display")
    }
    /// support status in tesseroxide
    pub fn support(&self) -> Support {
        support_of(self)
    }
}

/// The parameter's status in tesseroxide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// applied in tesseroxide with the same effect as Tesseract
    Supported,
    /// the value is stored and read through [`Params`]; the named module applies its effect
    /// ("layout" page layout/binarization, "render" output renderers, "cli" command line/input-output)
    Delegated(&'static str),
    /// accepted, no effect: used only in the legacy engine (OEM 0)
    Legacy,
    /// accepted, no effect: debugging/display
    Debug,
}

/// Value
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Int(i32),
    Bool(bool),
    Str(String),
    Double(f64),
}

impl Value {
    fn parse_default(ty: ParamType, s: &str) -> Value {
        match ty {
            ParamType::Int => Value::Int(s.parse().unwrap_or(0)),
            ParamType::Bool => Value::Bool(s == "1"),
            ParamType::Str => Value::Str(s.to_string()),
            ParamType::Double => Value::Double(s.parse().unwrap_or(0.0)),
        }
    }
    /// ParamUtils::PrintParams / GetParamAsString format
    pub fn to_tess_string(&self) -> String {
        match self {
            Value::Int(v) => v.to_string(),
            Value::Bool(b) => {
                if *b {
                    "1".into()
                } else {
                    "0".into()
                }
            }
            Value::Str(s) => s.clone(),
            Value::Double(d) => fmt_g(*d),
        }
    }
}

/// All parameter definitions (in print-parameters order).
pub fn defs() -> &'static [ParamDef] {
    table::TABLE
}

fn index() -> &'static HashMap<&'static str, usize> {
    static IDX: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
    IDX.get_or_init(|| {
        table::TABLE
            .iter()
            .enumerate()
            .map(|(i, d)| (d.name, i))
            .collect()
    })
}

/// Definition by name
pub fn find(name: &str) -> Option<&'static ParamDef> {
    index().get(name).map(|&i| &table::TABLE[i])
}

// ---------------------------------------------------------------- support classification
/// the ones tesseroxide implements directly (params/dict/beam/multilang; `preserve_interword_spaces` and
/// `lstm_rating_coefficient` are fed to the output side through helper functions).
const SUPPORTED: &[&str] = &[
    "tessedit_char_whitelist",
    "tessedit_char_blacklist",
    "tessedit_char_unblacklist",
    "preserve_interword_spaces",
    "user_words_file",
    "user_words_suffix",
    "user_patterns_file",
    "user_patterns_suffix",
    "lstm_use_matrix",
    "lstm_choice_mode",
    "lstm_choice_iterations",
    "lstm_rating_coefficient",
    "invert_threshold",
    "tessedit_do_invert",
    "tessedit_load_sublangs",
    "tessedit_ocr_engine_mode",
    "classify_max_rating_ratio",
    "classify_max_certainty_margin",
    "stopper_nondict_certainty_base",
    "stopper_smallword_size",
    "stopper_certainty_per_char",
    "stopper_no_acceptable_choices",
    "tessedit_write_params_to_file",
];
const RENDER: &[&str] = &[
    "tessedit_create_txt",
    "tessedit_create_hocr",
    "tessedit_create_alto",
    "tessedit_create_page_xml",
    "tessedit_create_lstmbox",
    "tessedit_create_tsv",
    "tessedit_create_wordstrbox",
    "tessedit_create_pdf",
    "tessedit_create_boxfile",
    "tessedit_write_unlv",
    "textonly_pdf",
    "hocr_font_info",
    "hocr_char_boxes",
    "page_separator",
    "page_xml_polygon",
    "page_xml_level",
    "document_title",
    "include_page_breaks",
    "jpg_quality",
    "tessedit_write_block_separators",
    "tessedit_write_rep_codes",
];
const CLI: &[&str] = &[
    "stream_filelist",
    "curl_timeout",
    "curl_cookiefile",
    "tessedit_page_number",
    "tessedit_write_images",
    "debug_file",
    "log_level",
    "dotproduct",
    "tessedit_parallelize",
    "tessedit_init_config_only",
];
const LAYOUT: &[&str] = &[
    "tessedit_pageseg_mode",
    "user_defined_dpi",
    "min_characters_to_try",
    "min_orientation_margin",
    "paragraph_text_based",
    "tessedit_dump_pageseg_images",
    "tessedit_image_border",
    "min_sane_x_ht_pixels",
    "pageseg_devanagari_split_strategy",
    "ocr_devanagari_split_strategy",
    "poly_allow_detailed_fx",
    "poly_wide_objects_better",
    "tessedit_train_line_recognizer",
];

fn support_of(d: &ParamDef) -> Support {
    let n = d.name;
    if SUPPORTED.contains(&n) {
        Support::Supported
    } else if d.is_debug()
        || n.starts_with("editor_")
        || n.contains("_show_")
        || n.starts_with("test_pt")
    {
        Support::Debug
    } else if RENDER.contains(&n) {
        Support::Delegated("render")
    } else if CLI.contains(&n) {
        Support::Delegated("cli")
    } else if LAYOUT.contains(&n)
        || d.file.starts_with("textord/")
        || n.starts_with("textord_")
        || n.starts_with("thresholding_")
        || n.starts_with("pageseg_")
    {
        Support::Delegated("layout")
    } else {
        Support::Legacy
    }
}

// ---------------------------------------------------------------- value set
/// SetParam constraint (params.h SetParamConstraint)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Constraint {
    None,
    DebugOnly,
    NonDebugOnly,
    NonInitOnly,
}

/// Parameter values of a Tesseract instance (language).
#[derive(Clone, Debug)]
pub struct Params {
    vals: Vec<Value>,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            vals: table::TABLE
                .iter()
                .map(|d| Value::parse_default(d.ty, d.default))
                .collect(),
        }
    }
}

impl Params {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        index().get(name).map(|&i| &self.vals[i])
    }

    /// ParamUtils::GetParamAsString
    pub fn get_as_string(&self, name: &str) -> Option<String> {
        self.get(name).map(Value::to_tess_string)
    }

    /// Integer parameter (0 if absent or of a different type)
    pub fn int(&self, name: &str) -> i32 {
        if let Some(Value::Int(v)) = self.get(name) {
            *v
        } else {
            0
        }
    }
    pub fn bool(&self, name: &str) -> bool {
        matches!(self.get(name), Some(Value::Bool(true)))
    }
    pub fn double(&self, name: &str) -> f64 {
        if let Some(Value::Double(v)) = self.get(name) {
            *v
        } else {
            0.0
        }
    }
    pub fn str(&self, name: &str) -> &str {
        if let Some(Value::Str(v)) = self.get(name) {
            v
        } else {
            ""
        }
    }

    /// ParamUtils::SetParam (unconstrained). Returns: whether the parameter was found.
    pub fn set(&mut self, name: &str, value: &str) -> bool {
        self.set_with(name, value, Constraint::None)
    }

    /// ParamUtils::SetParam
    pub fn set_with(&mut self, name: &str, value: &str, c: Constraint) -> bool {
        // C string: ends at the first NUL
        let value = value.split('\0').next().unwrap_or("");
        let Some(&i) = index().get(name) else {
            return false;
        };
        let d = &table::TABLE[i];
        let ok = match c {
            Constraint::None => true,
            Constraint::DebugOnly => d.is_debug(),
            Constraint::NonDebugOnly => !d.is_debug(),
            Constraint::NonInitOnly => !d.init_only,
        };
        match d.ty {
            ParamType::Str => {
                if ok {
                    self.vals[i] = Value::Str(value.to_string());
                }
                return true;
            }
            _ if value.is_empty() => return false,
            ParamType::Int => {
                if ok {
                    let v = parse_cxx_int(value);
                    if v != i32::MIN {
                        self.vals[i] = Value::Int(v);
                    }
                }
            }
            ParamType::Bool => {
                if ok {
                    match value.as_bytes()[0] {
                        b'T' | b't' | b'Y' | b'y' | b'1' => self.vals[i] = Value::Bool(true),
                        b'F' | b'f' | b'N' | b'n' | b'0' => self.vals[i] = Value::Bool(false),
                        _ => {}
                    }
                }
            }
            ParamType::Double => {
                if ok {
                    let v = parse_cxx_double(value);
                    if !v.is_nan() {
                        self.vals[i] = Value::Double(v);
                    }
                }
            }
        }
        true
    }

    /// ParamUtils::ReadParamsFromFp: applies the config contents. Returns: names of parameters not found
    /// (Tesseract writes `"Warning: Parameter not found: <name>"` for each of them).
    pub fn read_config(&mut self, bytes: &[u8], c: Constraint) -> Vec<String> {
        let mut missing = vec![];
        let mut pos = 0;
        while pos < bytes.len() {
            // TFile::FGets(line, MAX_PATH)
            let start = pos;
            while pos - start + 1 < MAX_PATH && pos < bytes.len() {
                pos += 1;
                if bytes[pos - 1] == b'\n' {
                    break;
                }
            }
            let raw = &bytes[start..pos];
            let line = &raw[..raw.iter().position(|&b| b == 0).unwrap_or(raw.len())];
            if line.is_empty() || matches!(line[0], b'\r' | b'\n' | b'#') {
                continue;
            }
            // chomp_string
            let mut end = line.len();
            while end > 0 && matches!(line[end - 1], b'\n' | b'\r') {
                end -= 1;
            }
            let line = &line[..end];
            let name_end = line
                .iter()
                .position(|&b| b == b' ' || b == b'\t')
                .unwrap_or(line.len());
            let name = String::from_utf8_lossy(&line[..name_end]).into_owned();
            let mut v = name_end;
            if v < line.len() {
                v += 1;
                while v < line.len() && (line[v] == b' ' || line[v] == b'\t') {
                    v += 1;
                }
            }
            let value = String::from_utf8_lossy(&line[v..]).into_owned();
            if !self.set_with(&name, &value, c) {
                missing.push(name);
            }
        }
        missing
    }

    /// Tesseract::read_config_file: `<datadir>/configs/<name>`, otherwise `<datadir>/tessconfigs/<name>`, otherwise `<name>`.
    /// If the file cannot be opened, Tesseract writes `"read_params_file: Can't open <path>"` and continues: returns `Ok` + a warning.
    pub fn read_config_file(
        &mut self,
        datadir: Option<&Path>,
        name: &str,
        c: Constraint,
    ) -> Vec<String> {
        let path = resolve_config(datadir, name);
        match std::fs::read(&path) {
            Ok(b) => self
                .read_config(&b, c)
                .into_iter()
                .map(|n| format!("Warning: Parameter not found: {n}"))
                .collect(),
            Err(_) => vec![format!("read_params_file: Can't open {}", path.display())],
        }
    }

    /// ParamUtils::PrintParams (excluding the "Tesseract parameters:" header line)
    pub fn print_parameters(&self) -> String {
        let mut s = String::with_capacity(48 * 1024);
        for (d, v) in table::TABLE.iter().zip(&self.vals) {
            s.push_str(d.name);
            s.push('\t');
            s.push_str(&v.to_tess_string());
            s.push('\t');
            s.push_str(d.desc);
            s.push('\n');
        }
        s
    }

    /// Copies the global (`*_VAR`) parameter values from `other` here (GlobalParams sharing).
    pub fn copy_globals_from(&mut self, other: &Params) {
        for (i, d) in table::TABLE.iter().enumerate() {
            if d.global {
                self.vals[i] = other.vals[i].clone();
            }
        }
    }

    // ------------------------------------------------------------ engine mappings
    /// Line recognition options (Tesseract::LSTMRecognizeWord): threshold 0 if `tessedit_do_invert` is off;
    /// `lstm_choice_mode` / `lstm_choice_iterations`; PSM 13 (`PSM_RAW_LINE`) without crop, the others with the PSM 7 crop.
    /// Limit fields (`max_*`) stay at their `Options::default()` values.
    pub fn line_options(&self) -> Options {
        Options {
            invert_threshold: if self.bool("tessedit_do_invert") {
                self.double("invert_threshold") as f32
            } else {
                0.0
            },
            tight_crop: self.int("tessedit_pageseg_mode") != 13,
            lstm_choice_mode: self.int("lstm_choice_mode"),
            lstm_choice_iterations: self.int("lstm_choice_iterations"),
            ..Options::default()
        }
    }

    /// Dict::LoadLSTM dawg selection (`load_*_dawg`). NOTE: on the LSTM path Tesseract does not
    /// use these parameters (see the module docs); [`load_engine`] does not apply this.
    pub fn dawg_selection(&self) -> DawgSelection {
        DawgSelection {
            punc: self.bool("load_punc_dawg"),
            system: self.bool("load_system_dawg"),
            number: self.bool("load_number_dawg"),
        }
    }

    /// Stopper parameters (only when there is NO LSTM dictionary does Tesseract's own Dict use them)
    pub fn stopper(&self) -> StopperParams {
        StopperParams {
            nondict_certainty_base: self.double("stopper_nondict_certainty_base"),
            smallword_size: self.int("stopper_smallword_size"),
            certainty_per_char: self.double("stopper_certainty_per_char"),
            no_acceptable_choices: self.bool("stopper_no_acceptable_choices"),
        }
    }

    /// User dictionary file paths (Dict::LoadLSTM): `user_words_file` has priority, otherwise
    /// `<datadir>/<lang>.` + `user_words_suffix` (the same for patterns). `lang_prefix` = language_data_path_prefix.
    pub fn user_dict_paths(&self, lang_prefix: &str) -> (Option<PathBuf>, Option<PathBuf>) {
        let pick = |file: &str, suffix: &str| -> Option<PathBuf> {
            if !file.is_empty() {
                Some(PathBuf::from(file))
            } else if !suffix.is_empty() {
                Some(PathBuf::from(format!("{lang_prefix}{suffix}")))
            } else {
                None
            }
        };
        (
            pick(self.str("user_words_file"), self.str("user_words_suffix")),
            pick(
                self.str("user_patterns_file"),
                self.str("user_patterns_suffix"),
            ),
        )
    }
}

/// host.h MAX_PATH (config line buffer): PATH_MAX = 1024 on macOS, 4096 on Linux.
#[cfg(target_os = "macos")]
const MAX_PATH: usize = 1024;
#[cfg(not(target_os = "macos"))]
const MAX_PATH: usize = 4096;

/// Tesseract::read_config_file path resolution
pub fn resolve_config(datadir: Option<&Path>, name: &str) -> PathBuf {
    if let Some(d) = datadir {
        for sub in ["configs", "tessconfigs"] {
            let p = d.join(sub).join(name);
            if std::fs::File::open(&p).is_ok() {
                return p;
            }
        }
    }
    PathBuf::from(name)
}

/// libc++ `istream >> int`: leading whitespace is skipped, sign + decimal digits; 0 if there are no digits
/// (C++11 writes 0 on failure), INT_MAX / INT_MIN on overflow.
fn parse_cxx_int(s: &str) -> i32 {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r') {
        i += 1;
    }
    let neg = i < b.len() && b[i] == b'-';
    if i < b.len() && (b[i] == b'-' || b[i] == b'+') {
        i += 1;
    }
    let st = i;
    let mut v: i128 = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        v = (v * 10 + (b[i] - b'0') as i128).min(1 << 70);
        i += 1;
    }
    if i == st {
        return 0;
    }
    let v = if neg { -v } else { v };
    v.clamp(i32::MIN as i128, i32::MAX as i128) as i32
}

/// libc++ `istream >> double`: accepted characters are collected ("0-9a-fA-FxX+-pPiInN" and a single dot;
/// the sign only at the start or after an exponent), then the whole thing is parsed with strtod; 0 if it cannot all be parsed.
fn parse_cxx_double(s: &str) -> f64 {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r') {
        i += 1;
    }
    let mut acc = String::new();
    let mut seen_point = false;
    while i < b.len() {
        let c = b[i] as char;
        if c == '+' || c == '-' {
            let last = acc.chars().last();
            if !(acc.is_empty() || matches!(last, Some('e' | 'E' | 'p' | 'P'))) {
                break;
            }
        } else if c == '.' {
            if seen_point {
                break;
            }
            seen_point = true;
        } else if !(c.is_ascii_hexdigit() || "xXpPiInN".contains(c)) {
            break;
        }
        acc.push(c);
        i += 1;
    }
    if acc.is_empty() {
        return 0.0;
    }
    acc.parse::<f64>().unwrap_or(0.0)
}

/// printf("%g") (precision 6) — `std::ostream << double` in the classic locale.
pub fn fmt_g(v: f64) -> String {
    if v.is_nan() {
        return if v.is_sign_negative() {
            "-nan".into()
        } else {
            "nan".into()
        };
    }
    if v.is_infinite() {
        return if v < 0.0 { "-inf".into() } else { "inf".into() };
    }
    if v == 0.0 {
        return if v.is_sign_negative() {
            "-0".into()
        } else {
            "0".into()
        };
    }
    let e = format!("{:.5e}", v);
    let (mant, exp) = e.split_once('e').unwrap();
    let x: i32 = exp.parse().unwrap();
    let strip = |s: String| -> String {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s
        }
    };
    if (-4..6).contains(&x) {
        strip(format!("{:.*}", (5 - x) as usize, v))
    } else {
        let m = strip(mant.to_string());
        format!("{m}e{}{:02}", if x < 0 { '-' } else { '+' }, x.abs())
    }
}

// ---------------------------------------------------------------- engine setup
/// The counterpart of LSTMRecognizer::Load + Dict::LoadLSTM with `.traineddata` + the language's parameters:
/// if `lstm_use_matrix` is off there is no dictionary; `user_words_*` / `user_patterns_*` (system dawgs always).
/// `lang_prefix`: Tesseract `language_data_path_prefix` (`<datadir>/<lang>.`), for `*_suffix`.
/// Returns: engine + the warnings Tesseract would write (e.g. `"Error: failed to load <file>"`).
pub fn load_engine(bytes: &[u8], lang_prefix: &str, p: &Params) -> Result<(Engine, Vec<String>)> {
    let mut e = Engine::from_bytes_raw(bytes, None)?;
    if !p.bool("lstm_use_matrix") {
        e.model.dict = None;
        return Ok((e, vec![]));
    }
    // Dict::LoadLSTM messages (skipped corrupt dawgs) come before the user dictionary messages
    let mut warn = e.model.dict_warnings.clone();
    let (wp, pp) = p.user_dict_paths(lang_prefix);
    let mut user = UserDicts::default();
    let rd = |path: &Option<PathBuf>, warn: &mut Vec<String>| -> Option<Vec<u8>> {
        let path = path.as_ref()?;
        match std::fs::read(path) {
            Ok(b) => Some(b),
            Err(_) => {
                warn.push(format!("Error: failed to load {}", path.display()));
                None
            }
        }
    };
    user.words = rd(&wp, &mut warn);
    user.patterns = rd(&pp, &mut warn);
    if !user.is_empty() {
        let comps = split_traineddata(bytes).map_err(Error::Model)?;
        let (d, err) = Dict::load_selected_lenient(
            &comps,
            &e.model.unicharset,
            &user,
            DawgSelection::default(),
        );
        if let Some(err) = err {
            warn.push(format!("Error: failed to load user dictionary ({err})"));
        }
        e.model.dict = d;
    }
    Ok((e, warn))
}

/// Dictionary/encoding view of the LSTM unicharset (`lstm-unicharset` component; from the model in the old format).
pub fn lstm_unicharset_ext(bytes: &[u8], e: &Engine) -> Result<UnicharsetExt> {
    let comps = split_traineddata(bytes).map_err(Error::Model)?;
    if let Some(u) = comps
        .get(TESSDATA_LSTM_UNICHARSET)
        .and_then(|c| c.as_deref())
    {
        return UnicharsetExt::parse(u).map_err(Error::Model);
    }
    // embedded unicharset: representations only (without features)
    let us = &e.model.unicharset;
    let mut t = format!("{}\n", us.len());
    for s in &us.s {
        t.push_str(if s == " " { "NULL" } else { s });
        t.push_str(" 0\n");
    }
    UnicharsetExt::parse(t.as_bytes()).map_err(Error::Model)
}

/// Tesseract::SetBlackAndWhitelist: `tessedit_char_blacklist` / `whitelist` / `unblacklist` (the MAIN language's
/// values, for all languages) are applied to the `enabled` flags of the LSTM unicharset; RecodeBeamSearch skips
/// disabled unichars in the final code. `us`: [`lstm_unicharset_ext`].
pub fn apply_charset_filter(e: &mut Engine, us: &UnicharsetExt, main: &Params) {
    let (b, w, u) = (
        main.str("tessedit_char_blacklist"),
        main.str("tessedit_char_whitelist"),
        main.str("tessedit_char_unblacklist"),
    );
    if b.is_empty() && w.is_empty() {
        e.recoder.set_enabled(None);
        return;
    }
    let mut m = us.black_and_whitelist_mask(b, w, u);
    m.resize(e.model.unicharset.len(), w.is_empty());
    e.recoder.set_enabled(Some(m));
}

/// Parameter setup for a single language (Tesseract::init_tesseract_lang_data order): defaults (+ the global
/// values in `globals`) -> `tessedit_ocr_engine_mode` according to the components (when OEM_DEFAULT: 1 if only LSTM
/// exists, 2 if legacy exists too) -> traineddata `config` component -> config files -> `-c name=value` ->
/// `tessedit_write_params_to_file`. Returns: parameters + warnings.
pub fn lang_params(
    bytes: &[u8],
    globals: Option<&Params>,
    datadir: Option<&Path>,
    configs: &[String],
    vars: &[(String, String)],
) -> (Params, Vec<String>) {
    let mut p = Params::default();
    if let Some(g) = globals {
        p.copy_globals_from(g);
    }
    let mut warn = vec![];
    if let Ok(comps) = split_traineddata(bytes) {
        let has = |i: usize| comps.get(i).is_some_and(|c| c.is_some());
        // IsLSTMAvailable / IsBaseAvailable (TESSDATA_UNICHARSET = 1, TESSDATA_INTTEMP = 3)
        let oem = if !has(crate::model::TESSDATA_LSTM) {
            0
        } else if !(has(1) && has(3)) {
            1
        } else {
            2
        };
        p.set("tessedit_ocr_engine_mode", &oem.to_string());
        if let Some(cfg) = comps.get(TESSDATA_LANG_CONFIG).and_then(|c| c.as_deref()) {
            for n in p.read_config(cfg, Constraint::None) {
                warn.push(format!("Warning: Parameter not found: {n}"));
            }
        }
    }
    for c in configs {
        warn.extend(p.read_config_file(datadir, c, Constraint::None));
    }
    for (k, v) in vars {
        if !p.set(k, v) {
            warn.push(format!("Warning: The parameter '{k}' was not found."));
        }
    }
    let wf = p.str("tessedit_write_params_to_file").to_string();
    if !wf.is_empty() && std::fs::write(&wf, p.print_parameters()).is_err() {
        warn.push(format!("Failed to open {wf} for writing params."));
    }
    (p, warn)
}

// ---------------------------------------------------------------- text output
/// `preserve_interword_spaces` (ResultIterator::IterateAndAppendUTF8TextlineText): the number of spaces to write
/// before a word. When off, the first word of the line gets 0, the others 1. When on, `WERD::space()`: for the words
/// produced by the LSTM it is `leading_space` (0/1); but if it is the FIRST word of a recognition unit (e.g. a PSM 7 unit), per
/// `PAGE_RES_IT::ReplaceCurrentWord` it takes the space count of the unit's word (in the layout analysis) —
/// if it is at the start of a line (`W_BOL`) it keeps its own value. `units`: (the unit's space count, whether it is at line start, the words).
pub fn interword_spaces(preserve: bool, units: &[(u8, bool, &[Word])]) -> Vec<u32> {
    let mut out = vec![];
    for &(blanks, bol, words) in units {
        for (i, w) in words.iter().enumerate() {
            let n = if !preserve {
                (!out.is_empty()) as u32
            } else if i == 0 && !bol {
                blanks as u32
            } else {
                w.leading_space as u32
            };
            out.push(n);
        }
    }
    out
}

/// The text of a line: the words are joined with [`interword_spaces`] (no end-of-line is appended).
pub fn line_text(preserve: bool, units: &[(u8, bool, &[Word])]) -> String {
    let sp = interword_spaces(preserve, units);
    let mut s = String::new();
    for (w, n) in units.iter().flat_map(|u| u.2.iter()).zip(sp) {
        for _ in 0..n {
            s.push(' ');
        }
        s.push_str(&w.text);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_and_defaults() {
        assert_eq!(defs().len(), 633); // Tesseract 5.5.4 (5.5.3: 631)
        let p = Params::default();
        assert_eq!(p.double("invert_threshold"), 0.7);
        assert!(p.bool("tessedit_do_invert"));
        assert_eq!(p.int("tessedit_pageseg_mode"), 6);
        assert_eq!(p.str("chs_leading_punct"), "('`\"");
        assert_eq!(
            find("classify_max_rating_ratio").unwrap().ty,
            ParamType::Double
        );
        assert_eq!(find("load_system_dawg").unwrap().support(), Support::Legacy);
        assert_eq!(
            find("user_words_suffix").unwrap().support(),
            Support::Supported
        );
        assert_eq!(
            find("textord_min_linesize").unwrap().support(),
            Support::Delegated("layout")
        );
        assert_eq!(
            find("classify_debug_level").unwrap().support(),
            Support::Debug
        );
        assert_eq!(
            find("tessedit_zero_rejection").unwrap().support(),
            Support::Legacy
        );
    }

    #[test]
    fn set_param_rules() {
        let mut p = Params::default();
        assert!(p.set("tessedit_pageseg_mode", " 7x"));
        assert_eq!(p.int("tessedit_pageseg_mode"), 7);
        assert!(p.set("tessedit_pageseg_mode", "abc")); // libc++: a failed parse writes 0
        assert_eq!(p.int("tessedit_pageseg_mode"), 0);
        assert!(p.set("tessedit_pageseg_mode", "-2147483648")); // INT_MIN = "not set"
        assert_eq!(p.int("tessedit_pageseg_mode"), 0);
        assert!(p.set("tessedit_pageseg_mode", "99999999999"));
        assert_eq!(p.int("tessedit_pageseg_mode"), i32::MAX);
        assert!(!p.set("tessedit_pageseg_mode", ""));
        assert!(p.set("tessedit_do_invert", "false"));
        assert!(!p.bool("tessedit_do_invert"));
        assert!(p.set("tessedit_do_invert", "x")); // unrecognized: unchanged
        assert!(!p.bool("tessedit_do_invert"));
        assert!(p.set("invert_threshold", "0.5"));
        assert_eq!(p.double("invert_threshold"), 0.5);
        assert!(p.set("invert_threshold", "0.5abc")); // could not be parsed entirely -> 0
        assert_eq!(p.double("invert_threshold"), 0.0);
        assert!(p.set("invert_threshold", "nan")); // NaN: unchanged
        assert_eq!(p.double("invert_threshold"), 0.0);
        assert!(p.set("tessedit_char_whitelist", ""));
        assert!(!p.set("no_such_param", "1"));
    }

    #[test]
    fn config_read() {
        let mut p = Params::default();
        let miss = p.read_config(b"# comment\n\r\ntessedit_char_whitelist \t 0123 \r\n\npreserve_interword_spaces 1\nunknown_param 3\n  \nload_system_dawg", Constraint::None);
        assert_eq!(p.str("tessedit_char_whitelist"), "0123 ");
        assert!(p.bool("preserve_interword_spaces"));
        assert_eq!(
            miss,
            vec![
                "unknown_param".to_string(),
                "".to_string(),
                "load_system_dawg".to_string()
            ]
        );
    }

    #[test]
    fn g_format() {
        for (v, s) in [
            (0.7, "0.7"),
            (1e-5, "1e-05"),
            (100000.0, "100000"),
            (1e6, "1e+06"),
            (-2.5, "-2.5"),
            (0.0001, "0.0001"),
            (1.0 / 3.0, "0.333333"),
            (999.9, "999.9"),
            (2.25e-7, "2.25e-07"),
            (123456789.0, "1.23457e+08"),
        ] {
            assert_eq!(fmt_g(v), s);
        }
    }

    #[test]
    fn print_parameters_defaults_match_reference() {
        // ref/lang/printparams_default.txt: `tesseract --print-parameters` (without loading a language)
        let Some(path) = crate::testutil::ref_path("lang/printparams_default.txt") else {
            return;
        };
        let Ok(r) = std::fs::read_to_string(path) else {
            return;
        };
        let mut p = Params::default();
        p.set("dotproduct", "generic"); // SIMDDetect::Update writes this at run time
        let mine = format!("Tesseract parameters:\n{}", p.print_parameters());
        assert_eq!(mine, r);
    }

    #[test]
    fn print_parameters_config_and_c_matches_reference() {
        // ref/lang/printparams_cfg.txt: tesseract none out --print-parameters -l chi_sim -c ... digits hocr
        let Some(path) = crate::testutil::ref_path("lang/printparams_cfg.txt") else {
            return;
        };
        let Ok(r) = std::fs::read_to_string(path) else {
            return;
        };
        let td = Path::new("/opt/homebrew/share/tessdata");
        let Ok(bytes) = std::fs::read(td.join("chi_sim.traineddata")) else {
            return;
        };
        let vars: Vec<(String, String)> = [
            ("invert_threshold", "0.123456789"),
            ("tessedit_pageseg_mode", "7x"),
            ("textord_min_linesize", "abc"),
            ("tessedit_char_whitelist", "ab c"),
            ("load_system_dawg", "no"),
        ]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        let (mut p, warn) = lang_params(
            &bytes,
            None,
            Some(td),
            &["digits".into(), "hocr".into()],
            &vars,
        );
        assert!(warn.is_empty(), "{warn:?}");
        p.set("dotproduct", "generic");
        assert_eq!(
            format!("Tesseract parameters:\n{}", p.print_parameters()),
            r
        );
    }

    #[test]
    fn space_preservation() {
        let w = |t: &str, ls: bool| Word {
            text: t.into(),
            unichar_ids: vec![],
            certs: vec![],
            ratings: vec![],
            permuter: 0,
            space_certainty: 0.0,
            leading_space: ls,
            start_x: 0,
            end_x: 0,
            ctc_choices: vec![],
            segmented_timesteps: vec![],
            timesteps: vec![],
        };
        let a = [w("日本", false), w("語", false), w("x", true)];
        let b = [w("y", false)];
        let u: [(u8, bool, &[Word]); 2] = [(0, true, &a), (3, false, &b)];
        assert_eq!(line_text(false, &u), "日本 語 x y");
        assert_eq!(line_text(true, &u), "日本語 x   y");
    }
}
