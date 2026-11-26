//! tfdump <before.txt> : loads ref/layout/tf's BEFORE dump (ColumnFinder state before InsertCleanPartitions),
//! runs the tesseroxide TableFinder (insert_clean_partitions + locate_tables) and prints the "after
//! LocateTables" dump in the same format as tf.
use std::collections::HashMap;
use tesseroxide::page::bbgrid::GridSearch;
use tesseroxide::page::blobbox::{FlowType, Heap, RegionType};
use tesseroxide::page::colpart::Parts;
use tesseroxide::page::colpartgrid::PartGrid;
use tesseroxide::page::colpartset::Sets;
use tesseroxide::page::elist::NIL;
use tesseroxide::page::geom::{ICoord, TBox};
use tesseroxide::page::ocr::PolyType;
use tesseroxide::page::outline::Outlines;
use tesseroxide::page::tablefind::TableFinder;

fn region(v: i32) -> RegionType {
    use RegionType::*;
    [
        Noise, HLine, VLine, RectImage, PolyImage, Unknown, VertText, Text,
    ][v as usize]
}
fn flow(v: i32) -> FlowType {
    use FlowType::*;
    [
        None,
        NonText,
        Neighbours,
        Chain,
        StrongChain,
        TextOnImage,
        Leader,
    ][v as usize]
}
fn poly(v: i32) -> PolyType {
    use PolyType::*;
    [
        Unknown,
        FlowingText,
        HeadingText,
        PulloutText,
        Equation,
        InlineEquation,
        Table,
        VerticalText,
        CaptionText,
        FlowingImage,
        HeadingImage,
        PulloutImage,
        HorzLine,
        VertLine,
        Noise,
    ][v as usize]
}

/// Fields from a "key value..." style line
struct Fields(Vec<String>);
impl Fields {
    fn after(&self, key: &str, n: usize) -> Vec<i64> {
        let i = self
            .0
            .iter()
            .position(|t| t == key)
            .unwrap_or_else(|| panic!("{key} missing"));
        (1..=n)
            .map(|k| self.0[i + k].parse::<i64>().unwrap())
            .collect()
    }
    fn get(&self, key: &str) -> i32 {
        self.after(key, 1)[0] as i32
    }
}

/// Build a partition from a P/SP line
fn load_part(ps: &mut Parts, f: &Fields) -> u32 {
    let t = &f.0;
    let bx: Vec<i32> = (1..5).map(|k| t[k].parse().unwrap()).collect();
    let v = f.after("v", 2);
    let p = ps.new_part(region(f.get("bt")), ICoord::new(v[0] as i32, v[1] as i32));
    let c = &mut ps[p];
    c.bounding_box = TBox::new(bx[0], bx[1], bx[2], bx[3]);
    c.type_ = poly(f.get("t"));
    c.flow = flow(f.get("fl"));
    let col = f.after("col", 2);
    c.first_column = col[0] as i32;
    c.last_column = col[1] as i32;
    let m = f.after("m", 2);
    c.left_margin = m[0] as i32;
    c.right_margin = m[1] as i32;
    let med = f.after("med", 6);
    c.median_top = med[0] as i32;
    c.median_bottom = med[1] as i32;
    c.median_height = med[2] as i32;
    c.median_left = med[3] as i32;
    c.median_right = med[4] as i32;
    c.median_width = med[5] as i32;
    let k = f.after("key", 4);
    c.left_key = k[0] as i32;
    c.left_key_tab = k[1] != 0;
    c.right_key = k[2] as i32;
    c.right_key_tab = k[3] != 0;
    c.good_width = f.get("gw") != 0;
    c.good_column = f.get("gc") != 0;
    c.owns_blobs = f.get("own") != 0;
    let sp = f.after("sp", 4);
    c.space_above = sp[0] as i32;
    c.space_below = sp[1] as i32;
    c.space_to_left = sp[2] as i32;
    c.space_to_right = sp[3] as i32;
    c.inside_table_column = f.get("itc") != 0;
    c.type_before_table = poly(f.get("tbt"));
    c.last_add_was_vertical = c.is_vertical_type();
    p
}

