// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/api/pagerenderer.cpp
//   (C) Copyright 2024
// Derived from Leptonica 1.87.0 (https://github.com/DanBloomberg/leptonica),
// BSD-2-Clause: src/ptabasic.c, src/ptafunc1.c, src/ptafunc2.c, src/numafunc1.c
//   Copyright (C) 2001 Leptonica.  All rights reserved.
// std::hash<std::string> derived from LLVM libc++ (https://libcxx.llvm.org/, as shipped with Xcode 26),
// Apache License v2.0 with LLVM Exceptions: libcxx/include/__functional/hash.h; and implemented from
// Austin Appleby's MurmurHash2 (MurmurHash64A, public domain).
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, sections 1, 2 and 7.

//! PAGE XML (2019-07-15): `TessBaseAPI::GetPAGEText` + `TessPAGERenderer` (pagerenderer.cpp).
//!
//! Polygon computations are ported bit-exactly from Leptonica `Pta` (f32 points, `ptaGetIPt` = `(int)(v + 0.5)`) and
//! `numaGetSortIndex` (shell sort) behavior.
//!
//! `AppendLinePolygon` (line polygons of lines with RTL words): "rtl = word ++ old rtl", flushed into
//! the LTR points at the next LTR word and at the end of the line. This is Tesseract 5.5.4's behavior
//! (#4647); up to 5.5.3 the RTL branch freed the caller's `Pta` (use-after-free) and the output of such
//! lines in polygon mode was undefined (crash, dropped points, "0,0" garbage, or this result).
//! The output is byte-identical to Tesseract 5.5.4.
//! `imageFilename`/`ro` id is generated with `std::hash<std::string>`: on macOS libc++ (CityHash64),
//! on Linux libstdc++ (`_Hash_bytes`, murmur2 64).
use super::fmt::{fma32, g};
use super::{Doc, PageInput, RenderOptions, Renderer, TESSERACT_VERSION, hocr_escape};
use crate::result::iter::{Level, ResultIter, StrongDirection};
use crate::result::{Orientation, Page, WritingDirection};
use std::fmt::Write as _;
use std::io::Write;

// ------------------------------------------------------------------ Leptonica Pta
#[derive(Clone, Debug, Default)]
struct Pta {
    x: Vec<f32>,
    y: Vec<f32>,
}

impl Pta {
    fn n(&self) -> usize {
        self.x.len()
    }
    fn add(&mut self, x: f32, y: f32) {
        self.x.push(x);
        self.y.push(y);
    }
    /// ptaGetPt (0, 0 when out of range)
    fn get(&self, i: i64) -> (f32, f32) {
        if i < 0 || i as usize >= self.n() {
            return (0.0, 0.0);
        }
        (self.x[i as usize], self.y[i as usize])
    }
    /// ptaGetIPt
    fn geti(&self, i: i64) -> (i32, i32) {
        if i < 0 || i as usize >= self.n() {
            return (0, 0);
        }
        (
            (self.x[i as usize] + 0.5) as i32,
            (self.y[i as usize] + 0.5) as i32,
        )
    }
    /// ptaJoin(self, src, 0, -1): points rounded to integers are added
    fn join(&mut self, src: &Pta) {
        for i in 0..src.n() {
            let (x, y) = src.geti(i as i64);
            self.add(x as f32, y as f32);
        }
    }
    /// ptaRemovePt
    fn remove(&mut self, i: i64) {
        if i >= 0 && (i as usize) < self.n() {
            self.x.remove(i as usize);
            self.y.remove(i as usize);
        }
    }
    /// ptaReverse(type = 1)
    fn reverse_int(&self) -> Pta {
        let mut d = Pta::default();
        for i in (0..self.n()).rev() {
            let (x, y) = self.geti(i as i64);
            d.add(x as f32, y as f32);
        }
        d
    }
    /// ptaTranspose
    fn transpose(&self) -> Pta {
        Pta {
            x: self.y.clone(),
            y: self.x.clone(),
        }
    }
    /// ptaGetMinMax (-1 if empty)
    fn min_max(&self) -> (f32, f32, f32, f32) {
        if self.n() == 0 {
            return (-1.0, -1.0, -1.0, -1.0);
        }
        let (mut xmin, mut ymin, mut xmax, mut ymax) =
            (1.0e20f32, 1.0e20f32, -1.0e20f32, -1.0e20f32);
        for i in 0..self.n() {
            let (x, y) = (self.x[i], self.y[i]);
            if x < xmin {
                xmin = x;
            }
            if y < ymin {
                ymin = y;
            }
            if x > xmax {
                xmax = x;
            }
            if y > ymax {
                ymax = y;
            }
        }
        (xmin, ymin, xmax, ymax)
    }
    /// ptaSort(L_SORT_BY_X, L_SORT_INCREASING): numaGetSortIndex shell sort
    fn sort_by_x(&self) -> Pta {
        let n = self.n();
        let mut a = self.x.clone();
        let mut idx: Vec<usize> = (0..n).collect();
        let mut gap = n / 2;
        while gap > 0 {
            for i in gap..n {
                let mut j = i as i64 - gap as i64;
                while j >= 0 {
                    let (ju, jg) = (j as usize, j as usize + gap);
                    if a[ju] > a[jg] {
                        a.swap(ju, jg);
                        idx.swap(ju, jg);
                    }
                    j -= gap as i64;
                }
            }
            gap /= 2;
        }
        let mut d = Pta::default();
        for i in idx {
            d.add(self.x[i], self.y[i]);
        }
        d
    }
}

