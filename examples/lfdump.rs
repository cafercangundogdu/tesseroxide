//! Produces output in the same format as `ref/layout/lf` (C++ LineFinder::FindAndRemoveLines + ImageFind::FindImages dump).
//! Usage: lfdump <input.pbm> <resolution>
//!   Input is the thresholded binary image written by `lf` with INBIN (P4 PBM, 1 = black).
//!   OUTBIN / OUTPHOTO environment variables: write the result images as PBM.
use std::io::Write;
use tesseroxide::page::linefind;
use tesseroxide::page::outline::Bitmap;
use tesseroxide::page::tabvector::TabVectors;

fn read_pbm(path: &str) -> Bitmap {
    let d = std::fs::read(path).expect("read failed");
    // header: P4 <whitespace/comment> w h <single whitespace> data
    let mut pos = 0usize;
    let mut fields = Vec::new();
    while fields.len() < 3 {
        while d[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if d[pos] == b'#' {
            while d[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }
        let s = pos;
        while !d[pos].is_ascii_whitespace() {
            pos += 1;
        }
        fields.push(String::from_utf8_lossy(&d[s..pos]).to_string());
    }
    pos += 1;
    assert_eq!(fields[0], "P4");
    let w: i32 = fields[1].parse().unwrap();
    let h: i32 = fields[2].parse().unwrap();
    let rb = ((w + 7) / 8) as usize;
    let mut b = Bitmap::new(w, h);
    for y in 0..h as usize {
        for x in 0..w as usize {
            if d[pos + y * rb + x / 8] & (0x80 >> (x % 8)) != 0 {
                b.data[y * w as usize + x] = 1;
            }
        }
    }
    b
}

fn write_pbm(path: &str, b: &Bitmap) {
    let mut f = std::fs::File::create(path).unwrap();
    write!(f, "P4\n{} {}\n", b.w, b.h).unwrap();
    let rb = ((b.w + 7) / 8) as usize;
    let mut row = vec![0u8; rb];
    for y in 0..b.h as usize {
        row.iter_mut().for_each(|v| *v = 0);
        for x in 0..b.w as usize {
            if b.data[y * b.w as usize + x] != 0 {
                row[x / 8] |= 0x80 >> (x % 8);
            }
        }
        f.write_all(&row).unwrap();
    }
}

fn hash_pix(b: &Bitmap) -> (u32, i32) {
    let mut h: u32 = 2166136261;
    let mut n = 0;
    for &v in &b.data {
        let v = (v != 0) as u32;
        n += v as i32;
        h ^= v;
        h = h.wrapping_mul(16777619);
    }
    (h, n)
}

fn dump_vectors(tag: &str, tvs: &TabVectors, l: u32) {
    let ids = tvs.ids(l);
    println!("{} {}", tag, ids.len());
    for id in ids {
        let v = &tvs.v[id as usize];
        println!(
            "{} {} {} {} {} ext {} {} key {} al {} mw {} ps {} inter {} boxes {}",
            tag,
            v.startpt.x,
            v.startpt.y,
            v.endpt.x,
            v.endpt.y,
            v.extended_ymin,
            v.extended_ymax,
            v.sort_key,
            v.alignment as i32,
            v.mean_width,
            v.percent_score,
            v.intersects_other_lines as i32,
            tvs.box_count(id)
        );
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 3 {
        eprintln!("usage: lfdump <input.pbm> <resolution>");
        std::process::exit(2);
    }
    let t0 = std::time::Instant::now();
    let mut bin = read_pbm(&a[1]);
    let t1 = std::time::Instant::now();
    let res: i32 = a[2].parse().unwrap();
    println!("res {} size {} {}", res, bin.w, bin.h);
    let mut tvs = TabVectors::new();
    let v_lines = tvs.new_list();
    let h_lines = tvs.new_list();
    let (mut vx, mut vy) = (0, 1);
    linefind::find_and_remove_lines(res, &mut bin, &mut vx, &mut vy, &mut tvs, v_lines, h_lines);
    let t2 = std::time::Instant::now();
    println!("vertical {} {}", vx, vy);
    dump_vectors("V", &tvs, v_lines);
    dump_vectors("H", &tvs, h_lines);
    let (h, n) = hash_pix(&bin);
    println!("bin {:08x} {}", h, n);
    if let Ok(p) = std::env::var("OUTBIN") {
        write_pbm(&p, &bin);
    }
    let photo = tesseroxide::page::imagefind::find_images(&bin);
    let t3 = std::time::Instant::now();
    if std::env::var("TIME").is_ok() {
        eprintln!("read {:?} line {:?} photo {:?}", t1 - t0, t2 - t1, t3 - t2);
    }
    let (h, n) = hash_pix(&photo);
    println!("photo {:08x} {} {} {}", h, n, photo.w, photo.h);
    if let Ok(p) = std::env::var("OUTPHOTO") {
        write_pbm(&p, &photo);
    }
}
