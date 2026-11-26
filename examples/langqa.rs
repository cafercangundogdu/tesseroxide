//! langqa <traineddata> <png>... : tesseroxide output for language QA (roadmap 1.5).
//!
//! Output (stdout, TSV):
//!   `#load<TAB>ok|err<TAB>ms<TAB>error`   (first line)
//!   `path<TAB>mode<TAB>status<TAB>ms<TAB>text`   mode: 13 (tight_crop=false) | 7 (PSM 7 crop)
//! status: `ok`, `err:<Error variant summary>` or `panic:<message>`. Panics are caught (each image
//! separate), so an image that crashes in one language does not affect the others. TAB/newline in the text is turned into a space.
//! env: MODES=13,7 (default both)
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Instant;
use tesseroxide::{Engine, Options, Pix};

fn clean(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

fn panic_msg(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        s.to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "?".into()
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 2 {
        eprintln!("usage: langqa <traineddata> <png>...");
        std::process::exit(2);
    }
    let modes: Vec<u32> = std::env::var("MODES")
        .unwrap_or_else(|_| "13,7".into())
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    // Suppress default panic messages (we catch them and write TSV), but leave the location to stderr.
    std::panic::set_hook(Box::new(|info| {
        eprintln!("PANIC: {info}");
    }));
    let t = Instant::now();
    let e = match catch_unwind(|| Engine::load(&a[1])) {
        Ok(Ok(e)) => e,
        Ok(Err(err)) => {
            println!(
                "#load\terr\t{:.1}\t{}",
                t.elapsed().as_secs_f64() * 1e3,
                clean(&err.to_string())
            );
            return;
        }
        Err(p) => {
            println!(
                "#load\tpanic\t{:.1}\t{}",
                t.elapsed().as_secs_f64() * 1e3,
                clean(&panic_msg(&*p))
            );
            return;
        }
    };
    println!("#load\tok\t{:.1}\t", t.elapsed().as_secs_f64() * 1e3);
    let mut s = e.session();
    for p in &a[2..] {
        let img = match Pix::open(p) {
            Ok(i) => i,
            Err(err) => {
                for m in &modes {
                    println!("{p}\t{m}\terr:png {}\t0\t", clean(&err.to_string()));
                }
                continue;
            }
        };
        for &m in &modes {
            let opt = Options {
                tight_crop: m != 13,
                ..Options::default()
            };
            let t = Instant::now();
            let r = catch_unwind(AssertUnwindSafe(|| s.recognize_line(&img, &opt)));
            let ms = t.elapsed().as_secs_f64() * 1e3;
            match r {
                Ok(Ok(o)) => println!("{p}\t{m}\tok\t{ms:.2}\t{}", clean(&o.text)),
                Ok(Err(err)) => println!("{p}\t{m}\terr:{}\t{ms:.2}\t", clean(&err.to_string())),
                Err(pn) => {
                    println!("{p}\t{m}\tpanic:{}\t{ms:.2}\t", clean(&panic_msg(&*pn)));
                    s = e.session();
                }
            }
        }
    }
}