fn part_line(tag: &str, ps: &Parts, p: u32, ids: &HashMap<u32, i32>) -> String {
    let c = &ps[p];
    let b = c.bounding_box;
    let nid = |q: u32| {
        if q == NIL {
            -1
        } else {
            *ids.get(&q).unwrap_or(&-2)
        }
    };
    format!(
        "{tag} {} {} {} {} t {} bt {} fl {} col {} {} m {} {} med {} {} {} {} {} {} key {} {} {} {} v {} {} gw {} gc {} own {} nb {} pu {} pl {} sp {} {} {} {} nn {} {} itc {} tbt {}",
        b.l,
        b.b,
        b.r,
        b.t,
        c.type_ as i32,
        c.blob_type as i32,
        c.flow as i32,
        c.first_column,
        c.last_column,
        c.left_margin,
        c.right_margin,
        c.median_top,
        c.median_bottom,
        c.median_height,
        c.median_left,
        c.median_right,
        c.median_width,
        c.left_key,
        c.left_key_tab as i32,
        c.right_key,
        c.right_key_tab as i32,
        c.vertical.x,
        c.vertical.y,
        c.good_width as i32,
        c.good_column as i32,
        c.owns_blobs as i32,
        ps.boxes_count(p),
        ps.partner_ids(p, true).len(),
        ps.partner_ids(p, false).len(),
        c.space_above,
        c.space_below,
        c.space_to_left,
        c.space_to_right,
        nid(c.nearest_neighbor_above),
        nid(c.nearest_neighbor_below),
        c.inside_table_column as i32,
        c.type_before_table as i32
    )
}

