//! osddump <image> [osd.traineddata] : OSD intermediate states (same format as ref/osd/osddump.cpp output).
//!   OSD_FEAT=1: every feature; OSD_CN=1: raw CharNormTrainingSample results.
use tesseroxide::osd::{self, OsdModel, OsdParams, classify, intfx};
use tesseroxide::page::geom::FCoord;

/// C `printf("%a", double)` (macOS format: trailing zeroes dropped)
fn hexf(v: f64) -> String {
    let sign = if v.is_sign_negative() { "-" } else { "" };
    let a = v.abs();
    if a == 0.0 {
        return format!("{sign}0x0p+0");
    }
    let bits = a.to_bits();
    let mut exp = ((bits >> 52) & 0x7ff) as i64;
    let mut mant = bits & ((1u64 << 52) - 1);
    let lead;
    if exp == 0 {
        // subnormal: 0x0.xxxp-1022
        lead = 0;
        exp = -1022;
    } else {
        lead = 1;
        exp -= 1023;
    }
    let mut digits = format!("{mant:013x}");
    while digits.ends_with('0') {
        digits.pop();
    }
    mant = 0;
    let _ = mant;
    let es = if exp >= 0 {
        format!("+{exp}")
    } else {
        format!("{exp}")
    };
    if digits.is_empty() {
        format!("{sign}0x{lead}p{es}")
    } else {
        format!("{sign}0x{lead}.{digits}p{es}")
    }
}

