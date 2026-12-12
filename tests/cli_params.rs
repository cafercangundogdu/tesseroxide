//! Command line: parameters that are accepted but not implemented (docs/parameters.md) are named on stderr, and
//! nothing else changes. Needs the eng model installed on the system (TESSDATA_PREFIX, Homebrew, distribution
//! packages); skipped otherwise.

mod common;

use std::path::Path;
use std::process::{Command, Output};

const WARNING: &str = "Warning: The parameter 'textord_heavy_nr' is not implemented in tesseroxide and has no effect.\n";

fn run(tessdata: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tesseroxide"))
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/eng000.png"))
        .args(["stdout", "--psm", "7", "--tessdata-dir"])
        .arg(tessdata)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn parameters_without_effect_are_named() {
    let Some(model) = common::system_tessdata("eng") else {
        eprintln!("[skipped] no eng.traineddata on the system (set TESSDATA_PREFIX)");
        return;
    };
    let tessdata = model.parent().unwrap();
    let plain = run(tessdata, &[]);
    assert!(plain.status.success() && !plain.stdout.is_empty());
    let messages = String::from_utf8(plain.stderr).unwrap();

    let check = |args: &[&str], warning: &str| {
        let o = run(tessdata, args);
        assert_eq!(o.status, plain.status, "{args:?}");
        assert_eq!(o.stdout, plain.stdout, "{args:?}");
        assert_eq!(
            String::from_utf8(o.stderr).unwrap(),
            format!("{warning}{messages}"),
            "{args:?}"
        );
    };
    check(&["-c", "textord_heavy_nr=1"], WARNING);
    let config =
        std::env::temp_dir().join(format!("tesseroxide-cli-params-{}", std::process::id()));
    std::fs::write(&config, "textord_heavy_nr 1\n").unwrap();
    check(&[config.to_str().unwrap()], WARNING);
    std::fs::remove_file(&config).unwrap();

    check(&["-c", "textord_heavy_nr=0"], ""); // the default value
    check(&["-c", "wordrec_enable_assoc=0"], ""); // legacy engine
    check(&["-c", "textord_debug_tabfind=1"], ""); // debugging
}

#[test]
fn listing_parameters_does_not_warn() {
    let o = Command::new(env!("CARGO_BIN_EXE_tesseroxide"))
        .args(["none", "out", "--print-parameters", "-c"])
        .arg("textord_heavy_nr=1")
        .output()
        .unwrap();
    assert!(o.status.success());
    assert!(o.stderr.is_empty());
}
