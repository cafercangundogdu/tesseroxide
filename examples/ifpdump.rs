//! Loads the `ref/layout/ifp` "before" dump (ColPartitionGrid + big_parts + blobs before FindImagePartitions) and
//! the photo mask, runs Rust `find_image_partitions` -> `transfer_image_parts_to_image_mask` ->
//! `find_image_partitions`, and writes the "after" dump in the same format as C++ `ifp`.
//! Usage: ifpdump <before.txt> <mask.pbm>
use std::collections::HashMap;
use std::io::Write;
use tesseroxide::page::bbgrid::GridSearch;
use tesseroxide::page::blobbox::{FlowType, Heap, RegionType, TabType};
use tesseroxide::page::colpart::Parts;
use tesseroxide::page::colpartgrid::PartGrid;
use tesseroxide::page::elist::{ListId, NIL};
use tesseroxide::page::geom::{FCoord, ICoord, TBox};
use tesseroxide::page::imagefind;
use tesseroxide::page::ocr::PolyType;
use tesseroxide::page::outline::{Bitmap, Outlines};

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

const RT: [RegionType; 8] = [
    RegionType::Noise,
    RegionType::HLine,
    RegionType::VLine,
    RegionType::RectImage,
    RegionType::PolyImage,
    RegionType::Unknown,
    RegionType::VertText,
    RegionType::Text,
];
const FT: [FlowType; 7] = [
    FlowType::None,
    FlowType::NonText,
    FlowType::Neighbours,
    FlowType::Chain,
    FlowType::StrongChain,
    FlowType::TextOnImage,
    FlowType::Leader,
];
const TT: [TabType; 6] = [
    TabType::None,
    TabType::Deleted,
    TabType::MaybeRagged,
    TabType::MaybeAligned,
    TabType::Confirmed,
    TabType::VLine,
];
const PT: [PolyType; 15] = [
    PolyType::Unknown,
    PolyType::FlowingText,
    PolyType::HeadingText,
    PolyType::PulloutText,
    PolyType::Equation,
    PolyType::InlineEquation,
    PolyType::Table,
    PolyType::VerticalText,
    PolyType::CaptionText,
    PolyType::FlowingImage,
    PolyType::HeadingImage,
    PolyType::PulloutImage,
    PolyType::HorzLine,
    PolyType::VertLine,
    PolyType::Noise,
];

/// the n integers that follow the key on a "key value..." line
fn after(t: &[&str], key: &str, n: usize) -> Vec<i32> {
    let i = t
        .iter()
        .position(|&x| x == key)
        .unwrap_or_else(|| panic!("key not found: {}", key));
    (0..n).map(|k| t[i + 1 + k].parse().unwrap()).collect()
}

struct State {
    h: Heap,
    ps: Parts,
    grid: PartGrid,
    big: ListId,
    rot: FCoord,
    rerot: FCoord,
}

