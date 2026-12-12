//! `tesseroxide._native`: Rust side of the Python binding. The user-facing API is in `tesseroxide/__init__.py`
//! (pytesseract-like `image_to_string`, `image_to_data`, ...); this module takes only raw inputs:
//! file path, encoded image bytes or raw pixels (w, h, channels).
//!
//! The GIL is released during recognition (`Python::detach`): several Python threads can recognize in parallel.
//! Models are cached within the process (`compat::TessApi` model cache).
use pyo3::exceptions::{PyOSError, PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;
use tesseroxide::Pix;
use tesseroxide::compat::adapter::OutputFormat;
use tesseroxide::compat::{self, TessApi};

/// Tesseract command-line options (the `shlex.split` of a pytesseract `config` string).
#[derive(Default, Debug)]
struct Cfg {
    lang: Option<String>,
    tessdata_dir: Option<String>,
    psm: Option<i32>,
    oem: i32,
    dpi: i32,
    vars: Vec<(String, String)>,
    configs: Vec<String>,
}

fn parse_cfg(args: &[String]) -> Result<Cfg, String> {
    let mut c = Cfg {
        oem: 3,
        ..Cfg::default()
    };
    let mut i = 0;
    let next = |i: &mut usize, name: &str| -> Result<String, String> {
        *i += 1;
        args.get(*i)
            .cloned()
            .ok_or_else(|| format!("missing value for {name}"))
    };
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "-l" => c.lang = Some(next(&mut i, a)?),
            "--tessdata-dir" => c.tessdata_dir = Some(next(&mut i, a)?),
            "--psm" => {
                let v = next(&mut i, a)?;
                c.psm = Some(v.parse().map_err(|_| format!("invalid --psm value: {v}"))?);
            }
            "--oem" => {
                let v = next(&mut i, a)?;
                c.oem = v.parse().map_err(|_| format!("invalid --oem value: {v}"))?;
            }
            "--dpi" => {
                let v = next(&mut i, a)?;
                c.dpi = v.parse().map_err(|_| format!("invalid --dpi value: {v}"))?;
            }
            "--user-words" => c.vars.push(("user_words_file".into(), next(&mut i, a)?)),
            "--user-patterns" => c.vars.push(("user_patterns_file".into(), next(&mut i, a)?)),
            "--loglevel" => {
                next(&mut i, a)?;
            }
            "-c" => {
                let v = next(&mut i, a)?;
                let (k, val) = v
                    .split_once('=')
                    .ok_or("Missing '=' in configvar assignment")?;
                c.vars.push((k.to_string(), val.to_string()));
            }
            s if s.starts_with('-') => return Err(format!("unknown option: {s}")),
            s => c.configs.push(s.to_string()),
        }
        i += 1;
    }
    Ok(c)
}

enum Input {
    File(String),
    Encoded(Vec<u8>),
    Raw {
        data: Vec<u8>,
        w: usize,
        h: usize,
        channels: usize,
    },
}

fn fmt_of(kind: &str) -> Result<OutputFormat, String> {
    Ok(match kind {
        "txt" => OutputFormat::Txt,
        "tsv" => OutputFormat::Tsv,
        "box" => OutputFormat::Box,
        "hocr" => OutputFormat::Hocr,
        "xml" | "alto" => OutputFormat::Alto,
        "page" => OutputFormat::PageXml,
        "pdf" => OutputFormat::Pdf,
        "lstmbox" => OutputFormat::LstmBox,
        "wordstrbox" => OutputFormat::WordStrBox,
        // "osd": PSM 0 text (fmt is not used)
        "osd" => OutputFormat::Txt,
        k => return Err(format!("unknown output kind: {k}")),
    })
}

enum Fail {
    Os(String),
    Value(String),
    Runtime(String),
}

impl From<Fail> for PyErr {
    fn from(f: Fail) -> PyErr {
        match f {
            Fail::Os(m) => PyOSError::new_err(m),
            Fail::Value(m) => PyValueError::new_err(m),
            Fail::Runtime(m) => PyRuntimeError::new_err(m),
        }
    }
}

/// `TessApi` initialized like the CLI from the parsed options (`osd`: PSM 0 / "osd" kind).
fn setup(cfg: &Cfg, lang: Option<String>, osd: bool) -> Result<TessApi, Fail> {
    // PSM 0 / "osd": orientation and script detection only (like the CLI, when no language is given or it is "osd", `osd`)
    let lang = lang
        .or(cfg.lang.clone())
        .unwrap_or_else(|| if osd { "osd".into() } else { "eng".into() });
    let mut api = TessApi::new();
    if api
        .init(
            cfg.tessdata_dir.as_deref(),
            Some(&lang),
            cfg.oem,
            &cfg.configs,
            &cfg.vars,
        )
        .is_err()
    {
        return Err(Fail::Runtime(format!(
            "Could not initialize tesseroxide (language '{lang}', tessdata '{}')",
            api.datapath().unwrap_or("")
        )));
    }
    // Like the CLI: if the config did not change the PSM (6), the command-line one or the CLI default 3.
    if api.page_seg_mode() == 6 {
        api.set_page_seg_mode(cfg.psm.unwrap_or(3));
    }
    if cfg.dpi > 0 {
        api.set_variable("user_defined_dpi", &cfg.dpi.to_string());
    }
    Ok(api)
}