/// `GetSlopeAndOffset` (f32)
fn slope_offset(x0: f32, y0: f32, x1: f32, y1: f32) -> (f32, f32) {
    let m = (y1 - y0) / (x1 - x0);
    (m, fma32(-m, x0, y0))
}

fn add_points(pts: &Pta, s: &mut String, tag: &str) {
    let _ = write!(s, "<{tag} points=\"");
    for p in 0..pts.n() {
        let (x, y) = pts.geti(p as i64);
        if p != 0 {
            s.push(' ');
        }
        let _ = write!(s, "{x},{y}");
    }
    s.push_str("\"/>\n");
}

/// `AddPointToWordPolygon`
fn add_point_to_word_polygon(
    it: &ResultIter,
    level: Level,
    top: &mut Pta,
    bottom: &mut Pta,
    wd: WritingDirection,
) {
    let b = it.bounding_box(level).unwrap_or_default();
    let (l, t, r, bo) = (b.left as f32, b.top as f32, b.right as f32, b.bottom as f32);
    if wd != WritingDirection::TopToBottom {
        top.add(l, t);
        top.add(r, t);
        bottom.add(l, bo);
        bottom.add(r, bo);
    } else {
        top.add(t, r);
        top.add(bo, r);
        bottom.add(t, l);
        bottom.add(bo, l);
    }
}

/// `RecalcPolygonline`
fn recalc_polygonline(pts: &Pta, upper: bool) -> Pta {
    let (x_min, _, x_max, _) = pts.min_max();
    let num_bin = (x_max - x_min) as i32;
    let mut bin = vec![-1.0f32; (num_bin.max(0) + 1) as usize];
    let num_pts = pts.n() as i64;
    if num_pts == 2 {
        return pts.clone();
    }
    let mut index = 0i64;
    loop {
        let (x0, y0) = pts.geti(index);
        let (x1, _) = pts.geti(index + 1);
        let mut p = (x0 as f32 - x_min) as i32;
        while (p as f32) <= x1 as f32 - x_min {
            if p >= 0 && (p as usize) < bin.len() {
                let v = &mut bin[p as usize];
                if *v == -1.0 || (!upper && y0 as f32 > *v) || (upper && (y0 as f32) < *v) {
                    *v = y0 as f32;
                }
            }
            p += 1;
        }
        index += 2;
        if index >= num_pts - 1 {
            break;
        }
    }
    let mut r = Pta::default();
    let mut y = bin[0] as i32;
    r.add(x_min, y as f32);
    for p in 1..=num_bin {
        let bp = bin.get(p as usize).copied().unwrap_or(-1.0) as i32;
        if p == num_bin {
            r.add(x_min + p as f32, y as f32);
            break;
        } else if y != bp {
            if y != -1 {
                r.add(x_min + p as f32, y as f32);
            }
            y = bp;
            if y != -1 {
                r.add(x_min + p as f32, y as f32);
            }
        }
    }
    r
}

/// `PolygonToBoxCoords`
fn polygon_to_box(pts: &Pta) -> Pta {
    let (x_min, y_min, x_max, y_max) = pts.min_max();
    let mut b = Pta::default();
    b.add(x_min, y_min);
    b.add(x_max, y_min);
    b.add(x_max, y_max);
    b.add(x_min, y_max);
    b
}

/// `UpdateBlockPoints`
fn update_block_points(
    bt: &mut Pta,
    bb: &mut Pta,
    lt: &Pta,
    lb: &Pta,
    lcnt: i32,
    last_word_in_cblock: bool,
) {
    if lcnt == 0 && last_word_in_cblock {
        bt.join(lt);
        bb.join(lb);
    } else if lcnt == 0 {
        bt.join(lt);
        let (x, y) = lb.geti(lb.n() as i64 - 1);
        bt.add(x as f32, y as f32);
        let (x, y) = lb.geti(0);
        bb.add(x as f32, y as f32);
    } else if last_word_in_cblock {
        let (x, y) = lt.geti(0);
        bb.add(x as f32, y as f32);
        bb.join(lb);
        let (x, y) = lt.geti(lt.n() as i64 - 1);
        bt.add(x as f32, y as f32);
    } else {
        let (x, y) = lt.geti(0);
        bb.add(x as f32, y as f32);
        let (x, y) = lb.geti(0);
        bb.add(x as f32, y as f32);
        let (x, y) = lt.geti(lt.n() as i64 - 1);
        bt.add(x as f32, y as f32);
        let (x, y) = lb.geti(lb.n() as i64 - 1);
        bt.add(x as f32, y as f32);
    }
}