fn load(path: &str, w: i32, hh: i32) -> State {
    let txt = std::fs::read_to_string(path).unwrap();
    let lines: Vec<&str> = txt.lines().collect();
    let mut h = Heap::new(Outlines::new(), w, hh);
    let mut ps = Parts::new();
    let t0: Vec<&str> = lines[0].split_whitespace().collect();
    let rot = FCoord::new(t0[1].parse().unwrap(), t0[2].parse().unwrap());
    let rerot = FCoord::new(t0[4].parse().unwrap(), t0[5].parse().unwrap());
    let g: Vec<i32> = lines[1]
        .split_whitespace()
        .skip(1)
        .map(|x| x.parse().unwrap())
        .collect();
    let mut grid = PartGrid::new(g[0], ICoord::new(g[1], g[2]), ICoord::new(g[3], g[4]));
    let np: usize = lines[2].split_whitespace().nth(1).unwrap().parse().unwrap();
    let pids: Vec<u32> = (0..np)
        .map(|_| ps.new_part(RegionType::Unknown, ICoord::new(0, 1)))
        .collect();
    let pid = |i: i32| if i < 0 { NIL } else { pids[i as usize] };
    let mut blobs: HashMap<i32, u32> = HashMap::new();
    let mut cur = NIL;
    let big = ps.new_list();
    for ln in &lines[3..] {
        let t: Vec<&str> = ln.split_whitespace().collect();
        if t.is_empty() {
            continue;
        }
        match t[0] {
            "P" => {
                cur = pid(t[1].parse().unwrap());
                let c = &mut ps[cur];
                let b = after(&t, "box", 4);
                c.bounding_box = TBox::new(b[0], b[1], b[2], b[3]);
                c.blob_type = RT[after(&t, "bt", 1)[0] as usize];
                c.flow = FT[after(&t, "fl", 1)[0] as usize];
                c.type_ = PT[after(&t, "ty", 1)[0] as usize];
                let m = after(&t, "mg", 2);
                c.left_margin = m[0];
                c.right_margin = m[1];
                let k = after(&t, "key", 2);
                c.left_key = k[0];
                c.right_key = k[1];
                let k = after(&t, "kt", 2);
                c.left_key_tab = k[0] != 0;
                c.right_key_tab = k[1] != 0;
                let m = after(&t, "med", 6);
                c.median_bottom = m[0];
                c.median_top = m[1];
                c.median_height = m[2];
                c.median_left = m[3];
                c.median_right = m[4];
                c.median_width = m[5];
                let v = after(&t, "v", 2);
                c.vertical = ICoord::new(v[0], v[1]);
                c.owns_blobs = after(&t, "own", 1)[0] != 0;
                c.block_owned = after(&t, "bo", 1)[0] != 0;
                c.desperately_merged = after(&t, "dm", 1)[0] != 0;
                c.good_width = after(&t, "gw", 1)[0] != 0;
                c.good_column = after(&t, "gc", 1)[0] != 0;
                let col = after(&t, "col", 2);
                c.first_column = col[0];
                c.last_column = col[1];
                c.side_step = after(&t, "ss", 1)[0];
                c.good_blob_score = after(&t, "gbs", 1)[0];
                c.last_add_was_vertical = after(&t, "lav", 1)[0] != 0;
                c.top_spacing = after(&t, "ts", 1)[0];
                c.bottom_spacing = after(&t, "bs", 1)[0];
            }
            "B" => {
                let bi: i32 = t[1].parse().unwrap();
                let id = *blobs.entry(bi).or_insert_with(|| {
                    let id = h.new_bbox(NIL);
                    let b = after(&t, "box", 4);
                    let bb = &mut h.bb[id as usize];
                    bb.set_bounding_box(TBox::new(b[0], b[1], b[2], b[3]));
                    bb.region_type = RT[after(&t, "rt", 1)[0] as usize];
                    bb.flow = FT[after(&t, "fl", 1)[0] as usize];
                    bb.owner = pid(after(&t, "own", 1)[0]);
                    bb.left_tab_type = TT[after(&t, "lt", 1)[0] as usize];
                    bb.right_tab_type = TT[after(&t, "rtt", 1)[0] as usize];
                    id
                });
                let l = ps[cur].boxes;
                ps.cl.push_back(l, id);
            }
            "U" | "L" => {
                let l = if t[0] == "U" {
                    ps[cur].upper_partners
                } else {
                    ps[cur].lower_partners
                };
                for x in &t[1..] {
                    let q = pid(x.parse().unwrap());
                    ps.cl.push_back(l, q);
                }
            }
            "C" => {
                let (x, y): (i32, i32) = (t[1].parse().unwrap(), t[2].parse().unwrap());
                let cell = grid.g.cells[(y * grid.g.gridwidth() + x) as usize];
                for q in &t[3..] {
                    let p = pid(q.parse().unwrap());
                    grid.g.cl.push_back(cell, p);
                }
            }
            "G" => {
                for q in &t[1..] {
                    let p = pid(q.parse().unwrap());
                    ps.l.push_back(big, p);
                }
            }
            _ => {}
        }
    }
    State {
        h,
        ps,
        grid,
        big,
        rot,
        rerot,
    }
}