fn raw_pix(data: Vec<u8>, w: usize, h: usize, channels: usize) -> Result<Pix, Fail> {
    match channels {
        1 => tesseroxide::Gray::from_raw(w, h, data).map(Pix::Gray),
        3 => Pix::from_rgb(w, h, data),
        // Alpha is blended into white (like pytesseract `prepare` and the Tesseract PNG path)
        4 => Pix::from_rgba(w, h, &data),
        c => return Err(Fail::Value(format!("unsupported channel count {c}"))),
    }
    .map_err(|e| Fail::Value(compat::err_msg(&e)))
}

/// Recognition: runs without the GIL.
fn run(
    input: Input,
    lang: Option<String>,
    args: Vec<String>,
    kind: String,
) -> Result<Vec<u8>, Fail> {
    let cfg = parse_cfg(&args).map_err(Fail::Value)?;
    let fmt = fmt_of(&kind).map_err(Fail::Value)?;
    let osd = kind == "osd" || cfg.psm == Some(0);
    let mut api = setup(&cfg, lang, osd)?;
    match input {
        Input::File(p) => api.set_image_file(&p).map_err(|e| match e {
            tesseroxide::Error::Io { .. } => Fail::Os(e.to_string()),
            e => Fail::Value(compat::err_msg(&e)),
        })?,
        Input::Encoded(b) => api
            .set_image_bytes(&b)
            .map_err(|e| Fail::Value(compat::err_msg(&e)))?,
        Input::Raw {
            data,
            w,
            h,
            channels,
        } => api.set_image(raw_pix(data, w, h, channels)?),
    }
    if osd {
        if !api.any_tess_lang() {
            return Err(Fail::Runtime(
                "Error, OSD requires a model for the legacy engine".into(),
            ));
        }
        api.set_page_seg_mode(0);
        return match api.osd_text(0) {
            Ok(Some(t)) => Ok(t.into_bytes()),
            Ok(None) => Err(Fail::Runtime(
                "Too few characters. Skipping this page\nError during processing.".into(),
            )),
            Err(tesseroxide::Error::Panic(m)) => Err(Fail::Runtime(format!("exception: {m}"))),
            Err(e) => Err(Fail::Runtime(compat::err_msg(&e))),
        };
    }
    api.render_document(fmt)
        .map_err(|e| Fail::Runtime(compat::err_msg(&e)))
}

/// Recognizes an image file. `kind`: txt, tsv, box, hocr, alto, page, pdf, lstmbox, wordstrbox or osd ([`fmt_of`]).
#[pyfunction]
#[pyo3(signature = (path, lang=None, args=Vec::new(), kind="txt".to_string()))]
fn recognize_file(
    py: Python<'_>,
    path: String,
    lang: Option<String>,
    args: Vec<String>,
    kind: String,
) -> PyResult<Py<PyBytes>> {
    let out = py.detach(move || run(Input::File(path), lang, args, kind))?;
    Ok(PyBytes::new(py, &out).unbind())
}

/// Recognizes encoded image bytes (PNG, ...).
#[pyfunction]
#[pyo3(signature = (data, lang=None, args=Vec::new(), kind="txt".to_string()))]
fn recognize_encoded(
    py: Python<'_>,
    data: Vec<u8>,
    lang: Option<String>,
    args: Vec<String>,
    kind: String,
) -> PyResult<Py<PyBytes>> {
    let out = py.detach(move || run(Input::Encoded(data), lang, args, kind))?;
    Ok(PyBytes::new(py, &out).unbind())
}

/// Raw pixels: row by row, `channels` = 1 (gray), 3 (RGB), 4 (RGBA; alpha is blended into white).
#[pyfunction]
#[pyo3(signature = (data, width, height, channels, lang=None, args=Vec::new(), kind="txt".to_string()))]
#[allow(clippy::too_many_arguments)]
fn recognize_raw(
    py: Python<'_>,
    data: Vec<u8>,
    width: usize,
    height: usize,
    channels: usize,
    lang: Option<String>,
    args: Vec<String>,
    kind: String,
) -> PyResult<Py<PyBytes>> {
    let out = py.detach(move || {
        run(
            Input::Raw {
                data,
                w: width,
                h: height,
                channels,
            },
            lang,
            args,
            kind,
        )
    })?;
    Ok(PyBytes::new(py, &out).unbind())
}

/// Batch input: file path, encoded bytes, or raw pixels `(data, width, height, channels)`.
#[derive(FromPyObject)]
enum BatchItem {
    Path(String),
    Data(Vec<u8>),
    Raw((Vec<u8>, usize, usize, usize)),
}