fn fnv(h: u32, v: u32) -> u32 {
    (h ^ v).wrapping_mul(16777619)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<String> = std::env::args().collect();
    let model_path = a
        .get(2)
        .cloned()
        .unwrap_or_else(|| "/opt/homebrew/share/tessdata/osd.traineddata".into());
    let model = OsdModel::load(&model_path)?;
    let feat = std::env::var_os("OSD_FEAT").is_some();
    let cn = std::env::var_os("OSD_CN").is_some();
    let imgs = tesseroxide::io::read_images(&a[1])?;
    let img = &imgs[0];
    let pix = img.tesseract_input().to_pix();
    let xres = img.xres;
    let dpi = tesseroxide::page::thresh::effective_dpi(img.yres, 0);
    let tp = tesseroxide::page::thresh::ThresholdParams {
        binary_input: img.depth == 1,
        ..Default::default()
    };
    let bin = tesseroxide::page::thresh::threshold(&pix, dpi, &tp);
    println!("img {} {} xres {}", bin.w, bin.h, xres);
    let pb = osd::prepare_page_blobs(&bin, xres);
    println!(
        "res {} vx {} vy {} npix {}",
        pb.resolution,
        pb.vertical_x,
        pb.vertical_y,
        pb.pix.count()
    );
    let h = &pb.heap;
    let t = &h.to_blocks[pb.to_block as usize];
    let len = |l| h.bbl.ids(l).len();
    println!(
        "toblock blobs {} noise {} small {} large {} line_size {}",
        len(t.blobs),
        len(t.noise_blobs),
        len(t.small_blobs),
        len(t.large_blobs),
        hexf(t.line_size as f64)
    );
    let mut bh = 2166136261u32;
    let mut total = 0;
    for bb in h.bbl.ids(t.blobs) {
        let bx = h.ols.blob_box(&h.cblobs[h.bb[bb as usize].cblob as usize]);
        total += 1;
        for v in [bx.l, bx.b, bx.r, bx.t] {
            bh = fnv(bh, v as u32);
        }
    }
    let blobs = osd::os_detect_filter(h, &[pb.to_block]);
    println!("blobs {total} {bh:08x} filtered {}", blobs.len());
    let params = OsdParams::default();
    let real_max = (blobs.len() as i32).min(5 * params.min_characters_to_try);
    println!("real_max {real_max}");
    let mut i = 0;
    let det = osd::os_detect_blobs_traced(&model, &h.ols, &blobs, &[], &params, &mut |tr| {
        let cb = &blobs[tr.seq_index as usize];
        let cbx = h.ols.blob_box(cb);
        let tbx = tr.tblob.bounding_box();
        let mut ph = 2166136261u32;
        let mut npts = 0;
        for o in &tr.tblob.outlines {
            for &(x, y) in &o.pts {
                ph = fnv(ph, x as u16 as u32);
                ph = fnv(ph, y as u16 as u32);
                npts += 1;
            }
            ph = fnv(ph, 0xffff);
        }
        println!(
            "B {i} {} cb {} {} {} {} tb {} {} {} {} poly {npts} {ph:08x}",
            tr.seq_index, cbx.l, cbx.b, cbx.r, cbx.t, tbx.l, tbx.b, tbx.r, tbx.t
        );
        const ROT: [FCoord; 4] = [
            FCoord::new(1.0, 0.0),
            FCoord::new(0.0, 1.0),
            FCoord::new(-1.0, 0.0),
            FCoord::new(0.0, -1.0),
        ];
        for o in 0..4 {
            // same normalization as classify_blob_orientations (rebuilt for the dump)
            let bx = tbx;
            let mut scaling = 128.0f32 / bx.height() as f32;
            let mut x_origin = (bx.l + bx.r) as f32 / 2.0;
            let mut y_origin = (bx.b + bx.t) as f32 / 2.0;
            if o == 0 || o == 2 {
                y_origin = if o == 0 { bx.b } else { bx.t } as f32;
            } else {
                scaling = 128.0 / bx.width() as f32;
                x_origin = if o == 1 { bx.l } else { bx.r } as f32;
            }
            let mut rb = tr.tblob.clone();
            rb.normalize(ROT[o], x_origin, y_origin, scaling, 0.0, 64.0);
            let (fs, fx) = intfx::extract_cn_features(&rb);
            let mut fh = 2166136261u32;
            for f in &fs {
                fh = fnv(fh, f.x as u32);
                fh = fnv(fh, f.y as u32);
                fh = fnv(fh, f.theta as u32);
            }
            let nb = rb.bounding_box();
            println!(
                " R {o} nb {} {} {} {} L {} rx {} ry {} xm {} ym {} ncn {} fh {fh:08x}",
                nb.l,
                nb.b,
                nb.r,
                nb.t,
                fx.length,
                fx.rx,
                fx.ry,
                fx.xmean,
                fx.ymean,
                fs.len()
            );
            if feat {
                for f in &fs {
                    println!("  F {} {} {}", f.x, f.y, f.theta);
                }
            }
            if cn && !fs.is_empty() {
                for r in classify::char_norm_training_sample(&model, &fs, &fx) {
                    println!(
                        "  N {} {} {} {}",
                        r.unichar_id,
                        hexf(r.rating as f64),
                        r.config,
                        r.feature_misses
                    );
                }
            }
            for c in &tr.ratings[o] {
                println!(
                    " C {o} {} {} {} {}",
                    c.unichar_id,
                    hexf(c.certainty as f64),
                    c.script_id,
                    c.fontinfo_id
                );
            }
        }
        let s = &tr.osr.orientations;
        println!(
            " S {} {} {} {}",
            hexf(s[0] as f64),
            hexf(s[1] as f64),
            hexf(s[2] as f64),
            hexf(s[3] as f64)
        );
        i += 1;
    })?;
    if det.blobs_evaluated > 0 {
        let osr = &det.osr;
        println!("evaluated {}", det.blobs_evaluated);
        let b = &osr.best_result;
        println!(
            "best o {} oconf {} script {} sconf {} get_best {}",
            b.orientation_id,
            hexf(b.oconfidence as f64),
            b.script_id,
            hexf(b.sconfidence as f64),
            osr.get_best_script(&model, b.orientation_id)
        );
        for o in 0..4 {
            print!("scripts {o}");
            for (j, &v) in osr.scripts_na[o].iter().enumerate() {
                if v != 0.0 {
                    print!(" {j}:{}", hexf(v as f64));
                }
            }
            println!();
        }
    } else {
        println!("too few");
    }
    // full library path
    let (r, _) = osd::detect_page(&model, (&pix).into(), xres, dpi, &tp, &params)?;
    println!("--- api");
    match r {
        Some(r) => print!("{}", r.to_tesseract_text(0)),
        None => println!("(null)"),
    }
    Ok(())
}
