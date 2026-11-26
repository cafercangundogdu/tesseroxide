//! Rarely used page segmentation modes against Tesseract 5.5.4 (expected values: Homebrew `tesseract`
//! with the system eng model). Needs only the eng model installed on the system (TESSDATA_PREFIX,
//! Homebrew, distribution packages); skipped otherwise.
//!
//! - PSM 2 on the command line (`PSM_AUTO_ONLY` branch of tesseract.cpp `main`): orientation of the first
//!   block on stderr, no output file, exit code 0; an unreadable image gives Leptonica's lines + exit 2.
//! - PSM 2 set as a variable (`ProcessPages` -> `Recognize`): normal recognition, like PSM 3.
//! - PSM 9 (`RemoveEnclosingCircle`): tests/data/psm/stamp.pbm, a word in a ring with bumps, reads
//!   "OK7" with PSM 9 and "Cox?)" with PSM 8.

mod common;

use common::system_tessdata;
use std::path::{Path, PathBuf};
use std::process::Command;
use tesseroxide::compat::TessApi;

fn data(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
        .join(rel)
}

fn model(test: &str) -> Option<PathBuf> {
    let m = system_tessdata("eng");
    if m.is_none() {
        eprintln!("[skipped] {test}: no eng.traineddata on the system (set TESSDATA_PREFIX)");
    }
    m
}

fn tessdata(model: &Path) -> String {
    model.parent().unwrap().to_str().unwrap().to_string()
}

fn run_cli(args: &[&str]) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_tesseroxide"))
        .args(args)
        .output()
        .unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn cli_psm2_prints_orientation_and_writes_nothing() {
    let Some(m) = model("cli_psm2") else { return };
    let dir = std::env::temp_dir().join(format!("tesseroxide-psm2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let base = dir.join("out");
    let img = data("uzn/phototest.tif");
    for cfg in ["txt", "tsv", "pdf"] {
        let (rc, out, err) = run_cli(&[
            img.to_str().unwrap(),
            base.to_str().unwrap(),
            "--tessdata-dir",
            &tessdata(&m),
            "--psm",
            "2",
            cfg,
        ]);
        assert_eq!((rc, out.as_str()), (0, ""), "{cfg}: {err}");
        assert_eq!(
            err, "Orientation: 0\nWritingDirection: 0\nTextlineOrder: 2\nDeskew angle: -0.0038\n",
            "{cfg}"
        );
        assert!(
            std::fs::read_dir(&dir).unwrap().next().is_none(),
            "{cfg}: an output file was written"
        );
    }
    let missing = dir.join("missing.tif");
    let missing = missing.to_str().unwrap();
    let (rc, _, err) = run_cli(&[
        missing,
        base.to_str().unwrap(),
        "--tessdata-dir",
        &tessdata(&m),
        "--psm",
        "2",
    ]);
    assert_eq!(rc, 2);
    assert!(err.ends_with(&format!("Leptonica Error in pixRead: image file not found: {missing}\nLeptonica can't process input file: {missing}\n")), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn api_psm2_recognizes_like_psm3() {
    let Some(m) = model("api_psm2") else { return };
    let text = |psm: i32| {
        let mut api = TessApi::new();
        api.init(Some(&tessdata(&m)), Some("eng"), 3, &[], &[])
            .unwrap();
        api.set_page_seg_mode(psm);
        api.set_image_file(data("uzn/phototest.tif").to_str().unwrap())
            .unwrap();
        api.utf8_text().unwrap()
    };
    let t2 = text(2);
    assert!(
        t2.starts_with("This is a lot of 12 point text to test the\n"),
        "{t2}"
    );
    assert_eq!(t2, text(3));
}

#[test]
fn psm9_removes_the_enclosing_circle() {
    let Some(m) = model("psm9") else { return };
    let text = |psm: i32| {
        let mut api = TessApi::new();
        api.init(
            Some(&tessdata(&m)),
            Some("eng"),
            3,
            &[],
            &[("user_defined_dpi".into(), "300".into())],
        )
        .unwrap();
        api.set_page_seg_mode(psm);
        api.set_image_file(data("psm/stamp.pbm").to_str().unwrap())
            .unwrap();
        api.utf8_text().unwrap()
    };
    assert_eq!(text(9), "OK7\n");
    assert_eq!(text(8), "Cox?)\n");
}
