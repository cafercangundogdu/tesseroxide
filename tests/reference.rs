//! Bit-exactness tests against Tesseract reference dumps.
//! If `TESSEROXIDE_REF=/path/ref` is not set, a note is printed and the test is skipped. The dumps `harness/verify.sh`
//! (or, for generation only, the `SKIP_... ` settings) writes under `$TESSEROXIDE_REF/dumps`:
//!   <dumps>/<fast|best>/<eng|tur>/<set>/{list.txt, fNN.in/.out, bNN.beam/.out, eNN.beam/.out}
//!   <dumps>/<fast|best>/text/t13<lang>.txt
//! Extra environment: TESSEROXIDE_REF_DUMPS (another dump directory, e.g. an -ffp-contract=off reference),
//!           TESSEROXIDE_TD (model root), TESSEROXIDE_FLOAT_TOL (best forward tolerance, default 1e-4).
//!
//! Expectations: fast (int8) -> forward/preprocessing/beam/end-to-end bit-exact;
//!              best (float) -> preprocessing + beam bit-exact, forward within tolerance, end-to-end text identical.
//! `cargo test --release` is recommended for speed.

mod common;

use common::*;

fn float_tol() -> f32 {
    std::env::var("TESSEROXIDE_FLOAT_TOL")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1e-4)
}

#[test]
fn ref_forward() {
    let Some(r) = ref_dir("ref_forward") else {
        return;
    };
    let dumps = dumps_dir(&r);
    let (mut n, mut fails) = (0, vec![]);
    for (m, l, set, dir) in combos(&dumps) {
        let fwd = Fwd::new(&model_path(&r, &m, &l));
        let (mut worst, mut exact, mut cnt) = (0f32, 0, 0);
        for i in 0..image_list(&dir, &r).len() {
            let p = prefix(&dir, "f", i);
            let (ow, oc, want) = read_out(&p);
            let (gw, gc, got) = fwd.run(read_in(&p));
            n += 1;
            cnt += 1;
            if (gw, gc) != (ow, oc) {
                fails.push(format!(
                    "  {m}/{l}/{set} f{i:02}: shape rust={gw}x{gc} ref={ow}x{oc}"
                ));
                continue;
            }
            let maxd = got
                .iter()
                .zip(&want)
                .map(|(a, b)| (a - b).abs())
                .fold(0f32, f32::max);
            let first = got
                .iter()
                .zip(&want)
                .position(|(a, b)| a.to_bits() != b.to_bits());
            worst = worst.max(maxd);
            if first.is_none() {
                exact += 1;
            }
            let bad = if m == "fast" {
                first.is_some()
            } else {
                maxd > float_tol()
            };
            if bad {
                let k = first.unwrap();
                fails.push(format!(
                    "  {m}/{l}/{set} f{i:02}: maxdiff={maxd:.3e}, first diff t={} class={} (rust={} ref={})",
                    k / oc, k % oc, got[k], want[k]
                ));
            }
        }
        eprintln!("  forward {m}/{l}/{set}: bit-exact {exact}/{cnt}, maxdiff={worst:.2e}");
    }
    finish("ref_forward", n, &fails);
}

#[test]
fn ref_preprocess() {
    let Some(r) = ref_dir("ref_preprocess") else {
        return;
    };
    let dumps = dumps_dir(&r);
    let (mut n, mut fails) = (0, vec![]);
    for (m, l, set, dir) in combos(&dumps) {
        let model = load_model(&model_path(&r, &m, &l));
        for (i, img) in image_list(&dir, &r).iter().enumerate() {
            n += 1;
            let want = read_in(&prefix(&dir, "f", i));
            let Some(got) = preprocess(&model, &load_gray(img)) else {
                fails.push(format!(
                    "  {m}/{l}/{set} {}: rust preprocessing None",
                    img.display()
                ));
                continue;
            };
            let same_shape = (got.h, got.w, got.c) == (want.h, want.w, want.c);
            let same = same_shape
                && match (tensor_int(&got), tensor_int(&want)) {
                    (Some(a), Some(b)) => a == b,
                    (None, None) => {
                        same_bits(tensor_f32(&got).unwrap(), tensor_f32(&want).unwrap())
                    }
                    _ => false,
                };
            if !same {
                fails.push(format!(
                    "  {m}/{l}/{set} {}: rust {}x{}x{} ref {}x{}x{}",
                    img.display(),
                    got.h,
                    got.w,
                    got.c,
                    want.h,
                    want.w,
                    want.c
                ));
            }
        }
    }
    finish("ref_preprocess", n, &fails);
}

