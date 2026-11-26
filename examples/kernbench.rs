//! kernbench — kernel microbenchmarks per implementation (pin with `taskset -c N` to compare core types).
//!
//! `cargo run --release --example kernbench [act] [i8] [f32]` (default: all). Every variant's result is
//! compared bit-exact against the scalar reference and reported as `WRONG!` otherwise.
//! Env: `REPS_SCALE` (default 1.0) multiplies the repetition counts.
use std::time::Instant;
use tesseroxide::act::{self, ActImpl};
use tesseroxide::gemm::{self, DotKind, Isa, PackedF32, PackedI8};

/// Median of 5 timings of `reps` calls, µs per call.
fn time<F: FnMut()>(reps: usize, mut f: F) -> f64 {
    f(); // warmup
    let mut ts: Vec<f64> = (0..5)
        .map(|_| {
            let t = Instant::now();
            for _ in 0..reps {
                f();
            }
            t.elapsed().as_secs_f64() * 1e6 / reps as f64
        })
        .collect();
    ts.sort_by(f64::total_cmp);
    ts[2]
}

fn scale(r: usize) -> usize {
    let s: f64 = std::env::var("REPS_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1.0);
    ((r as f64 * s) as usize).max(1)
}

fn bench_act() {
    // LSTM-like inputs: gate pre-activations, mostly in [-8, 8]
    let mut s = 0x1234_5678u32;
    let src: Vec<f32> = (0..1 << 16)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            (s as f32 / u32::MAX as f32) * 16.0 - 8.0
        })
        .collect();
    let imps = [
        ActImpl::Scalar,
        ActImpl::Gather,
        ActImpl::Gather512,
        ActImpl::Hybrid,
        ActImpl::Pair,
        ActImpl::GatherPair,
    ];
    println!("act default={:?}", act::act_impl());
    for len in [96usize, 512, 2048, 65536] {
        let x = &src[..len];
        let mut want = x.to_vec();
        act::apply_with(ActImpl::Scalar, &mut want, false);
        let mut line = format!("tanh len={len:<6}");
        for imp in imps {
            if !imp.available() {
                continue;
            }
            let mut a = x.to_vec();
            let reps = scale((2_000_000 / len).max(20));
            let us = time(reps, || {
                a.copy_from_slice(x);
                act::apply_with(imp, &mut a, false);
                std::hint::black_box(&a);
            });
            let ok = a.iter().zip(&want).all(|(p, q)| p.to_bits() == q.to_bits());
            line += &format!(
                " | {imp:?} {:.3}{}",
                us * 1e3 / len as f64,
                if ok { "" } else { " WRONG!" }
            );
        }
        println!("{line}  (ns/elem incl. copy)");
    }
}

fn bench_i8() {
    let isas = [
        Isa::Scalar,
        Isa::Avx2,
        Isa::AvxVnni,
        Isa::Vnni512,
        Isa::Neon,
        Isa::NeonDot,
        Isa::I8mm,
    ];
    println!("i8 active isa={:?}", gemm::isa());
    // fast eng/tur shapes: Lfx192 Wh (768x192 GEMV, n=1), batched lines (n=2,4,8), Wx GEMM over time steps
    for &(m, k, nn) in &[
        (768usize, 192usize, 1usize),
        (768, 192, 2),
        (768, 192, 4),
        (768, 192, 8),
        (768, 192, 133),
        (384, 96, 1),
        (384, 96, 2),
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
        let mut line = format!("i8 {m}x{k} n={nn:<5}");
        for &isa in &isas {
            if !isa.available() {
                continue;
            }
            let a = PackedI8::with_isa(&w, m, k, 0, k, isa);
            let mut out = vec![0i32; nn * a.mp];
            let macs = (m * k * nn) as f64;
            let reps = scale(((2e8 / macs) as usize).clamp(3, 20000));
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
                " | {isa:?} {:.1}{}",
                macs / us / 1e3,
                if ok { "" } else { " WRONG!" }
            );
        }
        println!("{line}  (GMAC/s)");
    }
}

fn bench_f32() {
    let kinds = [
        DotKind::Avx,
        DotKind::Fma,
        DotKind::Avx512,
        DotKind::Sse,
        DotKind::Neon,
    ];
    println!("f32 active dot kind={:?}", gemm::dot_kind());
    // best eng: Lfx512 (2048x(ni+512+1)), batched lines n = 1..8, FC/Wx GEMMs
    for &(m, k, nn) in &[
        (2048usize, 608usize, 1usize),
        (2048, 608, 2),
        (2048, 608, 4),
        (2048, 608, 8),
        (768, 288, 1),
        (768, 288, 8),
        (768, 96, 200),
        (16, 9, 19764),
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
        let macs = (m * k * nn) as f64;
        let mut line = format!("f32 {m}x{k} n={nn:<5}");
        for kind in kinds {
            if !kind.simd_available() {
                continue;
            }
            let mut want = vec![0f32; nn * m];
            gemm::gemm_f32_with(kind, false, &a, &x, nn, &mut want);
            let mut out = vec![0f32; nn * m];
            let us = time(scale(((2e8 / macs) as usize).clamp(3, 20000)), || {
                gemm::gemm_f32_with(kind, true, &a, &x, nn, &mut out);
                std::hint::black_box(&out);
            });
            let ok = out
                .iter()
                .zip(&want)
                .all(|(p, q)| p.to_bits() == q.to_bits());
            line += &format!(
                " | {kind:?} {:.2}{}",
                macs / us / 1e3,
                if ok { "" } else { " WRONG!" }
            );
        }
        println!("{line}  (GMAC/s)");
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let all = args.is_empty();
    let on = |s: &str| all || args.iter().any(|a| a == s);
    if on("act") {
        bench_act();
    }
    if on("i8") {
        bench_i8();
    }
    if on("f32") {
        bench_f32();
    }
}