/// `SimplifyLinePolygon`
fn simplify_line_polygon(pl: &mut Pta, tolerance: i32, upper: bool) {
    let mut index = 1i64;
    while index <= pl.n() as i64 - 2 {
        let (x0, y0) = pl.geti(index - 1);
        let (x1, y1) = pl.geti(index);
        let (x2, y2) = pl.geti(index + 1);
        if index + 2 < pl.n() as i64 {
            let (x3, y3) = pl.geti(index + 2);
            if (x3 - x0).abs() <= tolerance * 2 {
                let (m, b) = slope_offset(x0 as f32, y0 as f32, x3 as f32, y3 as f32);
                let l1 = fma32(m, x1 as f32, b);
                let l2 = fma32(m, x2 as f32, b);
                if (upper && l1 < y1 as f32 && l2 < y2 as f32)
                    || (!upper && l1 > y1 as f32 && l2 > y2 as f32)
                {
                    pl.remove(index + 1);
                    pl.remove(index);
                    continue;
                }
            }
        }
        if (y0 - y1).abs() <= tolerance && (y1 - y2).abs() <= tolerance {
            let (m, b) = slope_offset(x0 as f32, y0 as f32, x2 as f32, y2 as f32);
            let l = fma32(m, x1 as f32, b);
            if (upper && l <= y1 as f32) || (!upper && l >= y1 as f32) {
                pl.remove(index);
                continue;
            }
        }
        if x1 != x0 && (y1 - y0).abs() < 4 && (x1 - x0).abs() <= tolerance {
            if upper {
                let y_min = y0.min(y1) as f32;
                let (m, b) = slope_offset(x0 as f32, y_min, x2 as f32, y2 as f32);
                if fma32(m, x1 as f32, b) <= y1 as f32 {
                    pl.y[(index - 1) as usize] = y0.min(y1) as f32;
                    pl.remove(index);
                    continue;
                }
            } else {
                let y_max = y0.max(y1) as f32;
                let (m, b) = slope_offset(x0 as f32, y_max, x2 as f32, y2 as f32);
                if fma32(m, x1 as f32, b) >= y1 as f32 {
                    pl.y[(index - 1) as usize] = y_max;
                    pl.remove(index);
                    continue;
                }
            }
        }
        index += 1;
    }
}

/// `AppendLinePolygon` (5.5.4; see module note)
fn append_line_polygon(ltr: &mut Pta, rtl: &mut Pta, ptss: &Pta, wd: WritingDirection) {
    if wd != WritingDirection::RightToLeft {
        if rtl.n() != 0 {
            ltr.join(rtl);
            *rtl = Pta::default();
        }
        ltr.join(ptss);
    } else {
        let mut d = ptss.clone();
        if rtl.n() != 0 {
            d.join(rtl);
        }
        *rtl = d;
    }
}

/// `AddBaselineToPTA`
fn add_baseline_to_pta(it: &ResultIter, level: Level, pts: &mut Pta) {
    let [x1, y1, x2, y2] = it.baseline(level).unwrap_or_default();
    pts.add(x1 as f32, y1 as f32);
    pts.add(x2 as f32, y2 as f32);
}

/// `SortBaseline`
fn sort_baseline(pts: &Pta) -> Pta {
    let mut s = pts.sort_by_x();
    let mut index = 0i64;
    loop {
        let (x0, y0) = s.get(index);
        let (x1, y1) = s.get(index + 1);
        if x0 >= x1 {
            if (index as usize) < s.n() {
                s.y[index as usize] = y0.min(y1);
            }
            s.remove(index + 1);
        } else {
            index += 1;
        }
        let n = s.n() as i64;
        if index >= n - 1 {
            break;
        }
    }
    s
}

