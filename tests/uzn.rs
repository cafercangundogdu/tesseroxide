//! UNLV zone files (`.uzn`, `page::uzn`): Tesseract-compatible API and library page API on a small fixture
//! (tests/data/uzn: Tesseract's phototest.tif plus zone files). Needs only the int8 (tessdata_fast) eng
//! model installed on the system (TESSDATA_PREFIX, Homebrew, distribution packages); skipped otherwise.
//!
//! The expected texts in tests/data/uzn/expected are Tesseract 5.5.3 CLI output (unchanged in 5.5.4) for a copy of the image
//! named after each zone file (`zones.tif` + `zones.uzn`, ...); `nozones` has no zone file.

mod common;

use common::system_tessdata;
use std::path::{Path, PathBuf};
use tesseroxide::compat::TessApi;

fn data() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
        .join("uzn")
}

fn expected(name: &str) -> String {
    std::fs::read_to_string(data().join("expected").join(name)).unwrap()
}

/// A temporary `debug_file` (the tprintf messages) for one test.
fn debug_file(test: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("tesseroxide-uzn-{test}-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

/// API initialized for `eng` with the messages going to `log`, image = the fixture, PSM `psm`.
fn new_api(model: &Path, log: &Path, psm: i32) -> TessApi {
    let mut api = TessApi::new();
    let td = model.parent().unwrap().to_str().unwrap();
    api.init(
        Some(td),
        Some("eng"),
        3,
        &[],
        &[("debug_file".into(), log.to_str().unwrap().into())],
    )
    .unwrap();
    api.set_page_seg_mode(psm);
    api.set_image_file(data().join("phototest.tif").to_str().unwrap())
        .unwrap();
    api
}

/// The input name whose zone file is `tests/data/uzn/<zone>.uzn` (the extension is replaced).
fn input_name(zone: &str) -> String {
    data()
        .join(format!("{zone}.tif"))
        .to_str()
        .unwrap()
        .to_string()
}

fn model() -> Option<PathBuf> {
    let m = system_tessdata("eng");
    if m.is_none() {
        eprintln!("[skipped] uzn: no eng.traineddata on the system (set TESSDATA_PREFIX)");
    }
    m
}

fn log_text(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

#[test]
fn uzn_zones_replace_layout_analysis() {
    let Some(model) = model() else { return };
    for psm in [6, 7, 11] {
        let log = debug_file(&format!("zones{psm}"));
        let mut api = new_api(&model, &log, psm);
        api.set_input_name(&input_name("zones"));
        let got = api.utf8_text().unwrap();
        assert_eq!(got, expected(&format!("zones.psm{psm}.txt")), "psm {psm}");
        let msg = format!("UZN file {} loaded.", data().join("zones.uzn").display());
        assert!(
            log_text(&log).contains(&msg),
            "psm {psm}: no zone file message in {:?}",
            log_text(&log)
        );
        let _ = std::fs::remove_file(&log);
    }
}

#[test]
fn uzn_tsv_blocks_in_zone_order() {
    let Some(model) = model() else { return };
    let log = debug_file("tsv");
    let mut api = new_api(&model, &log, 6);
    api.set_input_name(&input_name("zones"));
    let got = String::from_utf8(
        api.render_document(tesseroxide::compat::adapter::OutputFormat::Tsv)
            .unwrap(),
    )
    .unwrap();
    assert_tsv_eq(&got, &expected("zones.psm6.tsv"));
    let _ = std::fs::remove_file(&log);
}

/// Does this build round the word confidences like the Tesseract that produced the expected files (macOS
/// arm64, clang)? Tesseract's confidences are floats printed with 6 decimals, and whether `100 + 5 * certainty`
/// and the activation interpolation are contracted into FMA depends on the build target (`act::fused`):
/// on aarch64 (clang or GCC) they are, on x86-64 (no FMA in the base ISA) and MSVC they are not, so there
/// a confidence can legitimately end in different digits (one word: an x86-64 GCC 15 build of Tesseract prints
/// 96.823975, macOS arm64 and an x86-64-v3 GCC 15 build print 96.823967).
fn confidences_exact_here() -> bool {
    use tesseroxide::act::{Site, fused};
    fused(Site::WordConfidence) && fused(Site::ActInterp) && fused(Site::LstmCellAcc)
}

/// TSV equality: byte for byte where [`confidences_exact_here`], otherwise every column except `conf`
/// byte for byte (levels, block/paragraph/line/word numbers, boxes, text: the zone order) and `conf`
/// within 0.01.
fn assert_tsv_eq(got: &str, want: &str) {
    if confidences_exact_here() {
        assert_eq!(got, want);
        return;
    }
    let (g, w): (Vec<&str>, Vec<&str>) = (got.lines().collect(), want.lines().collect());
    assert_eq!(g.len(), w.len(), "row count\n got: {got}\nwant: {want}");
    assert_eq!(got.ends_with('\n'), want.ends_with('\n'));
    for (i, (g, w)) in g.iter().zip(&w).enumerate() {
        let (gc, wc): (Vec<&str>, Vec<&str>) = (g.split('\t').collect(), w.split('\t').collect());
        assert_eq!(gc.len(), 12, "row {i}: {g:?}");
        assert_eq!(gc.len(), wc.len(), "row {i}: {g:?} vs {w:?}");
        for c in (0..12).filter(|&c| c != 10) {
            assert_eq!(gc[c], wc[c], "row {i} column {c}: {g:?} vs {w:?}");
        }
        if i == 0 {
            assert_eq!(gc[10], wc[10]);
            continue;
        }
        let (a, b): (f64, f64) = (gc[10].parse().unwrap(), wc[10].parse().unwrap());
        assert!((a - b).abs() <= 0.01, "row {i} conf: {g:?} vs {w:?}");
        assert_eq!(a == -1.0, b == -1.0, "row {i}: {g:?} vs {w:?}");
    }
}

#[test]
fn uzn_not_read_with_column_finding_or_without_name() {
    let Some(model) = model() else { return };
    // PSM 3 finds columns: the zone file is ignored
    let log = debug_file("psm3");
    let mut api = new_api(&model, &log, 3);
    api.set_input_name(&input_name("zones"));
    assert_eq!(api.utf8_text().unwrap(), expected("zones.psm3.txt"));
    assert!(!log_text(&log).contains("UZN file"));
    let _ = std::fs::remove_file(&log);
    // no input name / a name without a zone file: normal PSM 6
    for name in ["", "nozones.tif"] {
        let log = debug_file("noname");
        let mut api = new_api(&model, &log, 6);
        api.set_input_name(&if name.is_empty() {
            String::new()
        } else {
            input_name("nozones")
        });
        assert_eq!(
            api.utf8_text().unwrap(),
            expected("nozones.psm6.txt"),
            "name {name:?}"
        );
        assert!(!log_text(&log).contains("UZN file"));
        let _ = std::fs::remove_file(&log);
    }
}

#[test]
fn uzn_empty_file_loads_but_segments_normally() {
    let Some(model) = model() else { return };
    let log = debug_file("empty");
    let mut api = new_api(&model, &log, 6);
    api.set_input_name(&input_name("empty"));
    assert_eq!(api.utf8_text().unwrap(), expected("nozones.psm6.txt"));
    assert!(log_text(&log).contains("empty.uzn loaded."));
    let _ = std::fs::remove_file(&log);
}

#[test]
fn uzn_zone_outside_image_is_an_error() {
    // Tesseract aborts (ASSERT_HOST in block_edges); tesseroxide reports an error after the message
    let Some(model) = model() else { return };
    let log = debug_file("outside");
    let mut api = new_api(&model, &log, 6);
    api.set_input_name(&input_name("outside"));
    assert!(api.recognize().is_err());
    assert!(log_text(&log).contains("outside.uzn loaded."));
    let _ = std::fs::remove_file(&log);
}

#[test]
fn uzn_library_page_options() {
    let Some(model) = model() else { return };
    let engine = tesseroxide::Engine::load(model.to_str().unwrap()).unwrap();
    let bytes = std::fs::read(data().join("phototest.tif")).unwrap();
    let (image, _) = tesseroxide::compat::adapter::decode_first_page(&bytes)
        .unwrap()
        .unwrap();
    let pix = tesseroxide::compat::adapter::page_from_image(image, None)
        .unwrap()
        .pix;
    let run = |name: Option<String>| {
        let msgs = tesseroxide::page::lparams::Messages::default();
        let opt = tesseroxide::PageOptions {
            psm: 6,
            input_name: name,
            messages: Some(msgs.clone()),
            ..Default::default()
        };
        let mut o = opt;
        o.threshold.binary_input = true;
        (engine.recognize_page(&pix, &o).unwrap(), msgs.take())
    };
    let (page, msgs) = run(Some(input_name("zones")));
    assert_eq!(
        msgs,
        vec![format!(
            "UZN file {} loaded.",
            data().join("zones.uzn").display()
        )]
    );
    // one block per zone, in file order (bottom zone first), each inside its zone (top-down y ranges)
    let tops: Vec<i32> = page.blocks.iter().map(|b| b.bbox.top).collect();
    assert_eq!(page.blocks.len(), 3, "{tops:?}");
    for (b, (y0, y1)) in page.blocks.iter().zip([(300, 450), (190, 270), (80, 140)]) {
        assert!(
            b.bbox.top >= y0 && b.bbox.bottom <= y1,
            "{:?} not in {y0}..{y1}",
            b.bbox
        );
    }
    let (page, msgs) = run(None);
    assert!(msgs.is_empty());
    assert_eq!(page.blocks.len(), 1);
}