fn dump(out: &mut impl Write, st: &State) {
    let (h, ps, grid) = (&st.h, &st.ps, &st.grid);
    let mut order: Vec<u32> = Vec::new();
    let mut pidx: HashMap<u32, i32> = HashMap::new();
    let mut add = |p: u32, order: &mut Vec<u32>| {
        if let std::collections::hash_map::Entry::Vacant(e) = pidx.entry(p) {
            e.insert(order.len() as i32);
            order.push(p);
        }
    };
    let mut gs = GridSearch::new();
    gs.start_full_search(&grid.g);
    loop {
        let p = grid.next_full(&mut gs, ps);
        if p == NIL {
            break;
        }
        add(p, &mut order);
    }
    let ngrid = order.len();
    for p in ps.l.ids(st.big) {
        add(p, &mut order);
    }
    let pid = |p: u32| -> i32 { *pidx.get(&p).unwrap_or(&-2) };
    let b = &grid.g.base;
    writeln!(
        out,
        "grid {} {} {} {} {}",
        b.gridsize, b.bleft.x, b.bleft.y, b.tright.x, b.tright.y
    )
    .unwrap();
    writeln!(out, "parts {} grid {}", order.len(), ngrid).unwrap();
    let mut bidx: HashMap<u32, i32> = HashMap::new();
    for &p in &order {
        let c = &ps[p];
        let x = c.bounding_box;
        writeln!(
            out,
            "P {} box {} {} {} {} bt {} fl {} ty {} mg {} {} key {} {} kt {} {} med {} {} {} {} {} {} v {} {} own {} bo {} dm {} gw {} gc {} col {} {} ss {} gbs {} lav {} ts {} bs {} nb {}",
            pid(p),
            x.l,
            x.b,
            x.r,
            x.t,
            c.blob_type as i32,
            c.flow as i32,
            c.type_ as i32,
            c.left_margin,
            c.right_margin,
            c.left_key,
            c.right_key,
            c.left_key_tab as i32,
            c.right_key_tab as i32,
            c.median_bottom,
            c.median_top,
            c.median_height,
            c.median_left,
            c.median_right,
            c.median_width,
            c.vertical.x,
            c.vertical.y,
            c.owns_blobs as i32,
            c.block_owned as i32,
            c.desperately_merged as i32,
            c.good_width as i32,
            c.good_column as i32,
            c.first_column,
            c.last_column,
            c.side_step,
            c.good_blob_score,
            c.last_add_was_vertical as i32,
            c.top_spacing,
            c.bottom_spacing,
            ps.boxes_count(p)
        )
        .unwrap();
        for bl in ps.boxes(p) {
            let n = bidx.len() as i32;
            let bi = *bidx.entry(bl).or_insert(n);
            let bb = &h.bb[bl as usize];
            let x = bb.bx;
            writeln!(
                out,
                "B {} box {} {} {} {} rt {} fl {} own {} lt {} rtt {}",
                bi,
                x.l,
                x.b,
                x.r,
                x.t,
                bb.region_type as i32,
                bb.flow as i32,
                if bb.owner == NIL { -2 } else { pid(bb.owner) },
                bb.left_tab_type as i32,
                bb.right_tab_type as i32
            )
            .unwrap();
        }
        for up in [true, false] {
            write!(out, "{}", if up { "U" } else { "L" }).unwrap();
            for q in ps.partner_ids(p, up) {
                write!(out, " {}", pid(q)).unwrap();
            }
            writeln!(out).unwrap();
        }
    }
    for y in 0..grid.g.gridheight() {
        for x in 0..grid.g.gridwidth() {
            let items = grid.g.cell_items(x, y);
            if items.is_empty() {
                continue;
            }
            write!(out, "C {} {}", x, y).unwrap();
            for q in items {
                write!(out, " {}", pid(q)).unwrap();
            }
            writeln!(out).unwrap();
        }
    }
    write!(out, "G").unwrap();
    for q in ps.l.ids(st.big) {
        write!(out, " {}", pid(q)).unwrap();
    }
    writeln!(out).unwrap();
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 3 {
        eprintln!("usage: ifpdump <before.txt> <mask.pbm>");
        std::process::exit(2);
    }
    let mask0 = read_pbm(&a[2]);
    let mut mask = tesseroxide::page::pbits::PBits::from_bitmap(&mask0);
    let mut st = load(&a[1], mask0.w, mask0.h);
    if std::env::var("ECHO").is_ok() {
        // load verification: re-emit the before dump
        let mut o = std::io::stdout();
        dump(&mut o, &st);
        return;
    }
    let (rot, rerot, big) = (st.rot, st.rerot, st.big);
    {
        let State { h, ps, grid, .. } = &mut st;
        imagefind::find_image_partitions(h, &mut mask, rot, rerot, ps, grid, big);
        imagefind::transfer_image_parts_to_image_mask(h, rerot, ps, grid, &mut mask);
        imagefind::find_image_partitions(h, &mut mask, rot, rerot, ps, grid, big);
    }
    let mut o = std::io::BufWriter::new(std::io::stdout());
    dump(&mut o, &st);
    let mut hsh: u32 = 2166136261;
    let mut n = 0;
    let mask = mask.to_bitmap();
    for &v in &mask.data {
        let v = (v != 0) as u32;
        n += v;
        hsh ^= v;
        hsh = hsh.wrapping_mul(16777619);
    }
    writeln!(o, "mask {:08x} {}", hsh, n).unwrap();
}
