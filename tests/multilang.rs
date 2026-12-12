//! Language choice per word (`-l eng+tur`) against Tesseract 5.5.4, for words in which one of the languages recognizes
//! nothing: tests/data/multilang/*.png are rendered lines with remnants of the line above, which eng reads as "Oe" and
//! "——-" and tur not at all. Tesseract compares such a word with a fake one that has the rating 10 per blob.
//! Needs the int8 (tessdata_fast) eng and tur models installed on the system (TESSDATA_PREFIX, Homebrew,
//! distribution packages); skipped otherwise.

mod common;

use common::system_tessdata;
use std::path::PathBuf;
use tesseroxide::Pix;
use tesseroxide::compat::TessApi;
use tesseroxide::multilang::MultiEngine;

/// (image, languages, output of `tesseract <image> - --psm 7 -l <languages>`)
const CASES: [(&str, &str, &str); 4] = [
    ("eng.png", "eng+tur", "payment fox #4521 brown Oe ;"),
    ("eng.png", "tur+eng", "payment fox #4521 brown Oe ;"),
    (
        "tur.png",
        "eng+tur",
        "‘sirketi dairesi aires pekemritartodene ——-",
    ),
    (
        "tur.png",
        "tur+eng",
        "şirketi dairesi aires pekemritartodene ——-",
    ),
];

fn image(name: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/multilang")
        .join(name);
    p.to_str().unwrap().to_string()
}

/// Directory with both models
fn tessdata(test: &str) -> Option<PathBuf> {
    let dir = system_tessdata("tur").map(|m| m.parent().unwrap().to_path_buf());
    let dir = dir.filter(|d| d.join("eng.traineddata").is_file());
    if dir.is_none() {
        eprintln!("[skipped] {test}: no eng and tur models on the system (set TESSDATA_PREFIX)");
    }
    dir
}

#[test]
fn page_keeps_words_the_other_language_cannot_read() {
    let Some(td) = tessdata("multilang/page") else {
        return;
    };
    for (file, langs, want) in CASES {
        let mut api = TessApi::new();
        api.init(Some(td.to_str().unwrap()), Some(langs), 3, &[], &[])
            .unwrap();
        api.set_page_seg_mode(7);
        api.set_image_file(&image(file)).unwrap();
        assert_eq!(
            api.utf8_text().unwrap(),
            format!("{want}\n"),
            "{file} -l {langs}"
        );
    }
}

#[test]
fn line_keeps_words_the_other_language_cannot_read() {
    let Some(td) = tessdata("multilang/line") else {
        return;
    };
    for (file, langs, want) in CASES {
        let mut m = MultiEngine::load(&td, langs, &[], &[]).unwrap();
        m.set_page_seg_mode(7);
        let pix = Pix::open(&image(file)).unwrap();
        let r = m.session().recognize_line(&pix).unwrap();
        assert_eq!(r.text, want, "{file} -l {langs}");
    }
}
