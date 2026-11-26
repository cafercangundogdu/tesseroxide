//! Model loading from memory (`TessBaseAPI::Init(data, data_size, language, ...)`, C API `Init5`): the
//! stderr lines of Tesseract 5.5.4 (checked with Homebrew libtesseract 5.5.4 through `TessBaseAPIInit5`).
//! `Init` passes the language as the datapath, so the failure lines name `<lang>/<lang>.traineddata`.
//! The broken models are made from the system eng model; skipped without one.

mod common;

use common::system_tessdata;
use tesseroxide::compat::adapter::load_language_bytes;

fn eng() -> Option<Vec<u8>> {
    match system_tessdata("eng") {
        Some(p) => Some(std::fs::read(p).unwrap()),
        None => {
            eprintln!(
                "[skipped] model_load_memory: no eng.traineddata on the system (set TESSDATA_PREFIX)"
            );
            None
        }
    }
}

/// Sets the offset of component `idx` in the traineddata header to -1 (component absent).
fn drop_component(model: &[u8], idx: usize) -> Vec<u8> {
    let mut m = model.to_vec();
    let at = 4 + 8 * idx;
    m[at..at + 8].copy_from_slice(&(-1i64).to_le_bytes());
    m
}

fn errors(lang: &str, data: &[u8], vars: &[(String, String)]) -> Vec<String> {
    // a TESSDATA_PREFIX that does not exist would add main_setup's warning line
    if std::env::var_os("TESSDATA_PREFIX").is_some_and(|p| !std::path::Path::new(&p).exists()) {
        return vec![];
    }
    match load_language_bytes(lang, data, &[], vars) {
        Ok(_) => panic!("{lang}: loaded"),
        Err(m) => m,
    }
}

#[test]
fn memory_model_without_lstm_component() {
    let Some(m) = eng() else { return };
    let nolstm = drop_component(&m, 17);
    let legacy = "Error: Tesseract (legacy) engine requested, but components are not present in eng/eng.traineddata!!";
    let e = errors("eng", &nolstm, &[]);
    if e.is_empty() {
        return;
    }
    assert_eq!(e, [legacy, "Failed loading language 'eng'"]);
    let e = errors(
        "eng",
        &nolstm,
        &[("tessedit_ocr_engine_mode".into(), "1".into())],
    );
    assert_eq!(
        e,
        [
            "Error: LSTM requested, but not present!! Loading tesseract.",
            legacy,
            "Failed loading language 'eng'"
        ]
    );
}

#[test]
fn memory_model_rejected_lstm() {
    let Some(m) = eng() else { return };
    // an LSTM component cut to its first 40 bytes: the network cannot be deserialized
    let lstm_off = i64::from_le_bytes(m[4 + 8 * 17..4 + 8 * 18].try_into().unwrap()) as usize;
    let mut cut = m[..lstm_off + 40].to_vec();
    let n = i32::from_le_bytes(cut[..4].try_into().unwrap()) as usize;
    for k in 18..n {
        cut[4 + 8 * k..4 + 8 * (k + 1)].copy_from_slice(&(-1i64).to_le_bytes());
    }
    let e = errors("eng", &cut, &[]);
    if e.is_empty() {
        return;
    }
    assert_eq!(
        e,
        [
            "Error: Failed to load the LSTM model from eng/eng.traineddata",
            "Failed loading language 'eng'"
        ]
    );
}

#[test]
fn memory_garbage_falls_back_to_the_file() {
    let e = errors("nosuchlang", b"not a traineddata file at all", &[]);
    if e.is_empty() {
        return;
    }
    assert_eq!(
        e,
        [
            "Error opening data file nosuchlang/nosuchlang.traineddata",
            "Please make sure the TESSDATA_PREFIX environment variable is set to your \"tessdata\" directory.",
            "Failed loading language 'nosuchlang'",
        ]
    );
}