/// `ClipAndSimplifyBaseline`
fn clip_and_simplify_baseline(bottom: &Pta, baseline: &Pta, wd: WritingDirection) -> Pta {
    let (x_min, y_min, x_max, _) = bottom.min_max();
    let n = baseline.n() as i64;
    let mut c = Pta::default();
    for p in 0..n {
        let (mut x0, mut y0) = baseline.get(p);
        if x0 < x_min {
            if p + 1 < n {
                let (x1, y1) = baseline.get(p + 1);
                if x1 < x_min {
                    continue;
                }
                let (m, b) = slope_offset(x0, y0, x1, y1);
                y0 = fma32(x_min, m, b) as i32 as f32;
                x0 = x_min;
            }
        } else if x0 > x_max && c.n() > 0 && p > 0 {
            let (x1, y1) = baseline.get(p - 1);
            let (m, b) = slope_offset(x1, y1, x0, y0);
            y0 = fma32(x_max, m, b) as i32 as f32;
            x0 = x_max;
            c.add(x0, y0);
            break;
        }
        c.add(x0, y0);
    }
    let ttb = wd == WritingDirection::TopToBottom;
    simplify_line_polygon(&mut c, 3, !ttb);
    simplify_line_polygon(&mut c, 3, !ttb);
    if c.n() < 2 {
        c = Pta::default();
        c.add(x_min, y_min);
        c.add(x_max, y_min);
    }
    c
}

fn wd_str(wd: WritingDirection) -> &'static str {
    match wd {
        WritingDirection::LeftToRight => "left-to-right",
        WritingDirection::RightToLeft => "right-to-left",
        WritingDirection::TopToBottom => "top-to-bottom",
    }
}

/// `std::hash<std::string>` (the platform's C++ standard library; see module note).
pub fn std_string_hash(s: &[u8]) -> u64 {
    if cfg!(all(target_os = "linux", not(target_env = "musl"))) || cfg!(target_env = "gnu") {
        libstdcxx_hash(s)
    } else {
        libcxx_hash(s)
    }
}

/// GNU libstdc++ `std::hash<std::string>` on 64-bit targets: Austin Appleby's public-domain
/// `MurmurHash64A` with seed `0xc70f6907`, bytes read as little-endian 64-bit words
/// (`docs/cxxsort-libstdcxx.md`, section 4).
pub fn libstdcxx_hash(s: &[u8]) -> u64 {
    const M: u64 = 0xc6a4_a793_5bd1_e995;
    const R: u32 = 47;
    const SEED: u64 = 0xc70f_6907;
    let mut h = SEED ^ (s.len() as u64).wrapping_mul(M);
    let (words, tail) = s.as_chunks::<8>();
    for w in words {
        let mut k = u64::from_le_bytes(*w);
        k = k.wrapping_mul(M);
        k ^= k >> R;
        k = k.wrapping_mul(M);
        h ^= k;
        h = h.wrapping_mul(M);
    }
    if !tail.is_empty() {
        for (i, &b) in tail.iter().enumerate() {
            h ^= (b as u64) << (8 * i);
        }
        h = h.wrapping_mul(M);
    }
    h ^= h >> R;
    h = h.wrapping_mul(M);
    h ^= h >> R;
    h
}

