//! JPEG 2000 corpus: comparison of `ref/io/jp2/files` (gen_jp2.py, gen_jp2_stress.py, gen_ht.py) against
//! `ref/io/jp2/dumps` (leptdump: Leptonica pixRead + Homebrew OpenJPEG 2.5.4) and `tdumps` (tessinput:
//! Tesseract `SetImage` + `GetInputImage()`). Skipped if not present in the environment.
//! Run: `cargo test --release io::jp2::tests -- --nocapture` (filtered with `TESSEROXIDE_JP2_ONLY=ad`).
use crate::io::read_images;

#[test]
fn leptonica_jp2_corpus() {
    let dir = std::env::var("TESSEROXIDE_JP2_REF").unwrap_or_else(|_| {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .map(|a| a.join("ref/io/jp2"))
            .find(|p| p.join("files").is_dir())
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    });
    let files = std::path::Path::new(&dir).join("files");
    let dumps = std::path::Path::new(&dir).join("dumps");
    let tdumps = std::path::Path::new(&dir).join("tdumps");
    let Ok(rd) = std::fs::read_dir(&files) else {
        eprintln!("ref/io/jp2 missing, skipped ({dir})");
        return;
    };
    let mut names: Vec<_> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    let only = std::env::var("TESSEROXIDE_JP2_ONLY").ok();
    let (mut ok, mut bad) = (0, Vec::new());
    for n in &names {
        if only.as_ref().is_some_and(|o| !n.contains(o.as_str())) {
            continue;
        }
        let pages: usize = std::fs::read_to_string(dumps.join(format!("{n}.pages")))
            .map(|s| s.trim().parse().unwrap_or(0))
            .unwrap_or(0);
        let got = read_images(files.join(n));
        let res = match (&got, pages) {
            (Err(_), 0) => Ok(()),
            (Err(e), _) => Err(format!("error: {e}")),
            (Ok(_), 0) => Err("Leptonica could not read, we read it".to_string()),
            (Ok(v), _) => compare(&v[0], &dumps.join(format!("{n}.0.dump"))).and_then(|_| {
                let t = tdumps.join(format!("{n}.0.dump"));
                if t.exists() {
                    compare(&v[0].tesseract_input(), &t)
                        .map_err(|e| format!("tesseract input: {e}"))
                } else {
                    Ok(())
                }
            }),
        };
        match res {
            Ok(()) => ok += 1,
            Err(e) => bad.push(format!("{n}: {e}")),
        }
    }
    eprintln!("jp2 corpus: {ok} same, {} different", bad.len());
    for b in &bad {
        eprintln!("  DIFF {b}");
    }
    assert!(bad.is_empty());
}

fn compare(img: &crate::io::Image, dump: &std::path::Path) -> Result<(), String> {
    let d = std::fs::read(dump).map_err(|e| e.to_string())?;
    let nl = d.iter().position(|&b| b == b'\n').ok_or("header")?;
    let hdr: Vec<i64> = std::str::from_utf8(&d[..nl])
        .unwrap()
        .split_whitespace()
        .map(|s| s.parse().unwrap())
        .collect();
    let mine = [
        img.w as i64,
        img.h as i64,
        img.depth as i64,
        img.spp as i64,
        img.xres as i64,
        img.yres as i64,
        img.format.iff() as i64,
    ];
    if mine[..] != hdr[..7] {
        return Err(format!("header {mine:?} != {:?}", &hdr[..7]));
    }
    let px: Vec<u32> = d[nl + 1..]
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    let vals = img.values();
    if px.len() != vals.len() {
        return Err("pixel count".into());
    }
    let diff = px.iter().zip(&vals).filter(|(a, b)| a != b).count();
    if diff > 0 {
        let (i, (a, b)) = px
            .iter()
            .zip(&vals)
            .enumerate()
            .find(|(_, (a, b))| a != b)
            .unwrap();
        return Err(format!(
            "{diff} pixels differ; first ({}, {}): lept {a:08x} ours {b:08x}",
            i % img.w,
            i / img.w
        ));
    }
    Ok(())
}

/// Timing measurement: `TESSEROXIDE_JP2_BENCH=file cargo test --release io::jp2::tests::bench -- --ignored --nocapture`
#[test]
#[ignore]
fn bench() {
    let Ok(p) = std::env::var("TESSEROXIDE_JP2_BENCH") else {
        return;
    };
    let d = std::fs::read(p).unwrap();
    for _ in 0..3 {
        let t = std::time::Instant::now();
        let img = super::decode(&d).unwrap();
        eprintln!(
            "{}x{}: {:.1} ms",
            img.w,
            img.h,
            t.elapsed().as_secs_f64() * 1e3
        );
    }
}

