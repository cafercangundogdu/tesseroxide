//! `ref/layout/sw` (C++ ColumnFinder early stages: SetupAndFilterNoise ... GradeBlobsIntoPartitions)
//! dump in the same format. Usage: swdump <input.pbm> <resolution> [psm]
//!   Input is the thresholded binary image written by `sw` through INBIN. STAGE=1: first stage only.
use std::collections::HashMap;
use tesseroxide::page::blobbox::Heap;
use tesseroxide::page::colfind::{
    ColumnFinder, K_MAX_CREDIBLE_RESOLUTION, K_MIN_CREDIBLE_RESOLUTION,
    K_RESOLUTION_ESTIMATION_FACTOR,
};
use tesseroxide::page::elist::{ListId, NIL};
use tesseroxide::page::geom::{TBox, int_cast_rounded};
use tesseroxide::page::outline::Bitmap;
use tesseroxide::page::textord::psm;
use tesseroxide::page::{linefind, tordmain};

fn read_pbm(path: &str) -> Bitmap {
    let d = std::fs::read(path).expect("could not be read");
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

fn g9(x: f64) -> String {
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

fn pbox(b: &TBox) -> String {
    format!(" {} {} {} {}", b.l, b.b, b.r, b.t)
}

fn dump_blob(tag: &str, h: &Heap, b: u32, ids: &HashMap<u32, i32>) {
    let x = &h.bb[b as usize];
    let mut s = format!("{}{}", tag, pbox(&x.bx));
    s += &format!(
        " rt {} fl {} hv {}{} sw {:08x} {:08x} {:08x} lt {} rt {} rule {} {} {} {} lead {}{} j {} dia {} {}",
        x.region_type as i32,
        x.flow as i32,
        x.horz_possible as i32,
        x.vert_possible as i32,
        x.horz_stroke_width.to_bits(),
        x.vert_stroke_width.to_bits(),
        x.area_stroke_width.to_bits(),
        x.left_tab_type as i32,
        x.right_tab_type as i32,
        x.left_rule,
        x.right_rule,
        x.left_crossing_rule,
        x.right_crossing_rule,
        x.leader_on_left as i32,
        x.leader_on_right as i32,
        x.joined as i32,
        x.base_char_top,
        x.base_char_bottom
    );
    for d in 0..4 {
        let n = x.neighbours[d];
        if n != NIL {
            s += &format!(
                " n{}{} g{}",
                d,
                pbox(&h.bb[n as usize].bx),
                x.good_stroke_neighbours[d] as i32
            );
        } else {
            s += &format!(" n{} -", d);
        }
    }
    if x.owner != NIL {
        s += &format!(" own {}", ids.get(&x.owner).copied().unwrap_or(-2));
    } else {
        s += " own -1";
    }
    println!("{}", s);
}

fn dump_list(tag: &str, h: &Heap, l: ListId, ids: &HashMap<u32, i32>) {
    let v = h.bbl.ids(l);
    println!("{} {}", tag, v.len());
    for b in v {
        dump_blob(tag, h, b, ids);
    }
}

fn dump_block(stage: &str, h: &Heap, tb: u32, ids: &HashMap<u32, i32>) {
    println!("STAGE {}", stage);
    let t = &h.to_blocks[tb as usize];
    dump_list("BL", h, t.blobs, ids);
    dump_list("SM", h, t.small_blobs, ids);
    dump_list("NO", h, t.noise_blobs, ids);
    dump_list("LA", h, t.large_blobs, ids);
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut bin = read_pbm(&a[1]);
    let res: i32 = a[2].parse().unwrap();
    let pageseg_mode: i32 = a.get(3).map_or(3, |s| s.parse().unwrap());
    println!("res {} size {} {}", res, bin.w, bin.h);
    let prep = linefind::prepare_page_seg(&mut bin, res, psm::col_find_enabled(pageseg_mode));
    let mut photo = tesseroxide::page::pbits::PBits::from_bitmap(
        &prep.photo_mask.unwrap_or_else(|| Bitmap::new(bin.w, bin.h)),
    );
    let (mut h, block, tb) = tordmain::find_components(&bin, true);
    let blkbox = h.ocr.blocks[block as usize].bx;
    let line_size = h.to_blocks[tb as usize].line_size;
    let mut est = res;
    if res == K_MIN_CREDIBLE_RESOLUTION {
        let r = int_cast_rounded(line_size as f64 * K_RESOLUTION_ESTIMATION_FACTOR);
        if r > est && r < K_MAX_CREDIBLE_RESOLUTION {
            est = r;
        }
    }
    println!("est {} line_size {}", est, g9(line_size as f64));
    if line_size < 2.0 {
        return;
    }
    let mut f = ColumnFinder::new(
        &mut h,
        line_size as i32,
        blkbox.botleft(),
        blkbox.topright(),
        est,
        false,
        0.75,
        prep.tvs,
        prep.v_lines,
        prep.h_lines,
        prep.vertical_x,
        prep.vertical_y,
    );
    f.setup_and_filter_noise(&mut h, pageseg_mode, &mut photo, tb);
    let nm = f.nontext_map.as_ref().unwrap();
    let (hh, n) = hash_pix(&nm.to_bitmap());
    println!("nontext {:08x} {} {} {}", hh, n, nm.w, nm.h);
    let mut vertical_text = pageseg_mode == psm::SINGLE_BLOCK_VERT_TEXT;
    if !vertical_text && psm::orientation_enabled(pageseg_mode) {
        let mut osd = Vec::new();
        vertical_text = f
            .stroke_width
            .as_mut()
            .unwrap()
            .test_vertical_text_direction(&mut h, 0.5, tb, &mut osd);
    }
    println!("vertical {}", vertical_text as i32);
    f.correct_orientation(&mut h, tb, vertical_text, 0);
    let empty = HashMap::new();
    dump_block("setup", &h, tb, &empty);
    if std::env::var("STAGE").ok().as_deref() == Some("1") {
        return;
    }
    photo.or_in_place(f.nontext_map.as_ref().unwrap());
    {
        let sw = f.stroke_width.as_mut().unwrap();
        sw.find_leader_partitions(&mut h, tb, &mut f.ps, &mut f.part_grid);
        sw.remove_line_residue(&mut h, &mut f.ps, f.big_parts);
    }
    let (mgw, frac) = (f.min_gutter_width, f.tabfind_aligned_gap_fraction);
    f.tf.find_initial_tab_vectors(&mut h, None, mgw, frac, tb);
    f.tf.set_block_rule_edges(&mut h, tb);
    let diacritic_blobs = h.bbl.new_list();
    {
        let nm = f.nontext_map.as_ref().unwrap();
        let sw = f.stroke_width.as_mut().unwrap();
        let rr = f.rerotate;
        sw.grade_blobs_into_partitions(
            &mut h,
            pageseg_mode,
            rr,
            tb,
            nm,
            &f.denorm,
            f.cjk_script,
            &mut f.projection,
            Some(diacritic_blobs),
            &mut f.ps,
            &mut f.part_grid,
            f.big_parts,
        );
    }
    let parts = f.part_grid.all_parts(&f.ps);
    let bigs = f.ps.list_ids(f.big_parts);
    let mut ids = HashMap::new();
    let mut k = 0;
    for &p in parts.iter().chain(bigs.iter()) {
        ids.insert(p, k);
        k += 1;
    }
    println!("PARTS {} BIG {}", parts.len(), bigs.len());
    let mut k = 0;
    for (tag, list) in [("P", &parts), ("G", &bigs)] {
        for &p in list.iter() {
            let c = &f.ps[p];
            println!(
                "{} {}{} bt {} fl {} ty {} med {} {} {} {} {} {} key {}{} {}{} mar {} {} n {} bo {}",
                tag,
                k,
                pbox(&c.bounding_box),
                c.blob_type as i32,
                c.flow as i32,
                c.type_ as i32,
                c.median_bottom,
                c.median_top,
                c.median_height,
                c.median_left,
                c.median_right,
                c.median_width,
                c.left_key,
                if c.left_key_tab { 'T' } else { 'B' },
                c.right_key,
                if c.right_key_tab { 'T' } else { 'B' },
                c.left_margin,
                c.right_margin,
                f.ps.boxes_count(p),
                c.block_owned as i32
            );
            for b in f.ps.boxes(p) {
                println!("  b{}", pbox(&h.bb[b as usize].bx));
            }
            k += 1;
        }
    }
    dump_block("grade", &h, tb, &ids);
    dump_list("DI", &h, diacritic_blobs, &ids);
}