/// Batch recognition without the GIL: one model, `jobs` images at a time (`TessApi::recognize_images`).
fn run_batch(
    items: Vec<BatchItem>,
    lang: Option<String>,
    args: Vec<String>,
    kind: String,
    jobs: usize,
) -> Result<Vec<Result<Vec<u8>, Fail>>, Fail> {
    let cfg = parse_cfg(&args).map_err(Fail::Value)?;
    let fmt = fmt_of(&kind).map_err(Fail::Value)?;
    if kind == "osd" || cfg.psm == Some(0) {
        return Err(Fail::Value(
            "OSD (psm 0) is not supported in batch mode".into(),
        ));
    }
    let mut api = setup(&cfg, lang, false)?;
    // raw pixel conversion errors are per item
    let mut out: Vec<Option<Result<Vec<u8>, Fail>>> = Vec::with_capacity(items.len());
    let mut inputs = vec![];
    for it in items {
        match it {
            BatchItem::Path(p) => inputs.push(compat::batch::ImageInput::File(p)),
            BatchItem::Data(b) => inputs.push(compat::batch::ImageInput::Encoded(b)),
            BatchItem::Raw((d, w, h, c)) => match raw_pix(d, w, h, c) {
                Ok(p) => inputs.push(compat::batch::ImageInput::Pix(p)),
                Err(e) => {
                    out.push(Some(Err(e)));
                    continue;
                }
            },
        }
        out.push(None);
    }
    let mut rs = api.recognize_images(inputs, fmt, jobs).into_iter();
    Ok(out
        .into_iter()
        .map(|o| {
            o.unwrap_or_else(|| match rs.next() {
                Some(Ok(b)) => Ok(b),
                Some(Err(e @ tesseroxide::Error::Io { .. })) => Err(Fail::Os(e.to_string())),
                Some(Err(
                    e @ (tesseroxide::Error::Png(_)
                    | tesseroxide::Error::Unsupported(_)
                    | tesseroxide::Error::InvalidInput(_)),
                )) => Err(Fail::Value(compat::err_msg(&e))),
                Some(Err(e)) => Err(Fail::Runtime(compat::err_msg(&e))),
                None => Err(Fail::Runtime("missing batch result".into())),
            })
        })
        .collect())
}

/// Recognizes many images with one shared model, `jobs` at a time (0 = physical cores). Items: path (str),
/// encoded bytes, or `(data, width, height, channels)`. Returns, in input order, `bytes` or the exception
/// instance of a failed item (`OSError` / `ValueError` / `RuntimeError`, as the single-image functions raise).
#[pyfunction]
#[pyo3(signature = (items, lang=None, args=Vec::new(), kind="txt".to_string(), jobs=0))]
fn recognize_batch(
    py: Python<'_>,
    items: Vec<BatchItem>,
    lang: Option<String>,
    args: Vec<String>,
    kind: String,
    jobs: usize,
) -> PyResult<Vec<Py<PyAny>>> {
    let rs = py.detach(move || run_batch(items, lang, args, kind, jobs))?;
    Ok(rs
        .into_iter()
        .map(|r| match r {
            Ok(b) => PyBytes::new(py, &b).into_any().unbind(),
            Err(f) => PyErr::from(f).into_value(py).into_any(),
        })
        .collect())
}

/// Equivalent of `tesseract --list-langs`; an empty list if the directory cannot be read (like pytesseract).
#[pyfunction]
#[pyo3(signature = (tessdata_dir=None))]
fn list_languages(tessdata_dir: Option<String>) -> (String, Vec<String>) {
    let dd = tesseroxide::tessdata::resolve(tessdata_dir.as_deref());
    let langs = tesseroxide::tessdata::list_langs(&dd.path).unwrap_or_default();
    (dd.path, langs)
}

/// "5.5.4+tesseroxide.<version>"
#[pyfunction]
fn version() -> &'static str {
    compat::version_string()
}

#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(recognize_file, m)?)?;
    m.add_function(wrap_pyfunction!(recognize_encoded, m)?)?;
    m.add_function(wrap_pyfunction!(recognize_raw, m)?)?;
    m.add_function(wrap_pyfunction!(recognize_batch, m)?)?;
    m.add_function(wrap_pyfunction!(list_languages, m)?)?;
    m.add_function(wrap_pyfunction!(version, m)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cfg() {
        let a: Vec<String> = ["--psm", "7", "-c", "x=y=z", "--oem", "1", "tsv"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let c = parse_cfg(&a).unwrap();
        assert_eq!(c.psm, Some(7));
        assert_eq!(c.oem, 1);
        assert_eq!(c.vars, vec![("x".to_string(), "y=z".to_string())]);
        assert_eq!(c.configs, vec!["tsv".to_string()]);
        assert!(parse_cfg(&["-c".to_string(), "novalue".to_string()]).is_err());
        assert!(parse_cfg(&["--psm".to_string()]).is_err());
    }
}
