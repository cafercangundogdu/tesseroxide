//! linecmp <traineddata> <prefix> <img>... : end-to-end Rust (no crop) vs Tesseract RecognizeLine+beam (prefixNN.beam/.out)
use std::process::ExitCode;
use tesseroxide::{Engine, Options, Pix};

fn run(a: &[String]) -> Result<(usize, usize), String> {
    let e = Engine::load(&a[1]).map_err(|e| e.to_string())?;
    let inv: f32 = std::env::var("INV")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.0);
    let opt = Options {
        invert_threshold: inv,
        use_dict: true,
        tight_crop: false,
        ..Options::default()
    };
    let mut s = e.session();
    let (mut ok, mut n, mut tok) = (0, 0, 0);
    for (i, img) in a[3..].iter().enumerate() {
        let p = format!("{}{:02}", a[2], i);
        n += 1;
        let r = match Pix::open(img).and_then(|g| s.recognize_line(&g, &opt)) {
            Ok(r) => r,
            Err(err) => {
                println!("{img}: ERROR {err}");
                continue;
            }
        };
        let refb =
            std::fs::read_to_string(format!("{p}.beam")).map_err(|e| format!("{p}.beam: {e}"))?;
        let get = |k: &str| {
            refb.lines()
                .find(|l| l.starts_with(&format!("{k} ")))
                .map(|l| l[k.len() + 1..].to_string())
                .unwrap_or_default()
        };
        let words_ref = get("words");
        let certs_ref: Vec<f32> = get("dict.certs")
            .split_whitespace()
            .filter_map(|x| x.parse().ok())
            .collect();
        let wj = r
            .raw
            .words
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join("|");
        let certs_same = certs_ref.len() == r.raw.certs.len()
            && certs_ref
                .iter()
                .zip(&r.raw.certs)
                .all(|(x, y)| x.to_bits() == y.to_bits());
        let same = wj == words_ref && certs_same;
        if same {
            ok += 1;
        }
        if wj == words_ref {
            tok += 1;
        }
        println!(
            "{img}: {} inv={} | {wj}{}",
            if same { "SAME" } else { "DIFFERENT" },
            r.inverted,
            if same {
                String::new()
            } else {
                format!("  <> ref {words_ref}")
            }
        );
    }
    println!("end to end exact: {ok}/{n}   text same: {tok}/{n}");
    Ok((ok, n))
}

fn main() -> ExitCode {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 {
        eprintln!("usage: linecmp <traineddata> <prefix> <img>...");
        return ExitCode::from(2);
    }
    match run(&a) {
        Ok((ok, n)) if ok == n => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
