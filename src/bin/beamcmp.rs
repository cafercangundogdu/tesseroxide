//! beamcmp <traineddata> <prefix>...  : prefix.out (softmax) + prefix.beam (Tesseract reference)
//! env: REPS=n, USER_WORDS=<file>, USER_PATTERNS=<file>, CHOICE_MODE=0|1|2, CHOICE_ITERS=5
//! If present in the reference, extra keys are also compared: second.* (second best path), wordcert/wordrating/
//! wordspace/wordconf (word certainty/rating/confidence), charbounds, lstm_choice_mode outputs (ctc/segn/ts).
use std::collections::HashMap;
use std::time::Instant;
use tesseroxide::beam::{BeamSearch, Choices, LineResult, Recoder};
use tesseroxide::dict::{Dict, UserDicts};
use tesseroxide::model::Model;

fn read_out(p: &str) -> (Vec<f32>, usize) {
    let b = std::fs::read(format!("{p}.out")).unwrap();
    let nc = i32::from_le_bytes(b[4..8].try_into().unwrap()) as usize;
    (
        b[8..]
            .chunks(4)
            .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
            .collect(),
        nc,
    )
}

fn fl_eq(want: &[f32], v: &[f32]) -> bool {
    want.len() == v.len() && want.iter().zip(v).all(|(a, b)| a.to_bits() == b.to_bits())
}

fn cmp_path(
    tag: &str,
    ids: &[i32],
    certs: &[f32],
    ratings: &[f32],
    xc: &[i32],
    refm: &HashMap<String, Vec<String>>,
    bad: &mut Vec<String>,
) {
    let ints = |k: &str, v: &[i32], bad: &mut Vec<String>| {
        let Some(r) = refm.get(&format!("{tag}.{k}")) else {
            return;
        };
        let want: Vec<i32> = r.iter().map(|s| s.parse().unwrap()).collect();
        if want != v {
            bad.push(format!("{tag}.{k}: rust={v:?} ref={want:?}"));
        }
    };
    let floats = |k: &str, v: &[f32], bad: &mut Vec<String>| {
        let Some(r) = refm.get(&format!("{tag}.{k}")) else {
            return;
        };
        let want: Vec<f32> = r.iter().map(|s| s.parse().unwrap()).collect();
        if !fl_eq(&want, v) {
            bad.push(format!("{tag}.{k}: rust={v:?}\n   ref={want:?}"));
        }
    };
    ints("ids", ids, bad);
    floats("certs", certs, bad);
    floats("ratings", ratings, bad);
    ints("xcoords", xc, bad);
}

fn cmp(tag: &str, r: &LineResult, refm: &HashMap<String, Vec<String>>) -> Vec<String> {
    let mut bad = vec![];
    for (k, v) in [("labels", &r.labels), ("lx", &r.label_x)] {
        let want: Vec<i32> = refm[&format!("{tag}.{k}")]
            .iter()
            .map(|s| s.parse().unwrap())
            .collect();
        if &want != v {
            bad.push(format!("{tag}.{k}: rust={v:?} ref={want:?}"));
        }
    }
    cmp_path(
        tag,
        &r.unichar_ids,
        &r.certs,
        &r.ratings,
        &r.xcoords,
        refm,
        &mut bad,
    );
    bad
}

