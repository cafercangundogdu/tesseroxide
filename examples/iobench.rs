//! Image decode / JPEG encode timing:
//! `cargo run --release --features dev-tools --example iobench -- [-n N] [--enc Q] files...`
//! Prints min and median wall time per file. Thread count follows `TESSEROXIDE_THREADS`.
use std::time::Instant;

fn stats(mut t: Vec<f64>) -> (f64, f64) {
    t.sort_by(|a, b| a.partial_cmp(b).unwrap());
    (t[0], t[t.len() / 2])
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut n = 9usize;
    let mut enc: Option<i32> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-n" => {
                n = args[i + 1].parse().expect("-n N");
                args.drain(i..i + 2);
            }
            "--enc" => {
                enc = Some(args[i + 1].parse().expect("--enc Q"));
                args.drain(i..i + 2);
            }
            _ => i += 1,
        }
    }
    for f in &args {
        let bytes = std::fs::read(f).expect("read");
        let name = std::path::Path::new(f)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let mut times = Vec::new();
        let mut last = None;
        for _ in 0..n {
            let t = Instant::now();
            let r = tesseroxide::io::decode(&bytes);
            times.push(t.elapsed().as_secs_f64() * 1e3);
            last = Some(r);
        }
        let img = match last.expect("n >= 1") {
            Ok(mut v) => v.remove(0),
            Err(e) => {
                println!("{name}: error {e}");
                continue;
            }
        };
        let (mn, md) = stats(times);
        let ph = img.values().iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &v| {
            (h ^ v as u64).wrapping_mul(0x100_0000_01b3)
        });
        println!(
            "{name:32} {:5}x{:5}x{:2} {ph:016x} decode min {mn:8.2} med {md:8.2} ms",
            img.w, img.h, img.depth
        );
        if let Some(q) = enc.filter(|_| img.depth == 8 || img.depth == 32) {
            let mut times = Vec::new();
            let (mut len, mut hash) = (0, 0u64);
            for _ in 0..n {
                let t = Instant::now();
                let (d, _) = tesseroxide::render::bench_jpeg_encode(&img, q);
                times.push(t.elapsed().as_secs_f64() * 1e3);
                len = d.len();
                hash = d.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
                    (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
                });
            }
            let (mn, md) = stats(times);
            println!("{name:32} encode q{q} {len:9} B {hash:016x} min {mn:8.2} med {md:8.2} ms");
        }
    }
}
