//! ocr <traineddata> <img>...   Writes "path<TAB>text" for each line; timing summary to stderr.
//! env: TIGHT=0 (crop off), INV=0.7, NODICT=1, REPS=n, THREADS=n, TESSEROXIDE_QOS=class (macOS), BOX=1 (also write recognition-unit boxes),
//!      CONF=1 (also write the Tesseract TSV `conf` values per word)
//! Files that cannot be read/processed are reported to stderr, the rest are processed; exit code 1 if there was an error.
use std::process::ExitCode;
use std::time::Instant;
use tesseroxide::{Engine, LineOutput, Options, Pix};

fn env<T: std::str::FromStr>(k: &str, d: T) -> T {
    std::env::var(k)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(d)
}

fn main() -> ExitCode {
    // TESSEROXIDE_QOS=user-initiated|utility|... (macOS; main thread only: std::thread does not inherit it)
    tesseroxide::platform::apply_env_qos();
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 3 {
        eprintln!(
            "usage: {} <traineddata> <image.png>...",
            a.first().map_or("ocr", |s| s.as_str())
        );
        return ExitCode::from(2);
    }
    let t = Instant::now();
    let e = match Engine::load(&a[1]) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    let load_ms = t.elapsed().as_secs_f64() * 1e3;
    let opt = Options {
        invert_threshold: env("INV", 0.7),
        use_dict: std::env::var_os("NODICT").is_none(),
        tight_crop: std::env::var("TIGHT").map_or(true, |v| v != "0"),
        ..Options::default()
    };
    let show_box = std::env::var_os("BOX").is_some();
    let reps: usize = env("REPS", 1usize).max(1);
    let threads: usize = env("THREADS", 0);
    let mut failed = false;
    let mut paths = vec![];
    let mut imgs = vec![];
    for p in &a[2..] {
        match Pix::open(p) {
            Ok(i) => {
                paths.push(p.as_str());
                imgs.push(i);
            }
            Err(err) => {
                eprintln!("error: {err}");
                failed = true;
            }
        }
    }
    let show_conf = std::env::var_os("CONF").is_some();
    let print = |p: &str, r: &tesseroxide::Result<LineOutput>| match r {
        Ok(r) => {
            let mut line = format!("{p}\t{}", r.text);
            if show_box {
                line += &format!("\t{:?}", r.parts.iter().map(|p| p.crop).collect::<Vec<_>>());
            }
            if show_conf {
                let c: Vec<String> = r
                    .words
                    .iter()
                    .map(|w| format!("{} {:.6}", w.text, w.confidence()))
                    .collect();
                line += &format!("\t{}", c.join(" "));
            }
            println!("{line}");
        }
        Err(err) => {
            eprintln!("error: {p}: {err}");
            println!("{p}\t");
        }
    };
    if threads > 0 {
        let mut best = f64::MAX;
        let mut outs = vec![];
        for _ in 0..reps {
            let st = Instant::now();
            outs = e.recognize_lines(&imgs, &opt, threads);
            best = best.min(st.elapsed().as_secs_f64() * 1e3);
        }
        for (p, r) in paths.iter().zip(&outs) {
            failed |= r.is_err();
            print(p, r);
        }
        let n = imgs.len().max(1) as f64;
        eprintln!(
            "batch: {} lines, {threads} thread, best {best:.1} ms -> {:.0} lines/s ({:.2} ms/line)",
            imgs.len(),
            n / best * 1e3,
            best / n
        );
        return if failed {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        };
    }
    let mut s = e.session();
    let mut times = vec![];
    let (mut tc, mut tp, mut tf, mut td) = (0.0, 0.0, 0.0, 0.0);
    for (p, g) in paths.iter().zip(&imgs) {
        let mut last = None;
        for _ in 0..reps {
            let st = Instant::now();
            let r = s.recognize_line(g, &opt);
            times.push(st.elapsed().as_secs_f64() * 1e3);
            if let Ok(r) = &r {
                tc += r.timings.crop_ms;
                tp += r.timings.prep_ms;
                tf += r.timings.forward_ms;
                td += r.timings.decode_ms;
            }
            last = Some(r);
        }
        if let Some(r) = last {
            failed |= r.is_err();
            print(p, &r);
        }
    }
    if !times.is_empty() {
        times.sort_by(|x, y| x.total_cmp(y));
        let n = times.len() as f64;
        eprintln!(
            "load={load_ms:.1}ms n={} p50={:.2}ms p90={:.2}ms avg={:.2}ms | crop={:.3} prep={:.3} forward={:.3} beam={:.3} ms/line",
            times.len(),
            times[times.len() / 2],
            times[times.len() * 9 / 10],
            times.iter().sum::<f64>() / n,
            tc / n,
            tp / n,
            tf / n,
            td / n
        );
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
