//! prepcmp <traineddata> (<png> <prefix>)... : compare the Rust preprocessing output with the Tesseract dump (.in)
//! Note: `prepare` is the gray path; color PNGs are passed converted to luminance.
use std::process::ExitCode;
use std::time::Instant;
use tesseroxide::{Gray, act::TRand, forward::Data, model::Model, preprocess::prepare};

fn run(a: &[String]) -> Result<bool, String> {
    let m = Model::load(&a[1])?;
    println!(
        "input_height={} xscale={}",
        m.input_height(),
        m.x_scale_factor()
    );
    let (mut ok, mut n) = (0, 0);
    let mut tot = 0.0;
    for pair in a[2..].chunks(2) {
        let [png, prefix] = pair else {
            return Err("missing image/prefix pairs".into());
        };
        let img = Gray::load_png(png).map_err(|e| e.to_string())?;
        let mut rng = TRand::new(0);
        let s = Instant::now();
        let reps = 50;
        let mut p = None;
        for _ in 0..reps {
            p = Some(
                prepare(
                    &img,
                    m.input_height(),
                    m.x_scale_factor(),
                    m.int_mode,
                    &mut rng,
                )
                .map_err(|e| format!("{png}: {e}"))?,
            );
        }
        tot += s.elapsed().as_secs_f64() * 1e3 / reps as f64;
        let p = p.expect("reps > 0");
        let b = std::fs::read(format!("{prefix}.in")).map_err(|e| format!("{prefix}.in: {e}"))?;
        if b.len() < 16 {
            return Err(format!("{prefix}.in: short file"));
        }
        let hdr: Vec<i32> = (0..4)
            .map(|i| i32::from_le_bytes([b[i * 4], b[i * 4 + 1], b[i * 4 + 2], b[i * 4 + 3]]))
            .collect();
        let body = &b[16..];
        let (same, ndiff, maxd) = match &p.input.d {
            Data::I(v) => {
                let r: Vec<i8> = body.iter().map(|&x| x as i8).collect();
                let nd = v.iter().zip(&r).filter(|(a, b)| a != b).count();
                let md = v
                    .iter()
                    .zip(&r)
                    .map(|(a, b)| (*a as i32 - *b as i32).abs())
                    .max()
                    .unwrap_or(0) as f32;
                (v.len() == r.len() && nd == 0, nd, md)
            }
            Data::F(v) => {
                let r: Vec<f32> = body
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                    .collect();
                let nd = v
                    .iter()
                    .zip(&r)
                    .filter(|(a, b)| a.to_bits() != b.to_bits())
                    .count();
                let md = v
                    .iter()
                    .zip(&r)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0f32, f32::max);
                (v.len() == r.len() && nd == 0, nd, md)
            }
        };
        println!(
            "{png}: rust {}x{} ref {}x{} | same={same} diff_elements={ndiff} maxdiff={maxd}",
            p.input.h, p.input.w, hdr[0], hdr[1]
        );
        n += 1;
        if same && p.input.w == hdr[1] as usize {
            ok += 1;
        }
    }
    println!("exact {ok}/{n}  prep avg {:.3} ms", tot / n.max(1) as f64);
    Ok(ok == n)
}

fn main() -> ExitCode {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 {
        eprintln!("usage: prepcmp <traineddata> (<png> <prefix>)...");
        return ExitCode::from(2);
    }
    match run(&a) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