/// libc++ `__murmur2_or_cityhash<size_t, 64>` (CityHash64, ABI v1: `__a << 3` on 32-bit).
pub fn libcxx_hash(s: &[u8]) -> u64 {
    const K0: u64 = 0xc3a5c85c97cb3127;
    const K1: u64 = 0xb492b66fbe98f273;
    const K2: u64 = 0x9ae16a3b2f90404f;
    const K3: u64 = 0xc949d7c7509e6557;
    let ld = |o: usize| u64::from_le_bytes(s[o..o + 8].try_into().unwrap());
    let ld32 = |o: usize| u32::from_le_bytes(s[o..o + 4].try_into().unwrap());
    let rot = |v: u64, sh: u32| if sh == 0 { v } else { v.rotate_right(sh) };
    let shift_mix = |v: u64| v ^ (v >> 47);
    let h16 = |u: u64, v: u64| {
        const MUL: u64 = 0x9ddfea08eb382d69;
        let mut a = (u ^ v).wrapping_mul(MUL);
        a ^= a >> 47;
        let mut b = (v ^ a).wrapping_mul(MUL);
        b ^= b >> 47;
        b.wrapping_mul(MUL)
    };
    let weak = |w: u64, x: u64, y: u64, z: u64, mut a: u64, mut b: u64| {
        a = a.wrapping_add(w);
        b = rot(b.wrapping_add(a).wrapping_add(z), 21);
        let c = a;
        a = a.wrapping_add(x).wrapping_add(y);
        b = b.wrapping_add(rot(a, 44));
        (a.wrapping_add(z), b.wrapping_add(c))
    };
    let weak_s = |o: usize, a: u64, b: u64| weak(ld(o), ld(o + 8), ld(o + 16), ld(o + 24), a, b);
    let len = s.len();
    let l = len as u64;
    if len <= 16 {
        if len > 8 {
            let a = ld(0);
            let b = ld(len - 8);
            return h16(a, b.wrapping_add(l).rotate_right(len as u32)) ^ b;
        }
        if len >= 4 {
            let a = ld32(0);
            let b = ld32(len - 4);
            return h16(l.wrapping_add(a.wrapping_shl(3) as u64), b as u64);
        }
        if len > 0 {
            let (a, b, c) = (s[0] as u32, s[len >> 1] as u32, s[len - 1] as u32);
            let y = a.wrapping_add(b << 8);
            let z = (len as u32).wrapping_add(c << 2);
            return shift_mix((y as u64).wrapping_mul(K2) ^ (z as u64).wrapping_mul(K3))
                .wrapping_mul(K2);
        }
        return K2;
    }
    if len <= 32 {
        let a = ld(0).wrapping_mul(K1);
        let b = ld(8);
        let c = ld(len - 8).wrapping_mul(K2);
        let d = ld(len - 16).wrapping_mul(K0);
        return h16(
            rot(a.wrapping_sub(b), 43)
                .wrapping_add(rot(c, 30))
                .wrapping_add(d),
            a.wrapping_add(rot(b ^ K3, 20))
                .wrapping_sub(c)
                .wrapping_add(l),
        );
    }
    if len <= 64 {
        let mut z = ld(24);
        let mut a = ld(0).wrapping_add(l.wrapping_add(ld(len - 16)).wrapping_mul(K0));
        let mut b = rot(a.wrapping_add(z), 52);
        let mut c = rot(a, 37);
        a = a.wrapping_add(ld(8));
        c = c.wrapping_add(rot(a, 7));
        a = a.wrapping_add(ld(16));
        let vf = a.wrapping_add(z);
        let vs = b.wrapping_add(rot(a, 31)).wrapping_add(c);
        a = ld(16).wrapping_add(ld(len - 32));
        z = z.wrapping_add(ld(len - 8));
        b = rot(a.wrapping_add(z), 52);
        c = rot(a, 37);
        a = a.wrapping_add(ld(len - 24));
        c = c.wrapping_add(rot(a, 7));
        a = a.wrapping_add(ld(len - 16));
        let wf = a.wrapping_add(z);
        let ws = b.wrapping_add(rot(a, 31)).wrapping_add(c);
        let r = shift_mix(
            vf.wrapping_add(ws)
                .wrapping_mul(K2)
                .wrapping_add(wf.wrapping_add(vs).wrapping_mul(K0)),
        );
        return shift_mix(r.wrapping_mul(K0).wrapping_add(vs)).wrapping_mul(K2);
    }
    let mut x = ld(len - 40);
    let mut y = ld(len - 16).wrapping_add(ld(len - 56));
    let mut z = h16(ld(len - 48).wrapping_add(l), ld(len - 24));
    let mut v = weak_s(len - 64, l, z);
    let mut w = weak_s(len - 32, y.wrapping_add(K1), x);
    x = x.wrapping_mul(K1).wrapping_add(ld(0));
    let mut rem = (len - 1) & !63;
    let mut o = 0usize;
    loop {
        x = rot(
            x.wrapping_add(y).wrapping_add(v.0).wrapping_add(ld(o + 8)),
            37,
        )
        .wrapping_mul(K1);
        y = rot(y.wrapping_add(v.1).wrapping_add(ld(o + 48)), 42).wrapping_mul(K1);
        x ^= w.1;
        y = y.wrapping_add(v.0).wrapping_add(ld(o + 40));
        z = rot(z.wrapping_add(w.0), 33).wrapping_mul(K1);
        v = weak_s(o, v.1.wrapping_mul(K1), x.wrapping_add(w.0));
        w = weak_s(o + 32, z.wrapping_add(w.1), y.wrapping_add(ld(o + 16)));
        std::mem::swap(&mut z, &mut x);
        o += 64;
        rem -= 64;
        if rem == 0 {
            break;
        }
    }
    h16(
        h16(v.0, w.0)
            .wrapping_add(shift_mix(y).wrapping_mul(K1))
            .wrapping_add(z),
        h16(v.1, w.1).wrapping_add(x),
    )
}

/// UTC "%Y-%m-%dT%H:%M:%S" (gmtime + strftime).
pub(crate) fn utc_now_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, mo, d, h, mi, s) = civil(secs);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}")
}

/// Calendar date from Unix seconds (UTC).
pub(crate) fn civil(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + (m <= 2) as i64;
    (
        y,
        m,
        d,
        (rem / 3600) as u32,
        (rem % 3600 / 60) as u32,
        (rem % 60) as u32,
    )
}

