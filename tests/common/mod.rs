//! Shared helpers for the integration tests.
//!
//! The tesseroxide public API is used only in this file; if the API changes (e.g. if `Engine::load` /
//! `recognize_line` start returning `Result`), only a few functions here need adapting.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use tesseroxide::act::TRand;
use tesseroxide::beam::{BeamSearch, LineResult, Recoder};
use tesseroxide::engine::{Engine, Options};
use tesseroxide::forward::{self, Data, Tensor};
use tesseroxide::model::Model;
use tesseroxide::preprocess::{self, Gray};

// ---------------------------------------------------------------------------
// Environment / path resolution
// ---------------------------------------------------------------------------

/// `TESSEROXIDE_REF` (reference root: tessdata/, data/, dumps/). If absent, None + a note to skip the test.
pub fn ref_dir(test: &str) -> Option<PathBuf> {
    match std::env::var_os("TESSEROXIDE_REF") {
        Some(p) if !p.is_empty() => {
            let p = PathBuf::from(p);
            assert!(
                p.is_dir(),
                "TESSEROXIDE_REF={} is not a directory",
                p.display()
            );
            Some(p)
        }
        _ => {
            eprintln!("[skipped] {test}: TESSEROXIDE_REF not set (see harness/README.md)");
            None
        }
    }
}

/// Dump directory: `TESSEROXIDE_REF_DUMPS` or `$TESSEROXIDE_REF/dumps`.
pub fn dumps_dir(r: &Path) -> PathBuf {
    std::env::var_os("TESSEROXIDE_REF_DUMPS")
        .map(PathBuf::from)
        .unwrap_or_else(|| r.join("dumps"))
}

/// Model path: `$TESSEROXIDE_REF/tessdata/<fast|best>/<lang>.traineddata` (or `TESSEROXIDE_TD`).
pub fn model_path(r: &Path, kind: &str, lang: &str) -> PathBuf {
    let td = std::env::var_os("TESSEROXIDE_TD")
        .map(PathBuf::from)
        .unwrap_or_else(|| r.join("tessdata"));
    td.join(kind).join(format!("{lang}.traineddata"))
}

/// System-installed (int8 fast) tessdata directory: `TESSDATA_PREFIX`, Homebrew, distribution packages.
pub fn system_tessdata(lang: &str) -> Option<PathBuf> {
    let mut c: Vec<PathBuf> = vec![];
    if let Some(p) = std::env::var_os("TESSDATA_PREFIX") {
        c.push(PathBuf::from(p));
    }
    for p in [
        "/opt/homebrew/share/tessdata",
        "/usr/local/share/tessdata",
        "/usr/share/tesseract-ocr/5/tessdata",
        "/usr/share/tesseract-ocr/4.00/tessdata",
        "/usr/share/tessdata",
    ] {
        c.push(PathBuf::from(p));
    }
    c.into_iter()
        .map(|d| d.join(format!("{lang}.traineddata")))
        .find(|p| p.is_file())
}

/// (model, language, set) triples in the dump directory: those with `<dumps>/<m>/<lang>/<set>/list.txt`.
pub fn combos(dumps: &Path) -> Vec<(String, String, String, PathBuf)> {
    let mut v = vec![];
    for m in ["fast", "best"] {
        for l in ["eng", "tur"] {
            let Ok(rd) = std::fs::read_dir(dumps.join(m).join(l)) else {
                continue;
            };
            let mut sets: Vec<_> = rd
                .flatten()
                .filter(|e| e.path().join("list.txt").is_file())
                .collect();
            sets.sort_by_key(|e| e.file_name());
            for e in sets {
                v.push((
                    m.to_string(),
                    l.to_string(),
                    e.file_name().to_string_lossy().into_owned(),
                    e.path(),
                ));
            }
        }
    }
    v
}

/// Image paths inside `list.txt` (order = dump index NN). If the path is not absolute, `$REF/data/<name>` is tried.
pub fn image_list(dir: &Path, r: &Path) -> Vec<PathBuf> {
    let t = std::fs::read_to_string(dir.join("list.txt")).unwrap();
    t.lines()
        .filter(|l| !l.is_empty())
        .map(|l| {
            let p = PathBuf::from(l);
            if p.is_file() {
                p
            } else {
                r.join("data").join(p.file_name().unwrap())
            }
        })
        .collect()
}

pub fn prefix(dir: &Path, tag: &str, i: usize) -> PathBuf {
    dir.join(format!("{tag}{i:02}"))
}

// ---------------------------------------------------------------------------
// End-to-end API (Engine)
// ---------------------------------------------------------------------------