fn grid_parts(g: &PartGrid, ps: &Parts) -> Vec<u32> {
    g.all_parts(ps)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let text = std::fs::read_to_string(&a[1]).unwrap();
    let mut lines = text
        .lines()
        .map(|l| Fields(l.split_whitespace().map(String::from).collect()))
        .peekable();
    let g = lines.next().unwrap();
    let gv: Vec<i32> = g.0[1..].iter().map(|s| s.parse().unwrap()).collect();
    let (gridsize, bleft, tright, res, ltr) = (
        gv[0],
        ICoord::new(gv[1], gv[2]),
        ICoord::new(gv[3], gv[4]),
        gv[5],
        gv[6] != 0,
    );
    let cw = lines.next().unwrap();
    let n: usize = cw.0[1].parse().unwrap();
    let column_widths: Vec<(i32, i32)> = (0..n)
        .map(|i| {
            (
                cw.0[2 + 2 * i].parse().unwrap(),
                cw.0[3 + 2 * i].parse().unwrap(),
            )
        })
        .collect();
    let mut h = Heap::new(Outlines::new(), tright.x, tright.y);
    let mut ps = Parts::new();
    let mut sets = Sets::default();
    let nsets: usize = lines.next().unwrap().0[1].parse().unwrap();
    let mut set_ids = Vec::new();
    for _ in 0..nsets {
        let k: usize = lines.next().unwrap().0[1].parse().unwrap();
        let l = ps.new_list();
        for _ in 0..k {
            let f = lines.next().unwrap();
            let p = load_part(&mut ps, &f);
            ps.l.push_back(l, p);
        }
        set_ids.push(sets.new_from_list(&mut ps, l));
    }
    let bc = lines.next().unwrap();
    let best_columns: Vec<u32> = bc.0[1..]
        .iter()
        .map(|s| s.parse::<i32>().unwrap())
        .map(|i| if i < 0 { NIL } else { set_ids[i as usize] })
        .collect();
    let nparts: usize = lines.next().unwrap().0[1].parse().unwrap();
    let mut parts = Vec::new();
    let mut blobs: Vec<(u32, i32)> = Vec::new();
    let mut partners: Vec<(u32, Vec<i32>, Vec<i32>)> = Vec::new();
    for _ in 0..nparts {
        let f = lines.next().unwrap();
        let p = load_part(&mut ps, &f);
        parts.push(p);
        let nb = f.get("nb");
        for _ in 0..nb {
            let b = lines.next().unwrap();
            let t = &b.0;
            let bx: Vec<i32> = (1..5).map(|k| t[k].parse().unwrap()).collect();
            let id = h.new_bbox(NIL);
            let blob = &mut h.bb[id as usize];
            blob.bx = TBox::new(bx[0], bx[1], bx[2], bx[3]);
            blob.base_char_top = bx[3];
            blob.base_char_bottom = bx[1];
            blob.region_type = region(b.get("rt"));
            blob.flow = flow(b.get("fl"));
            let sw = b.after("sw", 0);
            let _ = sw;
            let i = t.iter().position(|s| s == "sw").unwrap();
            let hx = |k: usize| f32::from_bits(u32::from_str_radix(&t[i + k], 16).unwrap());
            blob.horz_stroke_width = hx(1);
            blob.vert_stroke_width = hx(2);
            blob.area_stroke_width = hx(3);
            blobs.push((id, b.get("own")));
            let bl = ps[p].boxes;
            ps.cl.push_back(bl, id);
        }
        let pu = lines.next().unwrap();
        let pl = lines.next().unwrap();
        partners.push((
            p,
            pu.0[2..].iter().map(|s| s.parse().unwrap()).collect(),
            pl.0[2..].iter().map(|s| s.parse().unwrap()).collect(),
        ));
    }
    for (p, up, lo) in partners {
        for (upper, v) in [(true, up), (false, lo)] {
            let l = ps.partners(p, upper);
            for q in v {
                assert!(q >= 0, "non-grid partner");
                let q = parts[q as usize];
                ps.cl.push_back(l, q);
            }
        }
    }
    for (id, own) in blobs {
        h.bb[id as usize].owner = if own >= 0 { parts[own as usize] } else { NIL };
    }
    let mut grid = PartGrid::new(gridsize, bleft, tright);
    for &p in &parts {
        grid.insert(&ps, true, true, p);
    }
    let mut tf = TableFinder::new();
    tf.init(gridsize, bleft, tright);
    tf.set_resolution(res);
    tf.set_left_to_right_language(ltr);
    tf.insert_clean_partitions(&mut h, &mut ps, &mut grid);
    let cb = |w: i32| tesseroxide::page::tabfind::common_width(&column_widths, w);
    tf.locate_tables(&mut h, &mut ps, &mut sets, &mut grid, &best_columns, &cb);
    // dump after LocateTables
    let out_parts = grid_parts(&grid, &ps);
    let ids: HashMap<u32, i32> = out_parts
        .iter()
        .enumerate()
        .map(|(i, &p)| (p, i as i32))
        .collect();
    println!("PARTS {}", out_parts.len());
    for &p in &out_parts {
        println!("{}", part_line("P", &ps, p, &ids));
        for b in ps.boxes(p) {
            let bb = &h.bb[b as usize];
            let own = if bb.owner == NIL {
                -1
            } else {
                *ids.get(&bb.owner).unwrap_or(&-2)
            };
            println!(
                "B {} {} {} {} rt {} fl {} sw {:08x} {:08x} {:08x} own {}",
                bb.bx.l,
                bb.bx.b,
                bb.bx.r,
                bb.bx.t,
                bb.region_type as i32,
                bb.flow as i32,
                bb.horz_stroke_width.to_bits(),
                bb.vert_stroke_width.to_bits(),
                bb.area_stroke_width.to_bits(),
                own
            );
        }
    }
    let tables = tf.table_boxes();
    for t in &tables {
        println!("T {} {} {} {}", t.l, t.b, t.r, t.t);
    }
    println!("TABLES {}", tables.len());
    println!(
        "GM {} {} {}",
        tf.global_median_xheight, tf.global_median_blob_width, tf.global_median_ledding
    );
    for (name, g) in [
        ("CLEAN", &tf.clean_part_grid),
        ("LR", &tf.leader_and_ruling_grid),
        ("FRAG", &tf.fragmented_text_grid),
    ] {
        let pp = grid_parts(g, &ps);
        let ids: HashMap<u32, i32> = pp.iter().enumerate().map(|(i, &p)| (p, i as i32)).collect();
        println!("{name} {}", pp.len());
        for &p in &pp {
            println!("{}", part_line("Q", &ps, p, &ids));
        }
    }
    let _ = GridSearch::new();
}