fn unhex(s: &str) -> String {
    if s == "-" {
        return String::new();
    }
    let b: Vec<u8> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect();
    String::from_utf8_lossy(&b).into_owned()
}
fn parse_choices(v: &[String]) -> Vec<(String, f32)> {
    v.iter()
        .map(|t| {
            let (h, f) = t.rsplit_once(':').unwrap();
            (unhex(h), f.parse().unwrap())
        })
        .collect()
}
fn choices_eq(a: &Choices, b: &[(String, f32)]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.0 == y.0 && x.1.to_bits() == y.1.to_bits())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut model = Model::load(&args[1]).unwrap();
    let uw = std::env::var("USER_WORDS").ok();
    let up = std::env::var("USER_PATTERNS").ok();
    if uw.is_some() || up.is_some() {
        let user = UserDicts::from_files(
            uw.as_deref().map(std::path::Path::new),
            up.as_deref().map(std::path::Path::new),
        )
        .unwrap();
        match model.dict.as_mut() {
            Some(d) => {
                if let Err(e) = d.set_user_dicts(&user) {
                    eprintln!("warning: {e}");
                }
            }
            None => {
                let data = std::fs::read(&args[1]).unwrap();
                model.dict = Dict::from_traineddata(&data, &user).unwrap();
            }
        }
    }
    let choice_mode: i32 = std::env::var("CHOICE_MODE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let choice_iters: i32 = std::env::var("CHOICE_ITERS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5);
    let rec = Recoder::new(&model.encoder);
    let reps: usize = std::env::var("REPS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(20);
    let (mut ok, mut total, mut t_nd, mut t_d) = (0, 0, 0.0, 0.0);
    for p in &args[2..] {
        let (probs, nc) = read_out(p);
        let text = std::fs::read_to_string(format!("{p}.beam")).unwrap();
        let mut refm: HashMap<String, Vec<String>> = HashMap::new();
        let mut words_ref = String::new();
        for l in text.lines() {
            let (k, v) = l.split_once(' ').unwrap_or((l, ""));
            if k == "words" {
                words_ref = v.to_string();
            }
            refm.insert(
                k.to_string(),
                v.split_whitespace().map(|s| s.to_string()).collect(),
            );
        }
        let mut bad = vec![];
        for (tag, use_dict) in [("nodict", false), ("dict", true)] {
            let mut bs = BeamSearch::new(&model, &rec, use_dict);
            if use_dict {
                bs.set_choice_mode(choice_mode, choice_iters);
            }
            let s = Instant::now();
            for _ in 0..reps {
                bs.decode(&probs, nc);
            }
            let ms = s.elapsed().as_secs_f64() * 1e3 / reps as f64;
            if use_dict {
                t_d += ms
            } else {
                t_nd += ms
            }
            let r = bs.result();
            bad.extend(cmp(tag, &r, &refm));
            if use_dict {
                let w: Vec<&str> = r.words.iter().map(|w| w.text.as_str()).collect();
                let wj = w.join("|");
                if wj != words_ref {
                    bad.push(format!("words: rust={wj} ref={words_ref}"));
                }
                let perms: Vec<String> = r.words.iter().map(|w| w.permuter.to_string()).collect();
                if perms != refm["wordperm"] {
                    bad.push(format!(
                        "wordperm: rust={perms:?} ref={:?}",
                        refm["wordperm"]
                    ));
                }
                cmp_path(
                    "second",
                    &r.second.unichar_ids,
                    &r.second.certs,
                    &r.second.ratings,
                    &r.second.xcoords,
                    &refm,
                    &mut bad,
                );
                let wf = |k: &str, v: Vec<f32>, bad: &mut Vec<String>| {
                    let Some(rr) = refm.get(k) else { return };
                    let want: Vec<f32> = rr.iter().map(|s| s.parse().unwrap()).collect();
                    if !fl_eq(&want, &v) {
                        bad.push(format!("{k}: rust={v:?} ref={want:?}"));
                    }
                };
                wf(
                    "wordcert",
                    r.words.iter().map(|w| w.certainty()).collect(),
                    &mut bad,
                );
                wf(
                    "wordrating",
                    r.words.iter().map(|w| w.rating()).collect(),
                    &mut bad,
                );
                wf(
                    "wordspace",
                    r.words.iter().map(|w| w.space_certainty).collect(),
                    &mut bad,
                );
                wf(
                    "wordconf",
                    r.words.iter().map(|w| w.confidence()).collect(),
                    &mut bad,
                );
                if let Some(cb) = refm.get("charbounds") {
                    let want: Vec<i32> = cb.iter().map(|s| s.parse().unwrap()).collect();
                    if want != r.character_boundaries {
                        bad.push(format!(
                            "charbounds: rust={:?} ref={want:?}",
                            r.character_boundaries
                        ));
                    }
                }
                if choice_mode != 0 {
                    for (wi, w) in r.words.iter().enumerate() {
                        let nctc = refm
                            .keys()
                            .filter(|k| k.starts_with(&format!("ctc.{wi}.")))
                            .count();
                        if nctc != w.ctc_choices.len() {
                            bad.push(format!(
                                "ctc.{wi}: count rust={} ref={nctc}",
                                w.ctc_choices.len()
                            ));
                        }
                        for (ci, c) in w.ctc_choices.iter().enumerate() {
                            let want = refm
                                .get(&format!("ctc.{wi}.{ci}"))
                                .map(|v| parse_choices(v))
                                .unwrap_or_default();
                            if !choices_eq(c, &want) {
                                bad.push(format!("ctc.{wi}.{ci}: rust={c:?} ref={want:?}"));
                            }
                        }
                        let segn: Vec<usize> =
                            w.segmented_timesteps.iter().map(|s| s.len()).collect();
                        let want: Vec<usize> = refm
                            .get(&format!("segn.{wi}"))
                            .map(|v| v.iter().map(|s| s.parse().unwrap()).collect())
                            .unwrap_or_default();
                        if segn != want {
                            bad.push(format!("segn.{wi}: rust={segn:?} ref={want:?}"));
                        }
                        for (ti, c) in w.timesteps.iter().enumerate() {
                            let want = refm
                                .get(&format!("ts.{wi}.{ti}"))
                                .map(|v| parse_choices(v))
                                .unwrap_or_default();
                            if !choices_eq(c, &want) {
                                bad.push(format!("ts.{wi}.{ti}: rust={c:?} ref={want:?}"));
                            }
                        }
                    }
                }
                println!(
                    "{p}: {} | {}",
                    if bad.is_empty() { "SAME" } else { "DIFFERENT" },
                    wj
                );
            }
        }
        for b in &bad {
            println!("   {b}");
        }
        total += 1;
        if bad.is_empty() {
            ok += 1;
        }
    }
    let n = (args.len() - 2) as f64;
    println!(
        "exact: {ok}/{total}   beam no-dict avg={:.3}ms  with-dict avg={:.3}ms",
        t_nd / n,
        t_d / n
    );
}