pub fn load_engine(p: &Path) -> Engine {
    Engine::load(p.to_str().unwrap()).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

pub fn load_gray(p: &Path) -> Gray {
    Gray::load_png(p.to_str().unwrap()).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// Recognize a single line; `tight=false` is for comparison with Tesseract PSM 13. Empty text if it cannot be recognized.
pub fn ocr_text(e: &Engine, img: &Gray, tight: bool) -> String {
    let opt = Options {
        tight_crop: tight,
        ..Options::default()
    };
    let mut s = e.session();
    s.recognize_line(img, &opt)
        .map(|r| r.text)
        .unwrap_or_default()
}

/// End-to-end raw result (no crop, with dictionary): (words joined by "|", dict certs, whether inverted).
pub fn e2e_raw(e: &Engine, img: &Gray, invert_threshold: f32) -> (String, Vec<f32>, bool) {
    let opt = Options {
        invert_threshold,
        use_dict: true,
        tight_crop: false,
        ..Options::default()
    };
    let mut s = e.session();
    match s.recognize_line(img, &opt) {
        Ok(r) => {
            let w = r
                .raw
                .words
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join("|");
            (w, r.raw.certs.clone(), r.inverted)
        }
        Err(_) => (String::new(), vec![], false),
    }
}

/// Batch API (multi-thread): texts in input order.
pub fn ocr_batch(e: &Engine, imgs: &[Gray], threads: usize) -> Vec<String> {
    e.recognize_lines(imgs, &Options::default(), threads)
        .into_iter()
        .map(|r| r.map(|r| r.text).unwrap_or_default())
        .collect()
}

// ---------------------------------------------------------------------------
// Stage-based API (model / forward / preprocessing / beam)
// ---------------------------------------------------------------------------

pub fn load_model(p: &Path) -> Model {
    Model::load(p.to_str().unwrap()).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

pub struct Fwd {
    pub model: Model,
    prep: forward::Prep,
}

impl Fwd {
    pub fn new(p: &Path) -> Fwd {
        let model = load_model(p);
        let prep = forward::prepare(&model.net);
        Fwd { model, prep }
    }
    /// Network forward: input tensor -> (output width, number of classes, softmax output).
    pub fn run(&self, input: Tensor) -> (usize, usize, Vec<f32>) {
        let mut ctx = forward::Ctx::new(self.model.sample_iteration);
        let out = forward::forward(&self.prep, input, &mut ctx);
        (out.h * out.w, out.c, out.f().to_vec())
    }
}

/// Preprocessing (PreScale + pixScale + FromPix), with TRand(0) as in Tesseract.
pub fn preprocess(m: &Model, img: &Gray) -> Option<Tensor> {
    let mut rng = TRand::new(0);
    preprocess::prepare(
        img,
        m.input_height(),
        m.x_scale_factor(),
        m.int_mode,
        &mut rng,
    )
    .ok()
    .map(|p| p.input)
}

/// Beam search (with / without dictionary) over a softmax matrix.
pub fn beam(m: &Model, rec: &Recoder, probs: &[f32], nc: usize, use_dict: bool) -> LineResult {
    let mut bs = BeamSearch::new(m, rec, use_dict);
    bs.decode(probs, nc);
    bs.result()
}

pub fn recoder(m: &Model) -> Recoder {
    Recoder::new(&m.encoder)
}

pub fn tensor_int(t: &Tensor) -> Option<&[i8]> {
    match &t.d {
        Data::I(v) => Some(v),
        _ => None,
    }
}
pub fn tensor_f32(t: &Tensor) -> Option<&[f32]> {
    match &t.d {
        Data::F(v) => Some(v),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Dump files (harness/dump2.cpp, beam.cpp formats)
// ---------------------------------------------------------------------------

fn i32s(b: &[u8], n: usize) -> Vec<i32> {
    (0..n)
        .map(|i| i32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()))
        .collect()
}

/// `.in`: [h, w, c, int_mode] i32 + body (int8 or f32).
pub fn read_in(p: &Path) -> Tensor {
    let b =
        std::fs::read(p.with_extension("in")).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let h = i32s(&b, 4);
    let body = &b[16..];
    let d = if h[3] != 0 {
        Data::I(body.iter().map(|&x| x as i8).collect())
    } else {
        Data::F(
            body.chunks(4)
                .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
                .collect(),
        )
    };
    Tensor {
        h: h[0] as usize,
        w: h[1] as usize,
        c: h[2] as usize,
        d,
    }
}

/// `.out`: [width, class] i32 + f32 softmax.
pub fn read_out(p: &Path) -> (usize, usize, Vec<f32>) {
    let b =
        std::fs::read(p.with_extension("out")).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let h = i32s(&b, 2);
    (
        h[0] as usize,
        h[1] as usize,
        b[8..]
            .chunks(4)
            .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
            .collect(),
    )
}

/// `.beam`: "key value..." lines. The "words" value is stored raw in the `words` key.
pub fn read_beam(p: &Path) -> HashMap<String, String> {
    let t = std::fs::read_to_string(p.with_extension("beam"))
        .unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    t.lines()
        .map(|l| {
            let (k, v) = l.split_once(' ').unwrap_or((l, ""));
            (k.to_string(), v.to_string())
        })
        .collect()
}

pub fn parse_ints(s: &str) -> Vec<i32> {
    s.split_whitespace().map(|x| x.parse().unwrap()).collect()
}
pub fn parse_f32s(s: &str) -> Vec<f32> {
    s.split_whitespace().map(|x| x.parse().unwrap()).collect()
}
pub fn same_bits(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

/// Whitespace normalization for comparison with Tesseract output.
pub fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Summarizes the failure list and fails the test.
pub fn finish(name: &str, checked: usize, fails: &[String]) {
    eprintln!("{name}: {} / {checked} passed", checked - fails.len());
    if !fails.is_empty() {
        let shown: Vec<_> = fails.iter().take(40).cloned().collect();
        panic!(
            "{name}: {} / {checked} failed\n{}",
            fails.len(),
            shown.join("\n")
        );
    }
}
