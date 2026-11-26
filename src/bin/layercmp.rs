//! layercmp <traineddata> <prefix>... [-- <image>...]
//! prefix.in / prefix.out: outputs of ref/layers/tools/layerdump (Tesseract RecognizeLine input/output).
//! The network forward is run on the dumped input and the output is compared bitwise.
//! If images are given after `--` (in prefix order), input preparation (netinput) is compared too.
use tesseroxide::{
    forward::{self, Data, Tensor},
    model::Model,
    netinput,
};

fn read_i32s(b: &[u8], n: usize) -> Vec<i32> {
    (0..n)
        .map(|i| i32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()))
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let model = match Model::load(&args[1]) {
        Ok(m) => m,
        Err(e) => {
            println!("LOAD ERROR: {e}");
            std::process::exit(1);
        }
    };
    let prep = forward::try_prepare(&model.net).expect("prepare");
    if std::env::var("DESCRIBE").is_ok() {
        let mut s = String::new();
        model.net.describe(0, &mut s);
        println!(
            "spec={} null={} int={} in={:?} xscale={}\n{s}",
            model.spec,
            model.null_char,
            model.int_mode,
            model.input_shape(),
            model.x_scale_factor()
        );
    }
    let sep = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let prefixes = &args[2..sep];
    let imgs: &[String] = if sep < args.len() {
        &args[sep + 1..]
    } else {
        &[]
    };
    let (mut all_exact, mut worst, mut prep_ok) = (true, 0f32, true);
    for (k, p) in prefixes.iter().enumerate() {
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
        // RecognizeLine: SetRandomSeed -> PreparePixInput -> Forward (RNG keeps running, not reset)
        let mut ctx = forward::Ctx::new(model.sample_iteration);
        if let Some(img) = imgs.get(k) {
            let mine = netinput::prepare_file(img, &model, &mut ctx.rng)
                .expect("input preparation failed");
            let same = mine.h == h
                && mine.w == w
                && mine.c == c
                && match (&mine.d, &input.d) {
                    (Data::I(a), Data::I(b)) => a == b,
                    (Data::F(a), Data::F(b)) => {
                        a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
                    }
                    _ => false,
                };
            prep_ok &= same;
            println!(
                "  input {img}: tesseroxide {}x{}x{} ref {h}x{w}x{c} same={same}",
                mine.h, mine.w, mine.c
            );
        }
        let outb = std::fs::read(format!("{p}.out")).unwrap();
        let oh = read_i32s(&outb, 3);
        let (ohh, oww, oc) = (oh[0] as usize, oh[1] as usize, oh[2] as usize);
        let refv: Vec<f32> = outb[12..]
            .chunks(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect();
        let out = forward::forward(&prep, input, &mut ctx);
        let o: Vec<f32> = match &out.d {
            Data::F(v) => v.clone(),
            Data::I(v) => v.iter().map(|&x| x as f32 / 127.0).collect(),
        };
        if (out.h, out.w, out.c) != (ohh, oww, oc) || o.len() != refv.len() {
            println!(
                "{p}: DIFFERENT SHAPE tesseroxide {}x{}x{} ref {ohh}x{oww}x{oc}",
                out.h, out.w, out.c
            );
            all_exact = false;
            continue;
        }
        let mut maxd = 0f32;
        let mut exact = true;
        for i in 0..o.len() {
            if o[i].to_bits() != refv[i].to_bits() {
                if exact {
                    println!(
                        "  first diff: t={} k={} tesseroxide={:e} ref={:e}",
                        i / oc,
                        i % oc,
                        o[i],
                        refv[i]
                    );
                }
                exact = false;
            }
            maxd = maxd.max((o[i] - refv[i]).abs());
        }
        worst = worst.max(maxd);
        all_exact &= exact;
        println!(
            "{p}: in {h}x{w}x{c} -> out {ohh}x{oww}x{oc} | bit-exact={exact} maxdiff={maxd:.2e}"
        );
    }
    println!("RESULT all_bit_exact={all_exact} worst_maxdiff={worst:.2e} input_same={prep_ok}");
}
