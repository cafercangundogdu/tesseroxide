//! realbench — real-data benchmark (roadmap 6.1). Called by `scripts/realbench.sh`.
//!
//!   realbench line <tessdata_dir> <crop_dir> [tesseract.tsv]
//!   realbench page <tessdata_dir> <crop_dir>          (TODO: not implemented yet)
//!
//! `line`: recognizes each line in `<crop>/manifest.tsv` (file, lang, gt, source, x, y, w, h; see scripts/realdata_crops.py)
//! with tesseroxide using the default options (PSM 7 crop path) on a single thread, and writes
//! `<crop>/tesseroxide.tsv` (file, text, ms, status). If `tesseract.tsv` (tessocr output: path<TAB>text)
//! is given, prints a summary: identical-text ratio, CER against GT (tesseroxide / Tesseract; only lines with GT),
//! and tesseroxide per-line time. Mismatches are written to `<crop>/diff.tsv`.
use std::collections::HashMap;
use std::io::Write;
use std::time::Instant;
use tesseroxide::{Engine, Options, Pix};

fn lev(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j + 1] + 1)
                .min(cur[j] + 1)
                .min(prev[j] + usize::from(ca != cb));
        }
        prev = cur;
    }
    prev[b.len()]
}

struct Row {
    file: String,
    lang: String,
    gt: String,
}

fn read_manifest(dir: &str) -> Vec<Row> {
    let s = std::fs::read_to_string(format!("{dir}/manifest.tsv"))
        .expect("could not read manifest.tsv");
    s.lines()
        .filter(|l| !l.is_empty())
        .map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            Row {
                file: c[0].to_string(),
                lang: c.get(1).unwrap_or(&"eng").to_string(),
                gt: c.get(2).unwrap_or(&"").to_string(),
            }
        })
        .collect()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 {
        eprintln!("usage: realbench line|page <tessdata> <crop_dir> [tesseract.tsv]");
        std::process::exit(2);
    }
    let (mode, td, dir) = (a[1].as_str(), a[2].as_str(), a[3].as_str());
    if mode == "page" {
        // TODO(6.1): page mode with `Engine::recognize_page`: for each page in pages.tsv, tesseroxide page
        // text ↔ Tesseract `--psm 3` text (identical-text ratio, page CER, line-box match, time).
        eprintln!("page mode is not implemented yet (roadmap 6.1)");
        std::process::exit(3);
    }
    let rows = read_manifest(dir);
    let mut engines: HashMap<String, Engine> = HashMap::new();
    for r in &rows {
        if !engines.contains_key(&r.lang) {
            let e = Engine::load(&format!("{td}/{}.traineddata", r.lang))
                .unwrap_or_else(|e| panic!("model {}: {e}", r.lang));
            engines.insert(r.lang.clone(), e);
        }
    }
    // one session per language (buffers are reused as in real use)
    let mut sessions: HashMap<&str, tesseroxide::Session<'_>> = engines
        .iter()
        .map(|(l, e)| (l.as_str(), e.session()))
        .collect();
    let opt = Options::default();
    let mut out = std::fs::File::create(format!("{dir}/tesseroxide.tsv")).unwrap();
    let mut texts: HashMap<String, String> = HashMap::new();
    let (mut total_ms, mut n_ok, mut n_err) = (0.0f64, 0usize, 0usize);
    for r in &rows {
        let s = sessions.get_mut(r.lang.as_str()).unwrap();
        let img = match Pix::open(&format!("{dir}/{}", r.file)) {
            Ok(i) => i,
            Err(err) => {
                writeln!(out, "{}\t\t0\terr:{err}", r.file).unwrap();
                n_err += 1;
                continue;
            }
        };
        let t = Instant::now();
        let res = s.recognize_line(&img, &opt);
        let ms = t.elapsed().as_secs_f64() * 1e3;
        total_ms += ms;
        let (text, st) = match res {
            Ok(o) => {
                n_ok += 1;
                (o.text, "ok".to_string())
            }
            // Tesseract "Image too small to scale" -> empty text
            Err(tesseroxide::Error::ImageTooSmall { .. }) => {
                n_ok += 1;
                (String::new(), "too-small".to_string())
            }
            Err(err) => {
                n_err += 1;
                (String::new(), format!("err:{err}"))
            }
        };
        writeln!(
            out,
            "{}\t{}\t{ms:.3}\t{st}",
            r.file,
            text.replace(['\t', '\n'], " ")
        )
        .unwrap();
        texts.insert(r.file.clone(), text);
    }
    let n = rows.len().max(1);
    println!(
        "lines: {} (tesseroxide errors {n_err}), tesseroxide avg {:.2} ms/line (single thread)",
        rows.len(),
        total_ms / n as f64
    );
    let _ = n_ok;
    let Some(tf) = a.get(4) else { return };
    let mut tess: HashMap<String, String> = HashMap::new();
    for l in std::fs::read_to_string(tf)
        .expect("could not read tesseract.tsv")
        .lines()
    {
        let mut it = l.splitn(2, '\t');
        let p = it.next().unwrap_or("");
        let t = it.next().unwrap_or("").trim_end().to_string();
        let f = p.rsplit('/').next().unwrap_or(p).to_string();
        tess.insert(f, t);
    }
    let mut diff = std::fs::File::create(format!("{dir}/diff.tsv")).unwrap();
    let (mut same, mut cmp) = (0usize, 0usize);
    let (mut d_rs, mut d_ts, mut gl) = (0usize, 0usize, 0usize);
    let (mut same_ns, mut ws_only) = (0usize, 0usize);
    for r in &rows {
        let (Some(rt), Some(tt)) = (texts.get(&r.file), tess.get(&r.file)) else {
            continue;
        };
        cmp += 1;
        if rt == tt {
            same += 1;
        } else {
            if rt.split_whitespace().eq(tt.split_whitespace()) {
                ws_only += 1;
            }
            writeln!(diff, "{}\t{}\t{}\t{}", r.file, r.gt, rt, tt).unwrap();
        }
        let ns = |s: &str| s.split_whitespace().collect::<String>();
        if ns(rt) == ns(tt) {
            same_ns += 1;
        }
        if !r.gt.is_empty() {
            d_rs += lev(rt, &r.gt);
            d_ts += lev(tt, &r.gt);
            gl += r.gt.chars().count();
        }
    }
    println!(
        "same text: {same}/{cmp} (%{:.2}); whitespace-only diff: {ws_only}; same ignoring whitespace: {same_ns}/{cmp}",
        100.0 * same as f64 / cmp.max(1) as f64
    );
    if gl > 0 {
        println!(
            "CER (vs GT, {gl} chars): tesseroxide %{:.2} / Tesseract %{:.2}",
            100.0 * d_rs as f64 / gl as f64,
            100.0 * d_ts as f64 / gl as f64
        );
    }
}
