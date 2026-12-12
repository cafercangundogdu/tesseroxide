//! mlcmp <tessdata_dir> <langs> <psm> [-c name=value]... [--conf] [config...] -- <img>...
//! Multilingual (`-l eng+tur`) and parameterized line recognition; writes "file<TAB>text" per line
//! (`--conf`: then "<TAB>word:conf:lang ..."). For comparison with the Tesseract CLI (ref/lang/cmp_ml.sh).
//! `--boxes <file>`: unit boxes supplied externally ("path<TAB>x y w h<TAB>..."; output of ref/lang/rawbox);
//! `--print-rawbox`: writes the PSM 13 approximate word box.
use std::path::Path;
use std::process::ExitCode;
use tesseroxide::Pix;
use tesseroxide::multilang::MultiEngine;
use tesseroxide::page::recog::UnitWerd;

fn main() -> ExitCode {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 5 {
        eprintln!(
            "usage: mlcmp <tessdata> <langs> <psm> [-c name=value]... [--conf] [config...] -- <img>..."
        );
        return ExitCode::from(2);
    }
    let (mut vars, mut configs, mut conf) = (vec![], vec![], false);
    let mut boxes: std::collections::HashMap<String, Vec<(usize, usize, usize, usize)>> =
        Default::default();
    let mut print_rawbox = false;
    let mut i = 4;
    while i < a.len() && a[i] != "--" {
        if a[i] == "-c" && i + 1 < a.len() {
            let (k, v) = a[i + 1].split_once('=').unwrap_or((&a[i + 1], ""));
            vars.push((k.to_string(), v.to_string()));
            i += 2;
        } else if a[i] == "--boxes" && i + 1 < a.len() {
            for l in std::fs::read_to_string(&a[i + 1])
                .unwrap_or_default()
                .lines()
            {
                let mut f = l.split('\t');
                let p = f.next().unwrap_or("").to_string();
                let v = f
                    .map(|b| {
                        let n: Vec<usize> = b.split(' ').map(|x| x.parse().unwrap_or(0)).collect();
                        (n[0], n[1], n[2], n[3])
                    })
                    .collect();
                boxes.insert(p, v);
            }
            i += 2;
        } else if a[i] == "--print-rawbox" {
            print_rawbox = true;
            i += 1;
        } else if a[i] == "--conf" {
            conf = true;
            i += 1;
        } else {
            configs.push(a[i].clone());
            i += 1;
        }
    }
    let mut m = match MultiEngine::load(Path::new(&a[1]), &a[2], &configs, &vars) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    for w in &m.warnings {
        eprintln!("{w}");
    }
    // --psm: TessBaseAPI::SetPageSegMode (main language only)
    m.set_page_seg_mode(a[3].parse().unwrap_or(7));
    let mut s = m.session();
    let mut failed = false;
    let t0 = std::time::Instant::now();
    let imgs = &a[(i + 1).min(a.len())..];
    for p in imgs {
        if print_rawbox {
            if let Ok(g) = Pix::open(p) {
                let b = tesseroxide::multilang::raw_line_word_box((&g).into());
                println!("{p}\t{} {} {} {}", b.0, b.1, b.2, b.3);
            }
            continue;
        }
        let r = Pix::open(p).and_then(|g| match boxes.get(p) {
            None => s.recognize_line(&g),
            Some(bx) => {
                s.reset_page();
                let mut units = vec![];
                for &b in bx {
                    units.push(s.recognize_unit((&g).into(), b, UnitWerd::from_crop(b))?);
                }
                Ok(tesseroxide::multilang::MultiLineOutput::from_units(units))
            }
        });
        match r {
            Ok(r) => {
                let preserve = m.main_params().bool("preserve_interword_spaces");
                let text = if preserve {
                    r.text_preserving(true)
                } else {
                    r.text.clone()
                };
                let mut line = format!("{p}\t{text}");
                if conf {
                    line.push('\t');
                    let ws: Vec<String> = r
                        .words
                        .iter()
                        .filter(|w| !w.word.text.trim().is_empty())
                        .map(|w| {
                            format!(
                                "{}:{:.6}:{}",
                                w.word.text,
                                w.word.confidence(),
                                m.langs[w.lang].code
                            )
                        })
                        .collect();
                    line.push_str(&ws.join(" "));
                }
                println!("{line}");
            }
            Err(e) => {
                eprintln!("error: {p}: {e}");
                println!("{p}\t");
                failed = true;
            }
        }
    }
    eprintln!(
        "{} lines, avg {:.2} ms",
        imgs.len(),
        t0.elapsed().as_secs_f64() * 1e3 / imgs.len().max(1) as f64
    );
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
