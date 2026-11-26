//! End-to-end regression test against the small fixture set kept in the repo (tests/data/, ~290 KB).
//! Needs only the int8 (tessdata_fast) eng/tur models installed on the system
//! (TESSDATA_PREFIX, /opt/homebrew/share/tessdata, /usr/share/tesseract-ocr/5/tessdata ...);
//! if a model is missing, a note is printed and it is skipped.
//!
//! Expected text is Tesseract 5.5.3 PSM 13 output (harness/tessocr; unchanged in 5.5.4). The comparison is at text
//! level: certainty bits depend on the platform (FMA), so they were not stored in the repo —
//! bit-level comparisons are done in `reference.rs` (TESSEROXIDE_REF).

mod common;

use common::*;
use std::path::PathBuf;

fn data_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
}

fn cases() -> Vec<(String, String, String)> {
    let t = std::fs::read_to_string(data_dir().join("expected.tsv")).unwrap();
    t.lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let mut it = l.splitn(3, '\t');
            (
                it.next().unwrap().into(),
                it.next().unwrap().into(),
                it.next().unwrap_or("").into(),
            )
        })
        .collect()
}

fn run_lang(lang: &str) {
    let Some(model) = system_tessdata(lang) else {
        eprintln!(
            "[skipped] fixture/{lang}: no {lang}.traineddata on the system (set TESSDATA_PREFIX)"
        );
        return;
    };
    let e = load_engine(&model);
    let mut fails = vec![];
    let mut n = 0;
    for (file, l, want) in cases() {
        if l != lang {
            continue;
        }
        n += 1;
        let img = load_gray(&data_dir().join(&file));
        let got = norm(&ocr_text(&e, &img, false));
        if got != norm(&want) {
            fails.push(format!("  {file}: rust=[{got}] tesseract=[{want}]"));
        }
    }
    assert!(n > 0, "no {lang} rows in expected.tsv");
    finish(
        &format!("fixture/{lang} PSM13 text equality ({})", model.display()),
        n,
        &fails,
    );
}

#[test]
fn fixture_eng_psm13_text() {
    run_lang("eng");
}

#[test]
fn fixture_tur_psm13_text() {
    run_lang("tur");
}

/// The multi-threaded batch API must be identical to the single-threaded result (determinism).
#[test]
fn fixture_batch_api_matches_single_thread() {
    let Some(model) = system_tessdata("tur") else {
        eprintln!("[skipped] fixture/batch: no tur.traineddata on the system");
        return;
    };
    let e = load_engine(&model);
    let imgs: Vec<_> = cases()
        .iter()
        .filter(|c| c.1 == "tur")
        .map(|c| load_gray(&data_dir().join(&c.0)))
        .collect();
    let single = ocr_batch(&e, &imgs, 1);
    let multi = ocr_batch(&e, &imgs, 4);
    assert_eq!(single, multi);
}
