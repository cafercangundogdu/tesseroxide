//! Help texts of the command line. Expected values: the `--help-psm` / `--help-oem` output of Tesseract 5.5.4
//! in its default build (with the legacy engine), plus tesseroxide's own notes.

use std::process::Command;

const PSM: &str = "\
Page segmentation modes (PSM):
  0|osd_only                Orientation and script detection (OSD) only.
  1|auto_osd                Automatic page segmentation with OSD.
  2|auto_only               Automatic page segmentation, but no OSD, or OCR. (not implemented)
  3|auto                    Fully automatic page segmentation, but no OSD. (Default)
  4|single_column           Assume a single column of text of variable sizes.
  5|single_block_vert_text  Assume a single uniform block of vertically aligned text.
  6|single_block            Assume a single uniform block of text.
  7|single_line             Treat the image as a single text line.
  8|single_word             Treat the image as a single word.
  9|circle_word             Treat the image as a single word in a circle.
 10|single_char             Treat the image as a single character.
 11|sparse_text             Sparse text. Find as much text as possible in no particular order.
 12|sparse_text_osd         Sparse text with OSD.
 13|raw_line                Raw line. Treat the image as a single text line,
                            bypassing hacks that are Tesseract-specific.
";

const OEM: &str = "\
OCR Engine modes (OEM):
  0|tesseract_only          Legacy engine only.
  1|lstm_only               Neural nets LSTM engine only.
  2|tesseract_lstm_combined Legacy + LSTM engines.
  3|default                 Default, based on what is available.
";

const OEM_NOTE: &str =
    "\nNOTE: tesseroxide has no legacy engine; OEM 0 and 2 fall back to 1 (LSTM).\n";

fn help(arg: &str) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_tesseroxide"))
        .arg(arg)
        .output()
        .unwrap();
    assert!(o.status.success(), "{arg}");
    assert!(o.stderr.is_empty(), "{arg}");
    String::from_utf8(o.stdout).unwrap()
}

#[test]
fn psm_help_is_tesseracts() {
    assert_eq!(help("--help-psm"), PSM);
}

#[test]
fn oem_help_names_the_missing_legacy_engine() {
    assert_eq!(help("--help-oem"), format!("{OEM}{OEM_NOTE}"));
}

#[test]
fn extra_help_holds_both_tables() {
    let t = help("--help-extra");
    assert!(
        t.contains(&format!("\n{PSM}\n{OEM}{OEM_NOTE}\nSingle options:\n")),
        "{t}"
    );
    // PSM 0/1/12 work (tests/osd.rs); Tesseract prints this only when built without the legacy engine
    assert!(!t.contains("disabled"), "{t}");
}
