//! compare <traineddata> <prefix>...   (prefix.in / prefix.out: outputs of the C++ dump tool)
use std::time::Instant;
use tesseroxide::{
    act,
    decode::Decoder,
    forward::{self, Data, Tensor},
    model::Model,
};

fn read_i32s(b: &[u8], n: usize) -> Vec<i32> {
    (0..n)
        .map(|i| i32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()))
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let t0 = Instant::now();
    let model = Model::load(&args[1]).unwrap();
    let prep = forward::prepare(&model.net);
    act::warm();
    let load_ms = t0.elapsed().as_secs_f64() * 1e3;
    if std::env::var("DESCRIBE").is_ok() {
        let mut s = String::new();
        model.net.describe(0, &mut s);
        println!(
            "spec={} null={} sample_it={} int={}\n{s}",
            model.spec, model.null_char, model.sample_iteration, model.int_mode
        );
    }
    let dec = Decoder::new(&model);
    let reps: usize = std::env::var("REPS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(200);
    let mut total_ms = 0.0;
    let mut worst = 0f32;
    let mut exact_all = true;
    for p in &args[2..] {
        let inb = std::fs::read(format!("{p}.in")).unwrap();
        let hdr = read_i32s(&inb, 4);
        let (h, w, c, int) = (
            hdr[0] as usize,
            hdr[1] as usize,
            hdr[2] as usize,
            hdr[3] != 0,
        );
        let body = &inb[16..];
        let d = if int {
            Data::I(body.iter().map(|&b| b as i8).collect())
        } else {
            Data::F(
                body.chunks(4)
                    .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                    .collect(),
            )
        };
        let input = Tensor { h, w, c, d };
        let outb = std::fs::read(format!("{p}.out")).unwrap();
        let oh = read_i32s(&outb, 2);
        let (ow, oc) = (oh[0] as usize, oh[1] as usize);
        let refv: Vec<f32> = outb[8..]
            .chunks(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect();

        let mut ctx = forward::Ctx::new(model.sample_iteration);
        if std::env::var("TIMING").is_ok() {
            let mut c = forward::Ctx::new(model.sample_iteration);
            c.timing = true;
            for _ in 0..reps {
                c.reset(model.sample_iteration);
                forward::forward(&prep, input.clone(), &mut c);
            }
            for (k, v) in c.layer_times.iter_mut() {
                v.sort_by(|a, b| a.partial_cmp(b).unwrap());
                eprintln!("  {k:<40} med {:.3} ms  min {:.3} ms", v[v.len() / 2], v[0]);
            }
        }
        let out = forward::forward(&prep, input.clone(), &mut ctx);
        assert_eq!((out.h * out.w, out.c), (ow, oc), "shape mismatch");
        let o = out.f();
        let mut maxd = 0f32;
        let mut exact = true;
        for i in 0..o.len() {
            let dd = (o[i] - refv[i]).abs();
            if o[i].to_bits() != refv[i].to_bits() {
                exact = false;
            }
            maxd = maxd.max(dd);
        }
        worst = worst.max(maxd);
        exact_all &= exact;
        let mut times = Vec::with_capacity(reps);
        let mut ctx = forward::Ctx::new(model.sample_iteration);
        for _ in 0..reps {
            let s = Instant::now();
            ctx.reset(model.sample_iteration);
            std::hint::black_box(forward::forward(&prep, input.clone(), &mut ctx));
            times.push(s.elapsed().as_secs_f64() * 1e3);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let ms = times[times.len() / 2];
        let ms_min = times[0];
        total_ms += ms;
        let txt = dec.greedy(&model, o, oc);
        let txt_ref = dec.greedy(&model, &refv, oc);
        println!(
            "{p}: in {h}x{w}x{c} -> out {ow}x{oc} | bit-exact={exact} maxdiff={maxd:.2e} | forward med {ms:.3} / min {ms_min:.3} ms | text_eq={} | \"{txt}\"",
            txt == txt_ref
        );
    }
    println!(
        "load={load_ms:.1}ms  mean forward={:.3} ms  all_bit_exact={exact_all} worst_maxdiff={worst:.2e}",
        total_ms / (args.len() - 2) as f64
    );
}