#[test]
fn ref_beam() {
    let Some(r) = ref_dir("ref_beam") else { return };
    let dumps = dumps_dir(&r);
    let (mut n, mut fails) = (0, vec![]);
    for (m, l, set, dir) in combos(&dumps) {
        let model = load_model(&model_path(&r, &m, &l));
        let rec = recoder(&model);
        for i in 0..image_list(&dir, &r).len() {
            let p = prefix(&dir, "b", i);
            let (_, nc, probs) = read_out(&p);
            let want = read_beam(&p);
            n += 1;
            let mut bad = vec![];
            for (tag, dict) in [("nodict", false), ("dict", true)] {
                let g = beam(&model, &rec, &probs, nc, dict);
                let k = |s: &str| want.get(&format!("{tag}.{s}")).cloned().unwrap_or_default();
                if g.labels != parse_ints(&k("labels")) {
                    bad.push(format!("{tag}.labels"));
                }
                if g.label_x != parse_ints(&k("lx")) {
                    bad.push(format!("{tag}.lx"));
                }
                if g.unichar_ids != parse_ints(&k("ids")) {
                    bad.push(format!("{tag}.ids"));
                }
                if !same_bits(&g.certs, &parse_f32s(&k("certs"))) {
                    bad.push(format!("{tag}.certs"));
                }
                if !same_bits(&g.ratings, &parse_f32s(&k("ratings"))) {
                    bad.push(format!("{tag}.ratings"));
                }
                if g.xcoords != parse_ints(&k("xcoords")) {
                    bad.push(format!("{tag}.xcoords"));
                }
                if dict {
                    let w = g
                        .words
                        .iter()
                        .map(|w| w.text.as_str())
                        .collect::<Vec<_>>()
                        .join("|");
                    let wr = want.get("words").cloned().unwrap_or_default();
                    if w != wr {
                        bad.push(format!("words rust=[{w}] ref=[{wr}]"));
                    }
                    let perms: Vec<i32> = g.words.iter().map(|w| w.permuter as i32).collect();
                    if perms != parse_ints(want.get("wordperm").map(|s| s.as_str()).unwrap_or("")) {
                        bad.push("wordperm".into());
                    }
                }
            }
            if !bad.is_empty() {
                fails.push(format!("  {m}/{l}/{set} b{i:02}: {}", bad.join(", ")));
            }
        }
    }
    finish("ref_beam", n, &fails);
}

/// Image -> words (invert_threshold=0.7, no crop) vs Tesseract RecognizeLine + beam.
#[test]
fn ref_end_to_end() {
    let Some(r) = ref_dir("ref_end_to_end") else {
        return;
    };
    let dumps = dumps_dir(&r);
    let (mut n, mut fails) = (0, vec![]);
    for (m, l, set, dir) in combos(&dumps) {
        let e = load_engine(&model_path(&r, &m, &l));
        for (i, img) in image_list(&dir, &r).iter().enumerate() {
            n += 1;
            let want = read_beam(&prefix(&dir, "e", i));
            let (w, certs, inv) = e2e_raw(&e, &load_gray(img), 0.7);
            let wr = want.get("words").cloned().unwrap_or_default();
            let text_ok = w == wr;
            let certs_ok = same_bits(
                &certs,
                &parse_f32s(want.get("dict.certs").map(|s| s.as_str()).unwrap_or("")),
            );
            // fast: words + certainty bits; best: words only
            if !text_ok || (m == "fast" && !certs_ok) {
                fails.push(format!(
                    "  {m}/{l}/{set} {}: text_same={text_ok} certs_bit_same={certs_ok} inv={inv} rust=[{w}] ref=[{wr}]",
                    img.display()
                ));
            }
        }
    }
    finish("ref_end_to_end", n, &fails);
}

/// Corpus: Rust (no crop) text == Tesseract PSM 13 text.
#[test]
fn ref_psm13_corpus() {
    let Some(r) = ref_dir("ref_psm13_corpus") else {
        return;
    };
    let dumps = dumps_dir(&r);
    let (mut n, mut fails) = (0, vec![]);
    for m in ["fast", "best"] {
        for l in ["eng", "tur"] {
            let f = dumps.join(m).join("text").join(format!("t13{l}.txt"));
            let Ok(t) = std::fs::read_to_string(&f) else {
                continue;
            };
            let e = load_engine(&model_path(&r, m, l));
            for line in t.lines() {
                let (img, want) = line.split_once('\t').unwrap_or((line, ""));
                let mut p = std::path::PathBuf::from(img);
                if !p.is_file() {
                    p = r.join("data").join("corpus").join(p.file_name().unwrap());
                }
                n += 1;
                let got = norm(&ocr_text(&e, &load_gray(&p), false));
                if got != norm(want) {
                    fails.push(format!(
                        "  {m}/{l} {}: rust=[{got}] tesseract=[{}]",
                        p.display(),
                        norm(want)
                    ));
                }
            }
        }
    }
    if n == 0 {
        eprintln!(
            "[skipped] ref_psm13_corpus: no {}/*/text/t13*.txt",
            dumps.display()
        );
        return;
    }
    finish("ref_psm13_corpus", n, &fails);
}
