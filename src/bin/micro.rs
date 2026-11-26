//! micro — kernel microbenchmarks: tanh table lookup, int8 GEMV/GEMM (every available ISA),
//! f32 GEMM, quantize. Every vectorized result is compared bit-exact against the scalar reference.
use std::time::Instant;
use tesseroxide::act;
use tesseroxide::gemm::{self, Isa, PackedF32, PackedI8};

fn time<F: FnMut()>(reps: usize, mut f: F) -> f64 {
    f(); // warmup
    let t = Instant::now();
    for _ in 0..reps {
        f();
    }
    t.elapsed().as_secs_f64() * 1e6 / reps as f64
}

/// `micro io [REPS=n] <file>...`: image decoding (io::read_images) + conversion to Tesseract input
/// timings (median) and the FNV digest of the output (for before/after speedup comparison).
fn io_bench(files: &[String]) {
    let reps: usize = std::env::var("REPS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(7);
    for f in files {
        let bytes = std::fs::read(f).expect("file");
        let mut ts = vec![];
        let mut tin = vec![];
        let mut tpix = vec![];
        let mut sum = 0xcbf2_9ce4_8422_2325u64;
        for r in 0..reps {
            let t = Instant::now();
            let imgs = tesseroxide::io::decode(&bytes).expect("decode");
            ts.push(t.elapsed().as_secs_f64() * 1e3);
            let t = Instant::now();
            let ti = imgs[0].tesseract_input();
            tin.push(t.elapsed().as_secs_f64() * 1e3);
            let t = Instant::now();
            std::hint::black_box(imgs[0].to_pix());
            tpix.push(t.elapsed().as_secs_f64() * 1e3);
            if r == 0 {
                for im in imgs.iter().chain(std::iter::once(&ti)) {
                    for &v in &im.values() {
                        sum = (sum ^ v as u64).wrapping_mul(0x100_0000_01b3);
                    }
                }
            }
        }
        ts.sort_by(f64::total_cmp);
        tin.sort_by(f64::total_cmp);
        tpix.sort_by(f64::total_cmp);
        println!(
            "{f}: decode {:.2} ms, tesseract_input {:.2} ms, digest {sum:016x}, min {:.2} / {:.2} ms, to_pix {:.2} ms",
            ts[reps / 2],
            tin[reps / 2],
            ts[0],
            tin[0],
            tpix[0]
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) == Some("io") {
        io_bench(&args[2..]);
        return;
    }
    println!("active isa={:?} (auto={:?})", gemm::isa(), Isa::detect());
    let n = 1 << 20;
    let v0: Vec<f32> = (0..n)
        .map(|i| ((i * 7919) % 2000) as f32 / 100.0 - 10.0)
        .collect();
    let mut v = v0.clone();
    let us = time(10, || {
        v.copy_from_slice(&v0);
        act::tanh_slice(&mut v);
    });
    let mut s = v0.clone();
    let us_s = time(10, || {
        s.copy_from_slice(&v0);
        s.iter_mut().for_each(|x| *x = act::tanh(*x));
    });
    let same = v.iter().zip(&s).all(|(a, b)| a.to_bits() == b.to_bits());
    println!(
        "tanh: vector {:.2} ns/element, scalar {:.2} ns/element, bit-same={same}",
        us * 1e3 / n as f64,
        us_s * 1e3 / n as f64
    );
    // small slices that stay in L1 (like LSTM gates)
    for len in [768usize, 4096] {
        let src: Vec<f32> = v0[..len].to_vec();
        let mut a = src.clone();
        let t0 = time(20000, || {
            a.copy_from_slice(&src);
            act::tanh_slice(&mut a);
            std::hint::black_box(&a);
        });
        println!("tanh len={len}: {:.3} ns/element", t0 * 1e3 / len as f64);
    }
    let mut q = vec![0i8; n];
    let us = time(10, || {
        act::quantize_slice(std::hint::black_box(&v0), &mut q);
        std::hint::black_box(&q);
    });
    println!("quantize: {:.2} ns/element", us * 1e3 / n as f64);

    // int8: Lfx192 Wh (768x192) GEMV and Wx-like GEMM
    let isas = [
        Isa::Scalar,
        Isa::Avx2,
        Isa::Vnni512,
        Isa::Neon,
        Isa::NeonDot,
        Isa::I8mm,
    ];
    for &(m, k, nn) in &[
        (768usize, 192usize, 1usize),
        (768, 192, 133),
        (384, 96, 1),
        (192, 48, 150),
        (768, 96, 200),
        (16, 9, 19764),
        (192, 16, 2196),
    ] {
        let w: Vec<i8> = (0..m * k).map(|i| ((i * 31) % 255) as i32 as i8).collect();
        let x: Vec<i8> = (0..nn * k)
            .map(|i| ((i * 13 % 200) as i32 - 100) as i8)
            .collect();
        let mut refo: Option<Vec<i32>> = None;
        let mut line = format!("{m}x{k} n={nn:<4}");
        for &isa in &isas {
            if !isa.available() {
                continue;
            }
            let a = PackedI8::with_isa(&w, m, k, 0, k, isa);
            let mut out = vec![0i32; nn * a.mp];
            let macs = (m * k * nn) as f64;
            let reps = ((2e8 / macs) as usize).clamp(3, 20000);
            let reps = if isa == Isa::Scalar {
                (reps / 20).max(2)
            } else {
                reps
            };
            let us = time(reps, || {
                gemm::gemm_i8(&a, &x, k, nn, &mut out);
                std::hint::black_box(&out);
            });
            let ok = match &refo {
                None => {
                    refo = Some(out.clone());
                    true
                }
                Some(r) => *r == out,
            };
            line += &format!(
                " | {isa:?} {:.1} GMAC/s{}",
                macs / us / 1e3,
                if ok { "" } else { " WRONG!" }
            );
        }
        println!("{line}");
    }
    // f32 (best models)
    for &(m, k, nn) in &[
        (768usize, 288usize, 1usize),
        (2048, 608, 1),
        (2048, 608, 2),
        (2048, 608, 8),
        (768, 96, 200),
        (16, 9, 19764),
        (192, 16, 2196),
    ] {
        let w: Vec<f32> = (0..m * k)
            .map(|i| ((i * 31) % 255) as f32 / 255.0 - 0.5)
            .collect();
        let a = PackedF32::new(&w, m, k, 0, k);
        let x: Vec<f32> = (0..nn * a.kp)
            .map(|i| {
                if i % a.kp < k {
                    ((i * 13 % 200) as f32 - 100.0) / 100.0
                } else {
                    0.0
                }
            })
            .collect();
        let mut out = vec![0f32; nn * m];
        let macs = (m * k * nn) as f64;
        let us = time(((2e8 / macs) as usize).clamp(3, 20000), || {
            gemm::gemm_f32(&a, &x, nn, &mut out);
            std::hint::black_box(&out);
        });
        println!(
            "f32 {m}x{k} n={nn}: {:.1} GFLOP/2 ({us:.1} us)",
            macs / us / 1e3
        );
    }
}