/// `GetPAGEText(page_number)` (Tesseract does not use the page number).
pub fn page_xml_text(
    page: &Page,
    _page_number: i32,
    input_name: Option<&str>,
    opts: &RenderOptions,
) -> String {
    let (mut rcnt, mut lcnt, mut wcnt) = (0, 0, 0);
    let name = input_name.unwrap_or("");
    let (mut region_content, mut line_content, mut word_content) =
        (String::new(), String::new(), String::new());
    let (mut line_str, mut word_str, mut page_str) = (String::new(), String::new(), String::new());
    let mut orientation_block = Orientation::PageUp;
    let mut wd_block = WritingDirection::LeftToRight;
    let (mut block_top, mut block_bottom) = (Pta::default(), Pta::default());
    let (mut line_top_ltr, mut line_bottom_ltr) = (Pta::default(), Pta::default());
    let (mut line_top_rtl, mut line_bottom_rtl) = (Pta::default(), Pta::default());
    let (mut word_top, mut word_bottom, mut word_baseline) =
        (Pta::default(), Pta::default(), Pta::default());
    let mut line_baseline = Pta::default();
    let poly = opts.page_xml_polygon;
    let level = if opts.page_xml_level == 0 || opts.page_xml_level == 1 {
        opts.page_xml_level
    } else {
        0
    };
    let r = page.rect();
    let mut ro = String::new();
    // 5.5.4 (#4652): the name is `HOcrEscape`d here; the `ro` hash below is taken over the raw name
    let _ = writeln!(
        ro,
        "\t<Page imageFilename=\"{}\" imageWidth=\"{}\" imageHeight=\"{}\">",
        hocr_escape(name),
        r.width(),
        r.height()
    );
    let _ = write!(
        ro,
        "\t\t<ReadingOrder>\n\t\t\t<OrderedGroup id=\"ro{}\" caption=\"Regions reading order\">\n",
        std_string_hash(name.as_bytes())
    );
    let c4 = |v: f32| g(v as f64, 4);
    let mut it = ResultIter::new(page);
    it.set_preserve_interword_spaces(opts.preserve_interword_spaces);
    let mut block_conf = 0.0f32;
    let mut line_conf = 0.0f32;
    while !it.empty(Level::Block) {
        if it.empty(Level::Word) {
            it.next(Level::Word);
            continue;
        }
        let kind = it.block_kind();
        if kind.is_image() || kind.is_line() {
            let tag = if kind.is_image() {
                "GraphicRegion"
            } else {
                "SeparatorRegion"
            };
            let b = it.bounding_box(Level::Block).unwrap_or_default();
            let _ = write!(
                page_str,
                "\t\t<{tag} id=\"r{rcnt}\">\n\t\t\t<Coords points=\"{l},{t} {r},{t} {r},{b} {l},{b}\"/>\n\t\t</{tag}>\n",
                l = b.left,
                t = b.top,
                r = b.right,
                b = b.bottom
            );
            rcnt += 1;
            it.next(Level::Block);
            continue;
        }
        if it.is_at_beginning_of(Level::Block) {
            let _ = writeln!(
                ro,
                "\t\t\t\t<RegionRefIndexed index=\"{rcnt}\" regionRef=\"r{rcnt}\"/>"
            );
            let (o, wd, _, _) = it.orientation();
            orientation_block = o;
            wd_block = wd;
            block_conf = it.confidence(Level::Block) / 100.0;
            let _ = write!(
                page_str,
                "\t\t<TextRegion id=\"r{rcnt}\" custom=\"readingOrder {{index:{rcnt};}} "
            );
            if wd_block != WritingDirection::LeftToRight {
                let _ = write!(page_str, "readingDirection {{{};}} ", wd_str(wd_block));
            }
            let _ = writeln!(page_str, "orientation {{{};}}\">", orientation_block as i32);
            page_str.push_str("\t\t\t");
            if (!poly
                || (orientation_block != Orientation::PageUp
                    && orientation_block != Orientation::PageDown))
                && level == 0
            {
                let b = it.bounding_box(Level::Block).unwrap_or_default();
                let _ = writeln!(
                    page_str,
                    "<Coords points=\"{l},{t} {r},{t} {r},{b} {l},{b}\"/>",
                    l = b.left,
                    t = b.top,
                    r = b.right,
                    b = b.bottom
                );
            }
        }
        let mut wd = wd_block;
        if wd_block != WritingDirection::TopToBottom {
            match it.word_direction() {
                StrongDirection::LeftToRight => wd = WritingDirection::LeftToRight,
                StrongDirection::RightToLeft => wd = WritingDirection::RightToLeft,
                _ => {}
            }
        }
        let ttb = wd == WritingDirection::TopToBottom;
        let skewed =
            orientation_block != Orientation::PageUp && orientation_block != Orientation::PageDown;
        if it.is_at_beginning_of(Level::TextLine) {
            line_conf = it.confidence(Level::TextLine) / 100.0;
            let mut textline = it.utf8_text(Level::TextLine).unwrap_or_default();
            if textline.ends_with('\n') {
                textline.pop();
            }
            line_content.push_str(&hocr_escape(&textline));
            let _ = write!(line_str, "\t\t\t<TextLine id=\"r{rcnt}l{lcnt}\" ");
            if wd != WritingDirection::LeftToRight && wd != wd_block {
                let _ = write!(line_str, "readingDirection=\"{}\" ", wd_str(wd));
            }
            let _ = writeln!(line_str, "custom=\"readingOrder {{index:{lcnt};}}\">");
            if level == 0 && (!poly || skewed) {
                add_point_to_word_polygon(
                    &it,
                    Level::TextLine,
                    &mut line_top_ltr,
                    &mut line_bottom_ltr,
                    wd,
                );
                add_baseline_to_pta(&it, Level::TextLine, &mut line_baseline);
                if ttb {
                    line_baseline = line_baseline.transpose();
                }
            }
        }
        let last_word_in_line = it.is_at_final_element(Level::TextLine, Level::Word);
        let last_word_in_cblock = it.is_at_final_element(Level::Block, Level::Word);
        let word_conf = it.confidence(Level::Word) / 100.0;
        if level > 0 {
            let _ = writeln!(
                word_str,
                "\t\t\t\t<Word id=\"r{rcnt}l{lcnt}w{wcnt}\" readingDirection=\"{}\" custom=\"readingOrder {{index:{wcnt};}}\">",
                wd_str(wd)
            );
            if (!poly || skewed) || ttb {
                add_point_to_word_polygon(&it, Level::Word, &mut word_top, &mut word_bottom, wd);
            }
        }
        if poly && !skewed && ttb && level == 0 {
            add_point_to_word_polygon(&it, Level::Word, &mut word_top, &mut word_bottom, wd);
        }
        add_baseline_to_pta(&it, Level::Word, &mut word_baseline);
        loop {
            if let Some(gr) = it.utf8_text(Level::Symbol).filter(|g| !g.is_empty()) {
                word_content.push_str(&hocr_escape(&gr));
                if poly && !skewed && !ttb {
                    add_point_to_word_polygon(
                        &it,
                        Level::Symbol,
                        &mut word_top,
                        &mut word_bottom,
                        wd,
                    );
                }
            }
            it.next(Level::Symbol);
            if it.empty(Level::Block) || it.is_at_beginning_of(Level::Word) {
                break;
            }
        }
        if level > 0 || (poly && !skewed) {
            word_top = recalc_polygonline(&word_top, !ttb);
            word_bottom = recalc_polygonline(&word_bottom, ttb);
            append_line_polygon(&mut line_top_ltr, &mut line_top_rtl, &word_top, wd);
            append_line_polygon(&mut line_bottom_ltr, &mut line_bottom_rtl, &word_bottom, wd);
            word_bottom = word_bottom.reverse_int();
            let wb = word_bottom.clone();
            word_top.join(&wb);
        }
        if wd == WritingDirection::RightToLeft {
            word_baseline = word_baseline.reverse_int();
        }
        if level > 0 {
            word_str.push_str("\t\t\t\t\t");
            if ttb {
                word_top = word_top.transpose();
            }
            add_points(&word_top, &mut word_str, "Coords");
            word_str.push_str("\t\t\t\t\t");
            add_points(&word_baseline, &mut word_str, "Baseline");
            let _ = write!(
                word_str,
                "\t\t\t\t\t<TextEquiv index=\"1\" conf=\"{}\">\n\t\t\t\t\t\t<Unicode>{word_content}</Unicode>\n\t\t\t\t\t</TextEquiv>\n\t\t\t\t</Word>\n",
                c4(word_conf)
            );
        }
        if level > 0 || (poly && !skewed) {
            if ttb {
                word_baseline = word_baseline.transpose();
            }
            line_baseline.join(&word_baseline);
        }
        word_baseline = Pta::default();
        word_top = Pta::default();
        word_bottom = Pta::default();
        word_content.clear();
        wcnt += 1;
        if last_word_in_line {
            if line_top_rtl.n() != 0 {
                line_top_ltr.join(&line_top_rtl);
                line_top_rtl = Pta::default();
            }
            if line_bottom_rtl.n() != 0 {
                line_bottom_ltr.join(&line_bottom_rtl);
                line_bottom_rtl = Pta::default();
            }
            if (poly && !skewed) || level > 0 {
                line_top_ltr = recalc_polygonline(&line_top_ltr, !ttb);
                line_bottom_ltr = recalc_polygonline(&line_bottom_ltr, ttb);
                simplify_line_polygon(&mut line_top_ltr, 5, !ttb);
                simplify_line_polygon(&mut line_bottom_ltr, 5, ttb);
                line_baseline = sort_baseline(&line_baseline);
                line_baseline = clip_and_simplify_baseline(&line_bottom_ltr, &line_baseline, wd);
                update_block_points(
                    &mut block_top,
                    &mut block_bottom,
                    &line_top_ltr,
                    &line_bottom_ltr,
                    lcnt,
                    last_word_in_cblock,
                );
            }
            let lb = line_bottom_ltr.reverse_int();
            line_top_ltr.join(&lb);
            line_bottom_ltr = Pta::default();
            if level > 0 && !(poly && !skewed) {
                line_top_ltr = polygon_to_box(&line_top_ltr);
            }
            line_str.push_str("\t\t\t\t");
            if ttb {
                line_top_ltr = line_top_ltr.transpose();
            }
            add_points(&line_top_ltr, &mut line_str, "Coords");
            line_top_ltr = Pta::default();
            line_str.push_str("\t\t\t\t");
            if ttb {
                line_baseline = line_baseline.transpose();
            }
            add_points(&line_baseline, &mut line_str, "Baseline");
            line_baseline = Pta::default();
            line_str.push_str(&word_str);
            word_str.clear();
            let _ = write!(
                line_str,
                "\t\t\t\t<TextEquiv index=\"1\" conf=\"{}\">\n\t\t\t\t\t<Unicode>{line_content}</Unicode>\n\t\t\t\t</TextEquiv>\n\t\t\t</TextLine>\n",
                c4(line_conf)
            );
            region_content.push_str(&line_content);
            line_content.clear();
            if !last_word_in_cblock {
                region_content.push('\n');
            }
            lcnt += 1;
            wcnt = 0;
        }
        if last_word_in_cblock {
            if (poly && !skewed) || level > 0 {
                page_str.push_str("<Coords points=\"");
                let bb = block_bottom.reverse_int();
                block_top.join(&bb);
                if ttb {
                    block_top = block_top.transpose();
                }
                let (x1, y1, x2, y2) = block_top.min_max();
                let u = |v: f32| v as u32;
                let _ = writeln!(
                    page_str,
                    "{},{} {},{} {},{} {},{}\"/>",
                    u(x1),
                    u(y1),
                    u(x2),
                    u(y1),
                    u(x2),
                    u(y2),
                    u(x1),
                    u(y2)
                );
                block_top = Pta::default();
                block_bottom = Pta::default();
            }
            page_str.push_str(&line_str);
            line_str.clear();
            let _ = write!(
                page_str,
                "\t\t\t<TextEquiv index=\"1\" conf=\"{}\">\n\t\t\t\t<Unicode>{region_content}</Unicode>\n\t\t\t</TextEquiv>\n\t\t</TextRegion>\n",
                c4(block_conf)
            );
            region_content.clear();
            rcnt += 1;
            lcnt = 0;
        }
    }
    ro.push_str("\t\t\t</OrderedGroup>\n\t\t</ReadingOrder>\n");
    ro.push_str(&page_str);
    ro.push_str("\t</Page>\n");
    ro
}

