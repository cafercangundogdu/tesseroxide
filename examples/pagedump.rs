//! pagedump <mod> <png> : page layout intermediate states (same format as ref/layout/dump.cpp output).
//!   blobs : Otsu binary image -> extract_edges: good/rejected blobs (outlines with OL=1)
use tesseroxide::page::outline::{self, Bitmap, CBlob, Outlines};
use tesseroxide::{Pix, layout};

fn hash_steps(steps: &[u8]) -> u32 {
    let mut h = 2166136261u32;
    for &s in steps {
        h ^= (s as u32) * 32;
        h = h.wrapping_mul(16777619);
    }
    h
}

fn dump_outlines(s: &Outlines, l: u32, depth: usize) {
    for o in s.links.ids(l) {
        let ol = s.get(o);
        let b = ol.bx;
        println!(
            "  {:w$}ol {} {} {} {} start {} {} n {} h {:08x} inv {}",
            "",
            b.l,
            b.b,
            b.r,
            b.t,
            ol.start.x,
            ol.start.y,
            ol.pathlength(),
            hash_steps(&ol.steps),
            ol.inverse as i32,
            w = depth * 2
        );
        dump_outlines(s, ol.children, depth + 1);
    }
}

fn dump_blob(tag: &str, s: &Outlines, b: &CBlob, ol: bool) {
    let bx = s.blob_box(b);
    println!(
        "{tag} {} {} {} {} area {} perim {}",
        bx.l,
        bx.b,
        bx.r,
        bx.t,
        s.blob_area(b),
        s.blob_perimeter(b)
    );
    if ol {
        dump_outlines(s, b.outlines, 0);
    }
}

pub fn binarize(pix: &Pix) -> Bitmap {
    let planes: Vec<tesseroxide::Gray> = match pix {
        Pix::Gray(g) => vec![g.clone()],
        Pix::Rgb(c) => (0..3)
            .map(|k| tesseroxide::Gray {
                w: c.w,
                h: c.h,
                data: c.data.iter().skip(k).step_by(3).copied().collect(),
            })
            .collect(),
    };
    let refs: Vec<&tesseroxide::Gray> = planes.iter().collect();
    Bitmap::from_bools(&layout::binarize(&refs), pix.w(), pix.h())
}

/// `pagedump simd`: the code paths this build and CPU select (docker/ref_suite.sh writes it to env.txt next to
/// the reference Tesseract's `--version` SIMD lines).
fn print_simd() {
    use tesseroxide::act::{CXX, Site, fused};
    use tesseroxide::gemm::{DotKind, Isa, dot_kind, isa, x86_tail};
    println!(
        "tesseroxide {} target {}-{}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::ARCH,
        std::env::consts::OS
    );
    println!(
        "int8 kernel: {:?} (auto {:?}; TESSEROXIDE_ISA)",
        isa(),
        Isa::detect()
    );
    println!(
        "f32 dot product: {:?} (Tesseract auto {:?}; TESSEROXIDE_DOTPRODUCT), SIMD kernel: {}",
        dot_kind(),
        DotKind::detect(),
        dot_kind().simd_available()
    );
    println!(
        "x86 reference ISA level: {:?} (TESSEROXIDE_X86_MARCH; only read on x86-64)",
        tesseroxide::act::x86_level()
    );
    println!(
        "x86 dot-product tails: Fma/Avx512 {:?} (TESSEROXIDE_X86_DOT_TAIL), Avx/Sse {:?}",
        x86_tail(),
        tesseroxide::gemm::avx_sse_tail()
    );
    let sites = [
        Site::ActInterp,
        Site::LstmCellAcc,
        Site::WordConfidence,
        Site::ChoiceConfidence,
        Site::NeonDotTail4,
        Site::NeonDotTail,
        Site::DotGeneric,
        Site::X86DotTail,
        Site::LlsqAdd,
        Site::LlsqAddPair,
        Site::LlsqRemove,
        Site::Contract,
    ];
    let f: Vec<String> = sites
        .iter()
        .map(|s| format!("{s:?}={}", fused(*s) as u8))
        .collect();
    println!(
        "assumed reference compiler: {CXX:?}; FMA contraction: {}",
        f.join(" ")
    );
    #[cfg(target_arch = "x86_64")]
    {
        let feats = [
            ("sse4.1", std::arch::is_x86_feature_detected!("sse4.1")),
            ("avx", std::arch::is_x86_feature_detected!("avx")),
            ("avx2", std::arch::is_x86_feature_detected!("avx2")),
            ("fma", std::arch::is_x86_feature_detected!("fma")),
            ("avx512f", std::arch::is_x86_feature_detected!("avx512f")),
            ("avx512bw", std::arch::is_x86_feature_detected!("avx512bw")),
            (
                "avx512vnni",
                std::arch::is_x86_feature_detected!("avx512vnni"),
            ),
            ("avxvnni", std::arch::is_x86_feature_detected!("avxvnni")),
        ];
        let on: Vec<&str> = feats.iter().filter(|f| f.1).map(|f| f.0).collect();
        println!("cpu features: {}", on.join(" "));
    }
}