/// Main header of a codestream with `tiles` tiles of 1 x 1 pixel and `comps` components, up to the first SOT marker.
fn main_header(tiles: u32, comps: u16) -> Vec<u8> {
    let mut siz = vec![0, 0];
    for v in [tiles, 1, 0, 0, 1, 1, 0, 0] {
        siz.extend(v.to_be_bytes());
    }
    siz.extend(comps.to_be_bytes());
    siz.extend([7, 1, 1].repeat(comps as usize));
    let mut d = vec![0xff, 0x4f];
    for (marker, body) in [
        (0x51, &siz[..]),
        (0x52, &[0, 0, 0, 1, 0, 0, 4, 4, 0, 1]),
        (0x5c, &[0x40, 0x40]),
        (0x90, &[0, 0, 0, 0, 0, 0, 0, 1]),
    ] {
        d.extend([0xff, marker]);
        d.extend((body.len() as u16 + 2).to_be_bytes());
        d.extend(body);
    }
    d
}

/// Every tile has its own parameters for every component: a 49 KB header could ask for more than a terabyte.
#[test]
fn tile_component_limit() {
    for (tiles, comps) in [(65535, 16384), (2000, 16384), (17, 16384), (65535, 5)] {
        let e = super::opj_decode(&main_header(tiles, comps), true).unwrap_err();
        assert_eq!(e, "too many tiles and components", "{tiles} x {comps}");
    }
    for (tiles, comps) in [(16, 16384), (65535, 4), (1, 1)] {
        let e = super::opj_decode(&main_header(tiles, comps), true).unwrap_err();
        assert_ne!(e, "too many tiles and components", "{tiles} x {comps}");
    }
}

/// OpenJPEG component dumps (`ref/io/jp2/cdumps_*`, opjdump.c): Homebrew arm64 (fmadd; an x86-64-v3 GCC build
/// gives the same dumps, checked with `TESSEROXIDE_X86_MARCH=x86-64-v3`) and a source build without FMA (the
/// counterpart of the x86-64 SSE path; `FORCE_UNFUSED`). Independently of the
/// Leptonica conversion, all components (12/16 bit, signed, subsampled included) are compared.
#[test]
fn openjpeg_component_dumps() {
    // TESSEROXIDE_JP2_REF (platform reference bundle, docker/ref_suite.sh) or ref/io/jp2 in parent directories
    let env_dir = std::env::var_os("TESSEROXIDE_JP2_REF").map(std::path::PathBuf::from);
    let Some(dir) = env_dir
        .into_iter()
        .chain(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .map(|a| a.join("ref/io/jp2")),
        )
        .find(|p| p.join("cdumps_brew").is_dir() || p.join("cdumps_nofma").is_dir())
    else {
        eprintln!("cdumps missing, skipped");
        return;
    };
    let only = std::env::var("TESSEROXIDE_JP2_ONLY").ok();
    let mut names: Vec<_> = std::fs::read_dir(dir.join("files"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    for (sub, unfused) in [("cdumps_brew", false), ("cdumps_nofma", true)] {
        // the fused dumps are this platform's only where OpenJPEG contracts: arm64, or an x86-64-v3 build
        let v3 =
            cfg!(target_arch = "x86_64") && crate::act::x86_level() == crate::act::X86Level::V3;
        if cfg!(not(target_arch = "aarch64")) && !v3 && !unfused {
            continue;
        }
        super::dwt::FORCE_UNFUSED.with(|f| f.set(unfused));
        let (mut ok, mut bad) = (0, Vec::new());
        for n in &names {
            if only.as_ref().is_some_and(|o| !n.contains(o.as_str())) {
                continue;
            }
            let Ok(want) = std::fs::read(dir.join(sub).join(n)) else {
                continue;
            };
            let d = std::fs::read(dir.join("files").join(n)).unwrap();
            let j2k = d.starts_with(&[0xff, 0x4f, 0xff, 0x51]);
            let mut out = Vec::new();
            match super::opj_decode(&d, j2k) {
                Err(_) => out.extend_from_slice(b"0\n"),
                Ok(comps) => {
                    out.extend_from_slice(format!("{}\n", comps.len()).as_bytes());
                    for c in &comps {
                        out.extend_from_slice(
                            format!("{} {} {} {}\n", c.w, c.h, c.prec, c.sgnd).as_bytes(),
                        );
                        for v in c
                            .data
                            .as_deref()
                            .unwrap_or(&[])
                            .iter()
                            .take(c.w as usize * c.h as usize)
                        {
                            out.extend_from_slice(&v.to_le_bytes());
                        }
                    }
                }
            }
            if out == want {
                ok += 1;
            } else {
                let head =
                    |b: &[u8]| String::from_utf8_lossy(&b[..b.len().min(14)]).replace('\n', " ");
                bad.push(format!("{n}: opj [{}] biz [{}]", head(&want), head(&out)));
            }
        }
        super::dwt::FORCE_UNFUSED.with(|f| f.set(false));
        eprintln!("{sub}: {ok} same, {} different", bad.len());
        for b in &bad {
            eprintln!("  DIFF {b}");
        }
        assert!(bad.is_empty());
    }
}