/// `TessPAGERenderer` (.page.xml).
pub struct PageXmlRenderer<W: Write> {
    doc: Doc<W>,
    opts: RenderOptions,
    begin_document: bool,
}

impl<W: Write> PageXmlRenderer<W> {
    pub fn new(out: W, opts: RenderOptions) -> Self {
        PageXmlRenderer {
            doc: Doc::new(out),
            opts,
            begin_document: false,
        }
    }
    pub fn into_inner(self) -> W {
        self.doc.out
    }
}

impl<W: Write> Renderer for PageXmlRenderer<W> {
    fn begin_document(&mut self, title: &str) -> std::io::Result<()> {
        self.doc.title = title.into();
        self.doc.imagenum = -1;
        self.begin_document = true;
        Ok(())
    }
    fn add_page(&mut self, input: &PageInput) -> std::io::Result<()> {
        self.doc.imagenum += 1;
        if self.begin_document {
            let mut s = String::from(
                "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<PcGts xmlns=\"http://schema.primaresearch.org/PAGE/gts/pagecontent/2019-07-15\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:schemaLocation=\"http://schema.primaresearch.org/PAGE/gts/pagecontent/2019-07-15 http://schema.primaresearch.org/PAGE/gts/pagecontent/2019-07-15/pagecontent.xsd\">\n\t<Metadata",
            );
            let name = input.input_name.unwrap_or("");
            if ["http:", "https:", "ftp:", "ssh:"]
                .iter()
                .any(|p| name.starts_with(p))
            {
                let _ = write!(s, " externalRef=\"{}\" ", hocr_escape(name));
            }
            let ts = self
                .opts
                .timestamp
                .as_ref()
                .map(|t| t.page_xml.clone())
                .unwrap_or_else(utc_now_iso);
            let _ = write!(
                s,
                ">\n\t\t<Creator>Tesseract - {TESSERACT_VERSION}</Creator>\n\t\t<Created>{ts}</Created>\n\t\t<LastChange>{ts}</LastChange>\n\t</Metadata>\n"
            );
            self.doc.put(&s)?;
            self.begin_document = false;
        }
        let t = page_xml_text(input.page, self.doc.imagenum, input.input_name, &self.opts);
        self.doc.put(&t)
    }
    fn end_document(&mut self) -> std::io::Result<()> {
        self.doc.put("</PcGts>\n")?;
        self.doc.out.flush()
    }
}