/// Vertical resolution of the image file (Tesseract `pixGetYRes`)
fn image_dpi(path: &str) -> i32 {
    tesseroxide::io::read_images(path)
        .ok()
        .and_then(|v| v.first().map(|i| i.yres))
        .unwrap_or(0)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<String> = std::env::args().collect();
    let mode = a[1].as_str();
    if mode == "simd" {
        print_simd();
        return Ok(());
    }
    let pix = match tesseroxide::io::read_images(&a[2]) {
        Ok(v) if !v.is_empty() => v[0].tesseract_input().to_pix(),
        _ => Pix::open(&a[2])?,
    };
    let ol = std::env::var_os("OL").is_some();
    match mode {
        "blobs" => {
            let bin = binarize(&pix);
            let (s, good, bad) = outline::extract_edges(&bin);
            println!("good {}", good.len());
            for b in &good {
                dump_blob("B", &s, b, ol);
            }
            println!("reject {}", bad.len());
            for b in &bad {
                dump_blob("R", &s, b, ol);
            }
        }
        "rows" => {
            let psm: i32 = std::env::var("PSM")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(6);
            let bin = binarize(&pix);
            let (h, tbs, gradient) = tesseroxide::page::textord::textord_rows_single_block(
                &bin,
                psm,
                &Default::default(),
            );
            println!("gradient {:.6}", gradient);
            let blobs_env = std::env::var_os("BLOBS").is_some();
            for &tb in &tbs {
                let t = &h.to_blocks[tb as usize];
                println!(
                    "TOBLOCK ls {:.6} lsp {:.6} xh {:.6} maxbs {:.6} off {:.6} blobs {} under {} noise {} small {} large {}",
                    t.line_size,
                    t.line_spacing,
                    t.xheight,
                    t.max_blob_size,
                    t.baseline_offset,
                    h.bbl.length(t.blobs),
                    h.bbl.length(t.underlines),
                    h.bbl.length(t.noise_blobs),
                    h.bbl.length(t.small_blobs),
                    h.bbl.length(t.large_blobs)
                );
                for r in h.rowl.ids(t.rows) {
                    let row = &h.rows[r as usize];
                    let segs = row.baseline.segments();
                    let xs: Vec<String> =
                        row.baseline.xcoords.iter().map(|x| x.to_string()).collect();
                    println!(
                        " ROW n {} ymin {:.4} ymax {:.4} m {} c {} err {} pc {} yo {} xh {:.4} asc {:.4} desc {:.4} ev {} segs {} {} y0 {:.4}",
                        h.bbl.length(row.blobs),
                        row.y_min,
                        row.y_max,
                        g9(row.m as f64),
                        g9(row.c as f64),
                        g9(row.error as f64),
                        g9(row.para_c as f64),
                        g9(row.y_origin as f64),
                        row.xheight,
                        row.ascrise,
                        row.descdrop,
                        row.xheight_evidence,
                        segs,
                        xs.join(" "),
                        row.baseline.y(row.baseline.xcoords[0] as f64)
                    );
                    if blobs_env {
                        for b in h.bbl.ids(row.blobs) {
                            let bb = &h.bb[b as usize];
                            println!(
                                "  b {} {} {} {}{}{}",
                                bb.bx.l,
                                bb.bx.b,
                                bb.bx.r,
                                bb.bx.t,
                                if bb.joined { " j" } else { "" },
                                if bb.cblob == u32::MAX { " f" } else { "" }
                            );
                        }
                    }
                }
            }
        }
        "lines" => {
            let psm: i32 = std::env::var("PSM")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(6);
            let bin = binarize(&pix);
            // If LANG_ is set, the language's configuration (tosp_*, Devanagari split) and orientation are used
            let (lp, rtl) = match std::env::var("LANG_") {
                Ok(lang) => {
                    let td = std::env::var("TD")
                        .unwrap_or_else(|_| "/opt/homebrew/share/tessdata".into());
                    let m = tesseroxide::multilang::MultiEngine::load(
                        std::path::Path::new(&td),
                        &lang,
                        &[],
                        &[],
                    )?;
                    let lp = tesseroxide::page::lparams::LayoutParams::from_langs(
                        &m.langs[0].params,
                        m.langs[1..].iter().map(|l| &l.params),
                    );
                    (
                        lp,
                        tesseroxide::page::recog::major_right_to_left(&m.langs[0].us),
                    )
                }
                Err(_) => (Default::default(), false),
            };
            let dpi = tesseroxide::page::thresh::effective_dpi(image_dpi(&a[2]), 0);
            let (h, blocks) = tesseroxide::page::api::segment_page(&bin, dpi, psm, rtl, &lp);
            let blobs_env = std::env::var_os("BLOBS").is_some();
            let extra = std::env::var_os("EXTRA").is_some();
            for &b in &blocks {
                let blk = &h.ocr.blocks[b as usize];
                let bb = blk.bx;
                println!(
                    "BLOCK {} {} {} {} text {} rows {}",
                    bb.l,
                    bb.b,
                    bb.r,
                    bb.t,
                    blk.is_text() as i32,
                    h.ocr.rowl.length(blk.rows)
                );
                if extra {
                    if let Some(p) = &blk.poly {
                        let pts: Vec<String> =
                            p.pts.iter().map(|q| format!(" {},{}", q.x, q.y)).collect();
                        println!(" POLY type {} pts{}", p.kind as i32, pts.join(""));
                    }
                    println!(
                        " BROT rerot {:.6} {:.6} crot {:.6} {:.6} skew {:.6} {:.6} idx {} rtl {} xh {}",
                        blk.re_rotation.x,
                        blk.re_rotation.y,
                        blk.classify_rotation.x,
                        blk.classify_rotation.y,
                        blk.skew.x,
                        blk.skew.y,
                        blk.index,
                        blk.right_to_left as i32,
                        blk.xheight
                    );
                }
                for r in h.ocr.rowl.ids(blk.rows) {
                    let row = &h.ocr.rows[r as usize];
                    let rb = row.bound_box;
                    println!(
                        " ROW {} {} {} {} xh {:.6} asc {:.6} desc {:.6} bl0 {:.6} blmid {:.6} words {} kern {} space {}",
                        rb.l,
                        rb.b,
                        rb.r,
                        rb.t,
                        row.xheight,
                        row.ascrise,
                        row.descdrop,
                        row.base_line(rb.l as f32),
                        row.base_line(((rb.l + rb.r) as f64 / 2.0) as f32),
                        h.ocr.werdl.length(row.words),
                        row.kerning,
                        row.spacing
                    );
                    for w in h.ocr.werdl.ids(row.words) {
                        let wd = &h.ocr.werds[w as usize];
                        let wb = h.werd_box(w);
                        let flags: Vec<String> = (0..16)
                            .filter(|f| wd.flags & (1 << f) != 0)
                            .map(|f| format!(" {f}"))
                            .collect();
                        println!(
                            "  WERD {} {} {} {} blanks {} flags{} nblobs {}",
                            wb.l,
                            wb.b,
                            wb.r,
                            wb.t,
                            wd.blanks,
                            flags.join(""),
                            h.cbl.length(wd.cblobs)
                        );
                        if std::env::var_os("REJ").is_some() {
                            for c in h.cbl.ids(wd.rej_cblobs) {
                                let rb2 = h.cblob_box(c);
                                println!("   rej {} {} {} {}", rb2.l, rb2.b, rb2.r, rb2.t);
                            }
                        }
                        if blobs_env {
                            for c in h.cbl.ids(wd.cblobs) {
                                let cb = &h.cblobs[c as usize];
                                dump_blob("   b", &h.ols, cb, false);
                            }
                        }
                    }
                }
            }
        }
        "tsv" => {
            // Tesseract TSV (levels 1-5); env: PSM, LANG (eng), TD (tessdata), THREADS
            let psm: i32 = std::env::var("PSM")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(6);
            let lang = std::env::var("LANG_").unwrap_or_else(|_| "eng".into());
            let td = std::env::var("TD").unwrap_or_else(|_| "/opt/homebrew/share/tessdata".into());
            let threads: usize = std::env::var("THREADS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(1);
            let e = tesseroxide::Engine::load(&format!("{td}/{lang}.traineddata"))?;
            let opt = tesseroxide::PageOptions {
                psm,
                threads,
                ..Default::default()
            };
            let page = e.recognize_page(&pix, &opt)?;
            println!(
                "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext"
            );
            println!(
                "1\t1\t0\t0\t0\t0\t0\t0\t{}\t{}\t-1\t",
                page.width, page.height
            );
            for (bi, b) in page.blocks.iter().enumerate() {
                let bb = b.bbox;
                println!(
                    "2\t1\t{}\t0\t0\t0\t{}\t{}\t{}\t{}\t-1\t",
                    bi + 1,
                    bb.left,
                    bb.top,
                    bb.width(),
                    bb.height()
                );
                for (pi, p) in b.paragraphs.iter().enumerate() {
                    let pb = p.bbox;
                    println!(
                        "3\t1\t{}\t{}\t0\t0\t{}\t{}\t{}\t{}\t-1\t",
                        bi + 1,
                        pi + 1,
                        pb.left,
                        pb.top,
                        pb.width(),
                        pb.height()
                    );
                    for (li, l) in p.lines.iter().enumerate() {
                        let lb = l.bbox;
                        println!(
                            "4\t1\t{}\t{}\t{}\t0\t{}\t{}\t{}\t{}\t-1\t",
                            bi + 1,
                            pi + 1,
                            li + 1,
                            lb.left,
                            lb.top,
                            lb.width(),
                            lb.height()
                        );
                        for (wi, w) in l.words.iter().enumerate() {
                            let wb = w.bbox;
                            println!(
                                "5\t1\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:.6}\t{}",
                                bi + 1,
                                pi + 1,
                                li + 1,
                                wi + 1,
                                wb.left,
                                wb.top,
                                wb.width(),
                                wb.height(),
                                w.confidence,
                                w.text
                            );
                        }
                    }
                }
            }
        }
        "render" => {
            // tesseroxide::render outputs (for byte comparison with the Tesseract CLI):
            // env PSM, LANG_ (a+b), TD, FMT (txt,tsv,hocr,alto,box,lstmbox,wordstrbox), OUT (output base),
            // NAME (input name; default image path), VARS (a=b;c=d)
            use tesseroxide::render::{self, Format, PageInput, RenderOptions};
            let psm: i32 = std::env::var("PSM")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(3);
            let lang = std::env::var("LANG_").unwrap_or_else(|_| "eng".into());
            let td = std::env::var("TD").unwrap_or_else(|_| "/opt/homebrew/share/tessdata".into());
            let vars: Vec<(String, String)> = std::env::var("VARS")
                .unwrap_or_default()
                .split(';')
                .filter(|s| s.contains('='))
                .map(|s| {
                    let (a, b) = s.split_once('=').unwrap();
                    (a.to_string(), b.to_string())
                })
                .collect();
            let mut m = tesseroxide::multilang::MultiEngine::load(
                std::path::Path::new(&td),
                &lang,
                &[],
                &vars,
            )?;
            m.set_page_seg_mode(psm);
            let imgs = tesseroxide::io::read_images(&a[2])?;
            let img = imgs[0].tesseract_input();
            let yres = imgs[0].yres;
            let pix = img.to_pix();
            let mut opt = tesseroxide::PageOptions::from_params(m.main_params(), yres);
            opt.psm = psm;
            // THREADS: number of threads within a page (the result must be identical)
            opt.threads = std::env::var("THREADS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(1);
            let page = tesseroxide::page::api::recognize_page_multi(&m, (&pix).into(), &opt)?;
            let ro = RenderOptions::from_params(m.main_params());
            let name = std::env::var("NAME").unwrap_or_else(|_| a[2].clone());
            let out = std::env::var("OUT").unwrap_or_else(|_| "/tmp/tesseroxide_render".into());
            for f in std::env::var("FMT")
                .unwrap_or_else(|_| "txt,tsv,hocr".into())
                .split(',')
            {
                let (fmt, ext) = match f {
                    "txt" => (Format::Txt, "txt"),
                    "tsv" => (Format::Tsv, "tsv"),
                    "hocr" => (Format::Hocr, "hocr"),
                    "alto" => (Format::Alto, "xml"),
                    "box" => (Format::Box, "box"),
                    "lstmbox" => (Format::LstmBox, "lstm.box"),
                    "wordstrbox" => (Format::WordStrBox, "wordstr.box"),
                    _ => continue,
                };
                let pi = PageInput {
                    page: &page,
                    input_name: Some(&name),
                    image: None,
                };
                let bytes = render::render_document(fmt, &[pi], "", &ro, None)?;
                std::fs::write(format!("{out}.{ext}"), bytes)?;
            }
        }
        "rawbox" => {
            // ref/lang/rawbox format: path<TAB>x y w h (per image)
            let psm: i32 = std::env::var("PSM")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(13);
            for p in &a[2..] {
                let pix = Pix::open(p)?;
                let planes: Vec<tesseroxide::Gray> = match &pix {
                    Pix::Gray(g) => vec![g.clone()],
                    Pix::Rgb(c) => (0..3)
                        .map(|k| tesseroxide::Gray {
                            w: c.w,
                            h: c.h,
                            data: c.data.iter().skip(k).step_by(3).copied().collect(),
                        })
                        .collect(),
                };
                let refs: Vec<&tesseroxide::Gray> = planes.iter().collect();
                let r = layout::single_word_box(&refs, psm);
                println!("{}\t{} {} {} {}", p, r.0, r.1, r.2, r.3);
            }
        }
        "pitch" => {
            // ref/layout/dump pitch format: line stage + compute_fixed_pitch
            let psm: i32 = std::env::var("PSM")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(6);
            let bin = binarize(&pix);
            let (mut h, tbs, gradient) = tesseroxide::page::textord::textord_rows_single_block(
                &bin,
                psm,
                &Default::default(),
            );
            tesseroxide::page::topitch::compute_fixed_pitch(&mut h, &tbs, gradient);
            for &tb in &tbs {
                let t = &h.to_blocks[tb as usize];
                println!(
                    "PBLOCK pd {} fp {} kern {} space {} minsp {} maxnsp {} prsp {} prnsp {}",
                    t.pitch_decision as i32,
                    g9(t.fixed_pitch as f64),
                    g9(t.kern_size as f64),
                    g9(t.space_size as f64),
                    t.min_space,
                    t.max_nonspace,
                    g9(t.pr_space as f64),
                    g9(t.pr_nonsp as f64)
                );
                for r in h.rowl.ids(t.rows) {
                    let row = &h.rows[r as usize];
                    let cells: String =
                        row.char_cells.iter().map(|c| format!(" {}", c.x)).collect();
                    println!(
                        " PROW pd {} fp {} fps {} fpn {} prs {} prn {} kern {} space {} minsp {} maxnsp {} thr {} dm {} rep {} blobs {} cells{}",
                        row.pitch_decision as i32,
                        g9(row.fixed_pitch as f64),
                        g9(row.fp_space as f64),
                        g9(row.fp_nonsp as f64),
                        g9(row.pr_space as f64),
                        g9(row.pr_nonsp as f64),
                        g9(row.kern_size as f64),
                        g9(row.space_size as f64),
                        row.min_space,
                        row.max_nonspace,
                        row.space_threshold,
                        row.used_dm_model as i32,
                        row.rep_words.len(),
                        h.bbl.length(row.blobs),
                        cells
                    );
                }
            }
        }
        _ => eprintln!("unknown mode"),
    }
    Ok(())
}

/// C `%.9g` format
pub fn g9(x: f64) -> String {
    if x == 0.0 {
        return "0".into();
    }
    let s = format!("{:.8e}", x);
    let (mant, exp) = s.split_once('e').unwrap();
    let e: i32 = exp.parse().unwrap();
    if !(-4..9).contains(&e) {
        let m = mant.trim_end_matches('0').trim_end_matches('.');
        return format!("{}e{}{:02}", m, if e < 0 { '-' } else { '+' }, e.abs());
    }
    let dec = (8 - e).max(0) as usize;
    let f = format!("{:.*}", dec, x);
    if f.contains('.') {
        f.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        f
    }
}
