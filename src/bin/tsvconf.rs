//! tsvconf <traineddata> <img>...  : writes "file<TAB>word conf word conf ..." per line
//! (in Tesseract TSV `conf` column format, %f). No crop (for PSM 13 comparison), invert 0.7.
use std::process::ExitCode;
use tesseroxide::Pix;
use tesseroxide::engine::{Engine, Options};

fn main() -> ExitCode {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 3 {
        eprintln!("usage: tsvconf <traineddata> <img>...");
        return ExitCode::from(2);
    }
    let e = match Engine::load(&a[1]) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    let opt = Options {
        invert_threshold: 0.7,
        use_dict: true,
        tight_crop: false,
        ..Options::default()
    };
    let mut s = e.session();
    let mut failed = false;
    for p in &a[2..] {
        let mut out = String::new();
        match Pix::open(p).and_then(|g| s.recognize_line(&g, &opt)) {
            Ok(r) => {
                for w in &r.words {
                    out.push_str(&format!("{} {:.6} ", w.text, w.confidence()));
                }
            }
            Err(err) => {
                eprintln!("error: {p}: {err}");
                failed = true;
            }
        }
        println!("{p}\t{}", out.trim_end());
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
