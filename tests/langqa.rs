//! Language QA (roadmap 1.5): tesseroxide ↔ Tesseract text equality on generated lines for all tessdata models.
//!
//! Skipped if `TESSEROXIDE_QA=<ref/qa>` is not set. The required data is produced by `scripts/langqa.sh`:
//!   <qa>/tessdata/{fast,best}/**.traineddata   (all of the tessdata_fast / tessdata_best repos)
//!   <qa>/langimg/<lang>/NN.png                 (harness/langgen.py)
//!   <qa>/langres/<kind>/<lang>.t{13,7}.tsv     (Tesseract 5.5.3 `tessocr` output, PSM 13 / PSM 7)
//! This test does not run Tesseract; it compares against recorded Tesseract outputs (fast, ~seconds).
//!
//! - `lang_subset_equal`: a fixed subset from different scripts that is currently fully equal; in both modes
//!   (PSM 13 = `tight_crop=false`, PSM 7 = default crop) the text must be bit-exact.
//!   Examples from the formerly known difference classes (RTL order, embedded config/sublangs, PSM 7 crop)
//!   (`FORMER_DIFFS`) must also be identical.
//! - `all_models_load`: with `TESSEROXIDE_QA_FULL=1`, all models (≈320, 2.4 GB) load without panic/error.

mod common;

use common::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

fn qa_dir(test: &str) -> Option<PathBuf> {
    match std::env::var_os("TESSEROXIDE_QA") {
        Some(p) if !p.is_empty() => Some(PathBuf::from(p)),
        _ => {
            eprintln!("[skipped] {test}: TESSEROXIDE_QA not set (see scripts/langqa.sh)");
            None
        }
    }
}

/// (kind, language): models chosen from different scripts that are currently 5/5 identical in both modes.
const SUBSET: &[(&str, &str)] = &[
    ("fast", "eng"),
    ("best", "eng"),
    ("fast", "tur"),
    ("best", "tur"),
    ("fast", "deu"),
    ("fast", "vie"),
    ("best", "vie"),
    ("fast", "rus"),
    ("best", "ell"),
    ("fast", "kat"),
    ("best", "hye"),
    ("fast", "amh"),
    ("fast", "tam"),
    ("best", "tel"),
    ("fast", "kan"),
    ("best", "mal"),
    ("fast", "guj"),
    ("fast", "sin"),
    ("fast", "chr"),
    ("best", "iku"),
    ("fast", "script/Latin"),
    ("best", "script/Cyrillic"),
    ("best", "chi_sim"),
    ("fast", "kor"),
    ("fast", "jpn_vert"),
    ("best", "lao"),
];

/// Formerly known difference classes (RTL reading order, embedded config: preserve_interword_spaces,
/// tessedit_char_blacklist, tessedit_load_sublangs; PSM 7 crop): the library API (`Session::recognize_line`)
/// must now be identical to Tesseract.
const FORMER_DIFFS: &[(&str, &str)] = &[
    ("fast", "ara"),
    ("best", "ara"),
    ("fast", "heb"),
    ("best", "heb"),
    ("fast", "fas"),
    ("best", "div"),
    ("fast", "urd"),
    ("best", "yid"),
    ("fast", "script/Arabic"),
    ("best", "script/Hebrew"),
    ("fast", "chi_sim"),
    ("fast", "tha"),
    ("fast", "hin"),
    ("fast", "uzb"),
    ("best", "uzb"),
    ("best", "aze_cyrl"),
    ("best", "ben"),
    ("fast", "bod"),
    ("fast", "kaz"),
    ("fast", "script/Devanagari"),
];

fn tess_out(qa: &Path, kind: &str, lang: &str, psm: u32) -> Option<HashMap<String, String>> {
    let p = qa
        .join("langres")
        .join(kind)
        .join(format!("{}.t{psm}.tsv", lang.replace('/', "_")));
    let t = std::fs::read_to_string(p).ok()?;
    Some(
        t.lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| {
                let (f, txt) = l.split_once('\t')?;
                Some((
                    Path::new(f).file_name()?.to_string_lossy().into_owned(),
                    txt.trim_end().to_string(),
                ))
            })
            .collect(),
    )
}

/// (image name, PSM, tesseroxide, Tesseract) entries that differ; `None` = no data.
fn compare(
    qa: &Path,
    kind: &str,
    lang: &str,
) -> Option<(usize, Vec<(String, u32, String, String)>)> {
    let model = qa
        .join("tessdata")
        .join(kind)
        .join(format!("{lang}.traineddata"));
    if !model.is_file() {
        return None;
    }
    let e = load_engine(&model);
    let mut n = 0;
    let mut diffs = vec![];
    for psm in [13u32, 7] {
        let want = tess_out(qa, kind, lang, psm)?;
        let mut names: Vec<_> = want.keys().cloned().collect();
        names.sort();
        for f in names {
            let img = load_gray(&qa.join("langimg").join(lang.replace('/', "_")).join(&f));
            let got = ocr_text(&e, &img, psm == 7);
            n += 1;
            if got != want[&f] {
                let w = want[&f].clone();
                diffs.push((f, psm, got, w));
            }
        }
    }
    Some((n, diffs))
}

#[test]
fn lang_subset_equal() {
    let Some(qa) = qa_dir("lang_subset_equal") else {
        return;
    };
    let (mut total, mut ran) = (0, 0);
    let mut fails = vec![];
    for &(kind, lang) in SUBSET.iter().chain(FORMER_DIFFS) {
        let Some((n, diffs)) = compare(&qa, kind, lang) else {
            eprintln!(
                "[skipped] {kind}/{lang}: model or langres missing (scripts/langqa.sh {lang})"
            );
            continue;
        };
        ran += 1;
        total += n;
        for (f, psm, got, want) in diffs {
            fails.push(format!(
                "{kind}/{lang}/{f} psm{psm}:\n  tesseroxide:    {got:?}\n  Tesseract: {want:?}"
            ));
        }
    }
    eprintln!(
        "lang_subset_equal: {ran} models, {total} line×mode, {} diffs",
        fails.len()
    );
    assert!(
        fails.is_empty(),
        "{} diffs:\n{}",
        fails.len(),
        fails.join("\n")
    );
}

/// RTL models: the Tesseract-compatible API (`compat::TessApi` = CLI path; page result + ResultIterator bidi
/// order + LRM/RLM) and `tessocr` (TessBaseAPI::GetUTF8Text) must give bit-exact text at PSM 13 and 7.
const RTL_LANGS: &[&str] = &[
    "ara",
    "heb",
    "fas",
    "div",
    "pus",
    "snd",
    "syr",
    "uig",
    "urd",
    "yid",
    "script/Arabic",
    "script/Hebrew",
    "script/Syriac",
    "script/Thaana",
];

#[test]
fn lang_rtl_api_equal() {
    let Some(qa) = qa_dir("lang_rtl_api_equal") else {
        return;
    };
    let (mut total, mut fails) = (0, vec![]);
    for kind in ["fast", "best"] {
        let td = qa.join("tessdata").join(kind);
        for &lang in RTL_LANGS {
            if !td.join(format!("{lang}.traineddata")).is_file() {
                continue;
            }
            for psm in [13u32, 7] {
                let Some(want) = tess_out(&qa, kind, lang, psm) else {
                    continue;
                };
                let mut api = tesseroxide::compat::TessApi::new();
                api.init(
                    td.to_str(),
                    Some(lang),
                    3,
                    &[],
                    &[("debug_file".into(), "/dev/null".into())],
                )
                .unwrap();
                api.set_page_seg_mode(psm as i32);
                let mut names: Vec<_> = want.keys().cloned().collect();
                names.sort();
                for f in names {
                    let img = qa.join("langimg").join(lang.replace('/', "_")).join(&f);
                    api.set_image_file(img.to_str().unwrap()).unwrap();
                    let got = api
                        .utf8_text()
                        .unwrap()
                        .replace('\n', " ")
                        .trim_end()
                        .to_string();
                    total += 1;
                    if got != want[&f] {
                        fails.push(format!("{kind}/{lang}/{f} psm{psm}:\n  tesseroxide:    {got:?}\n  Tesseract: {:?}", want[&f]));
                    }
                }
            }
        }
    }
    eprintln!(
        "lang_rtl_api_equal: {total} line×mode, {} diffs",
        fails.len()
    );
    assert!(
        fails.is_empty(),
        "{} diffs:\n{}",
        fails.len(),
        fails.join("\n")
    );
}

fn models_under(d: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(d) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            models_under(&p, out);
        } else if p.extension().is_some_and(|x| x == "traineddata") {
            out.push(p);
        }
    }
}

#[test]
fn all_models_load() {
    let Some(qa) = qa_dir("all_models_load") else {
        return;
    };
    if std::env::var_os("TESSEROXIDE_QA_FULL").is_none() {
        eprintln!("[skipped] all_models_load: TESSEROXIDE_QA_FULL not 1");
        return;
    }
    let mut ms = vec![];
    models_under(&qa.join("tessdata"), &mut ms);
    ms.sort();
    let mut fails = vec![];
    for m in &ms {
        let name = m.file_stem().unwrap().to_string_lossy();
        let r =
            std::panic::catch_unwind(|| tesseroxide::Engine::load(m.to_str().unwrap()).map(|_| ()));
        match r {
            // osd / equ: legacy (non-LSTM) models — a clean `Error::Model` is expected
            Ok(Err(tesseroxide::Error::Model(_))) if name == "osd" || name == "equ" => {}
            Ok(Ok(())) => {}
            Ok(Err(e)) => fails.push(format!("{}: {e}", m.display())),
            Err(_) => fails.push(format!("{}: PANIC", m.display())),
        }
    }
    eprintln!("all_models_load: {} model", ms.len());
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}
