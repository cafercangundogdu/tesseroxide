// Derived from OpenJPEG 2.5.4 (https://github.com/uclouvain/openjpeg),
// BSD-2-Clause: src/lib/openjp2/dwt.c, src/lib/openjp2/mct.c
//   Copyright (c) 2002-2014, Universite catholique de Louvain (UCL), Belgium
//   Copyright (c) 2002-2014, Professor Benoit Macq
//   Copyright (c) 2001-2003, David Janssens
//   Copyright (c) 2002-2003, Yannick Verschueren
//   Copyright (c) 2003-2007, Francois-Olivier Devaux
//   Copyright (c) 2003-2014, Antonin Descampe
//   Copyright (c) 2005, Herve Drolon, FreeImage Team
//   Copyright (c) 2007, Jonathan Ballard <dzonatas@dzonux.net>
//   Copyright (c) 2007, Callum Lerwick <seg@haxxed.com>
//   Copyright (c) 2017, IntoPIX SA <support@intopix.com>
//   Copyright (c) 2008, 2011-2012, Centre National d'Etudes Spatiales (CNES), FR
//   Copyright (c) 2012, CS Systemes d'Information, France
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 6.

//! Inverse wavelet transforms (OpenJPEG 2.5.4 `dwt.c`, full tile path `opj_dwt_decode_tile` /
//! `opj_dwt_decode_tile_97`) and component transforms (`mct.c`).
//!
//! The 5/3 integer transform is bit-exact with the single-pass "fused" OpenJPEG loops (boundary
//! special cases included: the single-sample single-position `/2`). The 9/7 transform follows the
//! instruction order in Homebrew's `-ffast-math`-compiled arm64 library: `opj_v8dwt_decode_step2` does
//! every update with a single-rounding `fmadd` (`w[-1] = fma(l + w, c, w[-1])`), the boundary step is
//! `fma(l, 2c, w[-1])`; the scaling steps are plain multiplies. ICT (`opj_mct_decode_real`) is likewise an
//! `fmadd` chain. On x86-64 the SSE path's separate multiply/add order is used (see `FUSED`; verified on
//! this machine with an FMA-less source build), unless OpenJPEG was compiled for x86-64-v3 (see [`fused`]). Data is carried as f32 bits in an i32 buffer, as in C.

/// Are the multiply-add steps single-rounding (`fmadd`)? On arm64 OpenJPEG builds (Homebrew clang
/// `-ffast-math`, GCC default `-ffp-contract=fast`) fuse `a + b*c` into `fmadd`; on x86-64 the library
/// uses the SSE path (`_mm_mul_ps` + `_mm_add_ps`, baseline x86-64 without FMA): two separate roundings.
/// Bit-exact verification was done only with the macOS arm64 Homebrew library.
const FUSED: bool = cfg!(target_arch = "aarch64");

#[cfg(test)]
thread_local! {
    /// To verify the FMA-less (x86-64 SSE) path on this machine in tests
    pub(super) static FORCE_UNFUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// [`FUSED`], or on x86-64 an OpenJPEG built for x86-64-v3 ([`crate::act::X86Level::V3`], e.g. by Ubuntu 26.04's
/// amd64v3 GCC with the distribution flags): GCC then contracts the multiply-adds exactly like the arm64 build
/// (component dumps of all 347 files of ref/io/jp2 identical to the Homebrew arm64 ones).
#[inline(always)]
fn fused() -> bool {
    #[cfg(test)]
    if FORCE_UNFUSED.with(|f| f.get()) {
        return false;
    }
    FUSED || (cfg!(target_arch = "x86_64") && crate::act::x86_level() == crate::act::X86Level::V3)
}

/// `a * b + c` (as the library is compiled; the scalar reference steps of the tests)
#[cfg(test)]
#[inline(always)]
fn madd(a: f32, b: f32, c: f32) -> f32 {
    if fused() { a.mul_add(b, c) } else { a * b + c }
}

/// `opj_K`, `two_invK` (BUG_WEIRD_TWO_INVK), `-delta`, `-gamma`, `-beta`, `-alpha` (bit patterns from the library)
const K: u32 = 0x3f9d7658;
const TWO_INV_K: u32 = 0x3fd01800;
const NEG_DELTA: u32 = 0xbee31355;
const NEG_GAMMA: u32 = 0xbf620676;
const NEG_BETA: u32 = 0x3d5901ae;
const NEG_ALPHA: u32 = 0x3fcb0673;

/// Resolution level boundaries (x0, y0, x1, y1).
pub(super) type ResBox = (i32, i32, i32, i32);

#[inline(always)]
fn w_of(r: &ResBox) -> usize {
    (r.2 - r.0).max(0) as usize
}
#[inline(always)]
fn h_of(r: &ResBox) -> usize {
    (r.3 - r.1).max(0) as usize
}

// ------------------------------------------------------------------------------------------------ 5/3

/// Fused 5/3 inverse, left sample at even position (`opj_idwt53_h_cas0` / `opj_idwt3_v_cas0`).
/// `get(i)` is sample i of the input array (0..sn low, sn.. high), the result is written to `tmp`.
#[inline(always)]
fn idwt53_cas0(inp: &[i32], sn: usize, len: usize, tmp: &mut [i32]) {
    let ev = |j: usize| inp[j];
    let od = |j: usize| inp[sn + j];
    let mut s1n = ev(0);
    let mut d1n = od(0);
    let mut s0n = s1n.wrapping_sub(d1n.wrapping_add(1) >> 1);
    let mut i: isize = 0;
    let mut j = 1usize;
    while i < len as isize - 3 {
        let d1c = d1n;
        let s0c = s0n;
        s1n = ev(j);
        d1n = od(j);
        s0n = s1n.wrapping_sub(d1c.wrapping_add(d1n).wrapping_add(2) >> 2);
        tmp[i as usize] = s0c;
        tmp[i as usize + 1] = d1c.wrapping_add(s0c.wrapping_add(s0n) >> 1);
        i += 2;
        j += 1;
    }
    tmp[i as usize] = s0n;
    if len & 1 != 0 {
        tmp[len - 1] = ev((len - 1) / 2).wrapping_sub(d1n.wrapping_add(1) >> 1);
        tmp[len - 2] = d1n.wrapping_add(s0n.wrapping_add(tmp[len - 1]) >> 1);
    } else {
        tmp[len - 1] = d1n.wrapping_add(s0n);
    }
}

/// Fused 5/3 inverse, left sample at odd position (`opj_idwt53_h_cas1` / `opj_idwt3_v_cas1`); len > 2.
#[inline(always)]
fn idwt53_cas1(inp: &[i32], sn: usize, len: usize, tmp: &mut [i32]) {
    let ev = |j: usize| inp[sn + j];
    let od = |j: usize| inp[j];
    let mut s1 = ev(1);
    let mut dc = od(0).wrapping_sub(ev(0).wrapping_add(s1).wrapping_add(2) >> 2);
    tmp[0] = ev(0).wrapping_add(dc);
    let lim = len as isize - 2 - (len & 1 == 0) as isize;
    let mut i: isize = 1;
    let mut j = 1usize;
    while i < lim {
        let s2 = ev(j + 1);
        let dn = od(j).wrapping_sub(s1.wrapping_add(s2).wrapping_add(2) >> 2);
        tmp[i as usize] = dc;
        tmp[i as usize + 1] = s1.wrapping_add(dn.wrapping_add(dc) >> 1);
        dc = dn;
        s1 = s2;
        i += 2;
        j += 1;
    }
    tmp[i as usize] = dc;
    if len & 1 == 0 {
        let dn = od(len / 2 - 1).wrapping_sub(s1.wrapping_add(1) >> 1);
        tmp[len - 2] = s1.wrapping_add(dn.wrapping_add(dc) >> 1);
        tmp[len - 1] = dn;
    } else {
        tmp[len - 1] = s1.wrapping_add(dc);
    }
}

/// 5/3 inverse of one line/column (`opj_idwt53_h` / `opj_idwt53_v` single column).
#[inline(always)]
fn idwt53_1d(line: &mut [i32], sn: usize, dn: usize, cas: bool, tmp: &mut [i32]) {
    let len = sn + dn;
    if !cas {
        if len > 1 {
            idwt53_cas0(line, sn, len, tmp);
            line[..len].copy_from_slice(&tmp[..len]);
        }
    } else if len == 1 {
        line[0] /= 2;
    } else if len == 2 {
        let o1 = line[0].wrapping_sub(line[sn].wrapping_add(1) >> 1);
        let o0 = line[sn].wrapping_add(o1);
        line[0] = o0;
        line[1] = o1;
    } else if len > 2 {
        idwt53_cas1(line, sn, len, tmp);
        line[..len].copy_from_slice(&tmp[..len]);
    }
}

/// `opj_dwt_decode_tile`: `data` width is `w` (width of the highest decoded resolution).
#[cfg(test)]
pub(super) fn decode_53_scalar(data: &mut [i32], res: &[ResBox], numres: usize, w: usize) {
    if numres <= 1 || w == 0 {
        return;
    }
    let maxdim = res[1..numres]
        .iter()
        .map(|r| w_of(r).max(h_of(r)))
        .max()
        .unwrap_or(0);
    let mut tmp = vec![0i32; maxdim.max(1)];
    let mut col = vec![0i32; maxdim.max(1)];
    let mut rw = w_of(&res[0]);
    let mut rh = h_of(&res[0]);
    for r in &res[1..numres] {
        let (sn_h, sn_v) = (rw, rh);
        rw = w_of(r);
        rh = h_of(r);
        let dn_h = rw.saturating_sub(sn_h);
        let cas_h = r.0 & 1 != 0;
        for j in 0..rh {
            idwt53_1d(&mut data[j * w..j * w + rw], sn_h, dn_h, cas_h, &mut tmp);
        }
        let dn_v = rh.saturating_sub(sn_v);
        let cas_v = r.1 & 1 != 0;
        for x in 0..rw {
            for k in 0..rh {
                col[k] = data[k * w + x];
            }
            idwt53_1d(&mut col[..rh], sn_v, dn_v, cas_v, &mut tmp);
            for k in 0..rh {
                data[k * w + x] = col[k];
            }
        }
    }
}

// ------------------------------------------------------------------------------------------------ 9/7

#[inline(always)]
#[cfg(test)]
fn step1(wav: &mut [f32], base: usize, end: usize, c: f32) {
    for i in 0..end {
        wav[base + 2 * i] *= c;
    }
}

/// `opj_v8dwt_decode_step2` (start = 0; full tile path). If `m` is negative it wraps to u32 as in C.
#[inline(always)]
#[cfg(test)]
fn step2(wav: &mut [f32], l: usize, w: usize, end: usize, m: i64, c: f32) {
    let m = if m < 0 { u32::MAX as usize } else { m as usize };
    let imax = end.min(m);
    let mut fw = w;
    let mut fl = l;
    for _ in 0..imax {
        wav[fw - 1] = madd(wav[fl] + wav[fw], c, wav[fw - 1]);
        fl = fw;
        fw += 2;
    }
    if m < end {
        let c2 = c + c;
        wav[fw - 1] = madd(wav[fl], c2, wav[fw - 1]);
    }
}

/// `opj_v8dwt_decode` (single strip): `wav` is interleaved (length sn+dn, +1 spare).
#[cfg(test)]
fn v8dwt_decode(wav: &mut [f32], sn: usize, dn: usize, cas: bool) {
    let (a, b) = if !cas {
        if !(dn > 0 || sn > 1) {
            return;
        }
        (0usize, 1usize)
    } else {
        if !(sn > 0 || dn > 1) {
            return;
        }
        (1, 0)
    };
    let (sni, dni) = (sn as i64, dn as i64);
    step1(wav, a, sn, f32::from_bits(K));
    step1(wav, b, dn, f32::from_bits(TWO_INV_K));
    step2(
        wav,
        b,
        a + 1,
        sn,
        sni.min(dni - a as i64),
        f32::from_bits(NEG_DELTA),
    );
    step2(
        wav,
        a,
        b + 1,
        dn,
        dni.min(sni - b as i64),
        f32::from_bits(NEG_GAMMA),
    );
    step2(
        wav,
        b,
        a + 1,
        sn,
        sni.min(dni - a as i64),
        f32::from_bits(NEG_BETA),
    );
    step2(
        wav,
        a,
        b + 1,
        dn,
        dni.min(sni - b as i64),
        f32::from_bits(NEG_ALPHA),
    );
}

/// `opj_dwt_decode_tile_97`: `data` holds f32 bits.
#[cfg(test)]
pub(super) fn decode_97_scalar(data: &mut [i32], res: &[ResBox], numres: usize, w: usize) {
    if numres <= 1 {
        return;
    }
    let maxdim = res[1..numres]
        .iter()
        .map(|r| w_of(r).max(h_of(r)))
        .max()
        .unwrap_or(0);
    // OpenJPEG may write to the end of the array (2*i + 1 indices); +2 spare
    let mut wav = vec![0f32; maxdim + 2];
    let mut rw = w_of(&res[0]);
    let mut rh = h_of(&res[0]);
    for r in &res[1..numres] {
        let (sn_h, sn_v) = (rw, rh);
        rw = w_of(r);
        rh = h_of(r);
        let dn_h = rw.saturating_sub(sn_h);
        let cas_h = r.0 & 1 != 0;
        for j in 0..rh {
            let row = &mut data[j * w..j * w + rw];
            let (lo, hi) = if cas_h { (1, 0) } else { (0, 1) };
            for i in 0..sn_h {
                wav[lo + 2 * i] = f32::from_bits(row[i] as u32);
            }
            for i in 0..dn_h {
                wav[hi + 2 * i] = f32::from_bits(row[sn_h + i] as u32);
            }
            v8dwt_decode(&mut wav, sn_h, dn_h, cas_h);
            for (k, v) in row.iter_mut().enumerate() {
                *v = wav[k].to_bits() as i32;
            }
        }
        let dn_v = rh.saturating_sub(sn_v);
        let cas_v = r.1 & 1 != 0;
        let (lo, hi) = if cas_v { (1, 0) } else { (0, 1) };
        for x in 0..rw {
            for i in 0..sn_v {
                wav[lo + 2 * i] = f32::from_bits(data[i * w + x] as u32);
            }
            for i in 0..dn_v {
                wav[hi + 2 * i] = f32::from_bits(data[(sn_v + i) * w + x] as u32);
            }
            v8dwt_decode(&mut wav, sn_v, dn_v, cas_v);
            for k in 0..rh {
                data[k * w + x] = wav[k].to_bits() as i32;
            }
        }
    }
}

// ------------------------------------------------------------------------------------ strip (SIMD) path
//
// OpenJPEG's `opj_v8dwt_*` / `PARALLEL_COLS_53` approach: independent `L` lines (horizontal pass) or `L`
// columns (vertical pass) are transformed at once. Each strip follows the *identical* operation
// order of the scalar loops above (wrapping add/arithmetic shift for integers, the same `madd` fusion
// for 9/7), so the results are bit-exact with the scalar version; fixed-length loops over the strip
// arrays lower to NEON (2×4) / SSE2 (2×4) / AVX2 (1×8, selected at runtime) vectors in the compiler.
// In the vertical pass `L` columns are contiguous in memory, so the old column-by-column gather/scatter goes away.

const L: usize = 8;
type Li = [i32; L];
type Lf = [f32; L];

#[inline(always)]
fn vadd(a: Li, b: Li) -> Li {
    std::array::from_fn(|i| a[i].wrapping_add(b[i]))
}
#[inline(always)]
fn vsub(a: Li, b: Li) -> Li {
    std::array::from_fn(|i| a[i].wrapping_sub(b[i]))
}
#[inline(always)]
fn vaddc(a: Li, c: i32) -> Li {
    std::array::from_fn(|i| a[i].wrapping_add(c))
}
#[inline(always)]
fn vsar<const K: u32>(a: Li) -> Li {
    std::array::from_fn(|i| a[i] >> K)
}

/// Strip version of [`idwt53_cas0`]
#[inline(always)]
fn idwt53_cas0_v(inp: &[Li], sn: usize, len: usize, tmp: &mut [Li]) {
    idwt53_cas0_g(|i| inp[i], sn, len, tmp)
}

/// [`idwt53_cas0_v`] reading its input through `inp` (a strip buffer or the tile rows directly)
#[inline(always)]
fn idwt53_cas0_g(inp: impl Fn(usize) -> Li, sn: usize, len: usize, tmp: &mut [Li]) {
    let mut s1n = inp(0);
    let mut d1n = inp(sn);
    let mut s0n = vsub(s1n, vsar::<1>(vaddc(d1n, 1)));
    let mut i = 0usize;
    let mut j = 1usize;
    while i + 3 < len {
        let d1c = d1n;
        let s0c = s0n;
        s1n = inp(j);
        d1n = inp(sn + j);
        s0n = vsub(s1n, vsar::<2>(vaddc(vadd(d1c, d1n), 2)));
        tmp[i] = s0c;
        tmp[i + 1] = vadd(d1c, vsar::<1>(vadd(s0c, s0n)));
        i += 2;
        j += 1;
    }
    tmp[i] = s0n;
    if len & 1 != 0 {
        tmp[len - 1] = vsub(inp((len - 1) / 2), vsar::<1>(vaddc(d1n, 1)));
        tmp[len - 2] = vadd(d1n, vsar::<1>(vadd(s0n, tmp[len - 1])));
    } else {
        tmp[len - 1] = vadd(d1n, s0n);
    }
}

/// Strip version of [`idwt53_cas1`] (len > 2)
#[inline(always)]
fn idwt53_cas1_v(inp: &[Li], sn: usize, len: usize, tmp: &mut [Li]) {
    idwt53_cas1_g(|i| inp[i], sn, len, tmp)
}

/// [`idwt53_cas1_v`] reading its input through `inp`
#[inline(always)]
fn idwt53_cas1_g(inp: impl Fn(usize) -> Li, sn: usize, len: usize, tmp: &mut [Li]) {
    let ev = |j: usize| inp(sn + j);
    let od = |j: usize| inp(j);
    let mut s1 = ev(1);
    let mut dc = vsub(od(0), vsar::<2>(vaddc(vadd(ev(0), s1), 2)));
    tmp[0] = vadd(ev(0), dc);
    let lim = len as isize - 2 - (len & 1 == 0) as isize;
    let mut i: isize = 1;
    let mut j = 1usize;
    while i < lim {
        let s2 = ev(j + 1);
        let dn = vsub(od(j), vsar::<2>(vaddc(vadd(s1, s2), 2)));
        tmp[i as usize] = dc;
        tmp[i as usize + 1] = vadd(s1, vsar::<1>(vadd(dn, dc)));
        dc = dn;
        s1 = s2;
        i += 2;
        j += 1;
    }
    tmp[i as usize] = dc;
    if len & 1 == 0 {
        let dn = vsub(od(len / 2 - 1), vsar::<1>(vaddc(s1, 1)));
        tmp[len - 2] = vadd(s1, vsar::<1>(vadd(dn, dc)));
        tmp[len - 1] = dn;
    } else {
        tmp[len - 1] = vadd(s1, dc);
    }
}

/// Strip version of [`idwt53_1d`]. Returns `true` when the result is in `tmp[..len]` (the interleaving
/// passes), `false` when it is in `line` (the short cases) — the caller copies out of whichever holds it.
#[inline(always)]
fn idwt53_1d_v(line: &mut [Li], sn: usize, dn: usize, cas: bool, tmp: &mut [Li]) -> bool {
    let len = sn + dn;
    if !cas {
        if len > 1 {
            idwt53_cas0_v(line, sn, len, tmp);
            return true;
        }
    } else if len == 1 {
        // the `/ 2` from C (truncation toward zero; not a shift)
        line[0] = std::array::from_fn(|i| line[0][i] / 2);
    } else if len == 2 {
        let o1 = vsub(line[0], vsar::<1>(vaddc(line[sn], 1)));
        let o0 = vadd(line[sn], o1);
        line[0] = o0;
        line[1] = o1;
    } else if len > 2 {
        idwt53_cas1_v(line, sn, len, tmp);
        return true;
    }
    false
}

/// Gathers the first `n` samples of `L` lines (`j0..j0+nv`) into the strip array: sample `i` -> `buf[pos(i)]`.
/// Invalid strips (`nv < L`) repeat the last valid line (computed, not written back).
#[inline(always)]
fn gather_rows<T: Copy>(
    data: &[i32],
    w: usize,
    j0: usize,
    nv: usize,
    n: usize,
    buf: &mut [[T; L]],
    pos: impl Fn(usize) -> usize,
    f: impl Fn(i32) -> T,
) {
    let rows: [&[i32]; L] = std::array::from_fn(|l| {
        let j = j0 + l.min(nv - 1);
        &data[j * w..j * w + n]
    });
    for i in 0..n {
        buf[pos(i)] = std::array::from_fn(|l| f(rows[l][i]));
    }
}

/// Inverse of [`gather_rows`]: `buf[k]` -> sample `k` of the lines (`k < buf.len()`).
#[inline(always)]
fn scatter_rows<T: Copy>(
    data: &mut [i32],
    w: usize,
    j0: usize,
    nv: usize,
    buf: &[[T; L]],
    g: impl Fn(T) -> i32,
) {
    let n = buf.len();
    for l in 0..nv {
        let row = &mut data[(j0 + l) * w..(j0 + l) * w + n];
        for (d, v) in row.iter_mut().zip(buf) {
            *d = g(v[l]);
        }
    }
}

/// Gathers `L` contiguous columns (`x0..x0+nv`) over `n` lines: line `k` -> `buf[pos(k)]`.
#[inline(always)]
fn gather_cols<T: Copy>(
    data: &[i32],
    w: usize,
    x0: usize,
    nv: usize,
    n: usize,
    buf: &mut [[T; L]],
    pos: impl Fn(usize) -> usize,
    f: impl Fn(i32) -> T,
) {
    for k in 0..n {
        let row = &data[k * w + x0..k * w + x0 + nv];
        buf[pos(k)] = if nv == L {
            let r: &[i32; L] = row.try_into().expect("L columns");
            r.map(&f)
        } else {
            std::array::from_fn(|l| f(row[l.min(nv - 1)]))
        };
    }
}

#[inline(always)]
fn scatter_cols<T: Copy>(
    data: &mut [i32],
    w: usize,
    x0: usize,
    nv: usize,
    buf: &[[T; L]],
    g: impl Fn(T) -> i32,
) {
    for (k, b) in buf.iter().enumerate() {
        for (d, &v) in data[k * w + x0..k * w + x0 + nv].iter_mut().zip(b) {
            *d = g(v);
        }
    }
}

/// `opj_dwt_decode_tile`: `data` width is `w` (width of the highest decoded resolution).
pub(super) fn decode_53(data: &mut [i32], res: &[ResBox], numres: usize, w: usize) {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 verified at runtime
        return unsafe { decode_53_avx2(data, res, numres, w) };
    }
    decode_53_impl(data, res, numres, w)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn decode_53_avx2(data: &mut [i32], res: &[ResBox], numres: usize, w: usize) {
    decode_53_impl(data, res, numres, w)
}

#[inline(always)]
fn decode_53_impl(data: &mut [i32], res: &[ResBox], numres: usize, w: usize) {
    if numres <= 1 || w == 0 {
        return;
    }
    let maxdim = res[1..numres]
        .iter()
        .map(|r| w_of(r).max(h_of(r)))
        .max()
        .unwrap_or(0)
        .max(1);
    let mut buf = vec![[0i32; L]; maxdim];
    let mut tmp = vec![[0i32; L]; maxdim];
    let mut buf2 = vec![[0i32; L]; maxdim];
    let mut tmp1 = vec![0i32; maxdim];
    let mut tmp2 = vec![[0i32; L]; maxdim];
    let mut rw = w_of(&res[0]);
    let mut rh = h_of(&res[0]);
    for r in &res[1..numres] {
        let (sn_h, sn_v) = (rw, rh);
        rw = w_of(r);
        rh = h_of(r);
        let dn_h = rw.saturating_sub(sn_h);
        let cas_h = r.0 & 1 != 0;
        // horizontal: row by row in place (OpenJPEG `opj_idwt53_h`; contiguous, no transposition)
        for row in data.chunks_mut(w).take(rh) {
            idwt53_1d(&mut row[..rw], sn_h, dn_h, cas_h, &mut tmp1);
        }
        // vertical: two strips (2·L columns = whole cache lines) per pass over the rows
        let dn_v = rh.saturating_sub(sn_v);
        let cas_v = r.1 & 1 != 0;
        let len_v = sn_v + dn_v;
        for x0 in (0..rw).step_by(2 * L) {
            let nv = L.min(rw - x0);
            let nv2 = (rw - x0).saturating_sub(L).min(L);
            // full strips of the interleaving cases: the lifting reads the tile rows directly (no gather pass)
            let direct = (!cas_v && len_v > 1) || (cas_v && len_v > 2);
            if direct && nv2 == L && len_v == rh {
                for xs in [x0, x0 + L] {
                    {
                        let d: &[i32] = data;
                        let ld = |i: usize| -> Li {
                            d[i * w + xs..i * w + xs + L].try_into().expect("L columns")
                        };
                        if cas_v {
                            idwt53_cas1_g(ld, sn_v, len_v, &mut tmp)
                        } else {
                            idwt53_cas0_g(ld, sn_v, len_v, &mut tmp)
                        }
                    }
                    scatter_cols(data, w, xs, L, &tmp[..rh], |v| v);
                }
                continue;
            }
            gather_cols(data, w, x0, nv, rh, &mut buf, |i| i, |v| v);
            if nv2 > 0 {
                gather_cols(data, w, x0 + L, nv2, rh, &mut buf2, |i| i, |v| v);
            }
            let out = if idwt53_1d_v(&mut buf[..rh], sn_v, dn_v, cas_v, &mut tmp) {
                &tmp[..rh]
            } else {
                &buf[..rh]
            };
            scatter_cols(data, w, x0, nv, out, |v| v);
            if nv2 > 0 {
                let out2 = if idwt53_1d_v(&mut buf2[..rh], sn_v, dn_v, cas_v, &mut tmp2) {
                    &tmp2[..rh]
                } else {
                    &buf2[..rh]
                };
                scatter_cols(data, w, x0 + L, nv2, out2, |v| v);
            }
        }
    }
}

/// Strip version of [`step1`]
#[inline(always)]
fn step1_v(wav: &mut [Lf], base: usize, end: usize, c: f32) {
    for i in 0..end {
        let v = &mut wav[base + 2 * i];
        *v = std::array::from_fn(|k| v[k] * c);
    }
}

#[inline(always)]
fn madd_v<const F: bool>(a: Lf, b: f32, c: Lf) -> Lf {
    std::array::from_fn(|k| {
        if F {
            a[k].mul_add(b, c[k])
        } else {
            a[k] * b + c[k]
        }
    })
}

/// Strip version of [`step2`]
#[inline(always)]
fn step2_v<const F: bool>(wav: &mut [Lf], l: usize, w: usize, end: usize, m: i64, c: f32) {
    let m = if m < 0 { u32::MAX as usize } else { m as usize };
    let imax = end.min(m);
    let mut fw = w;
    let mut fl = l;
    for _ in 0..imax {
        let (a, b) = (wav[fl], wav[fw]);
        wav[fw - 1] = madd_v::<F>(std::array::from_fn(|k| a[k] + b[k]), c, wav[fw - 1]);
        fl = fw;
        fw += 2;
    }
    if m < end {
        let c2 = c + c;
        wav[fw - 1] = madd_v::<F>(wav[fl], c2, wav[fw - 1]);
    }
}

/// Strip version of [`v8dwt_decode`]
#[inline(always)]
fn v8dwt_decode_v<const F: bool>(wav: &mut [Lf], sn: usize, dn: usize, cas: bool) {
    let (a, b) = if !cas {
        if !(dn > 0 || sn > 1) {
            return;
        }
        (0usize, 1usize)
    } else {
        if !(sn > 0 || dn > 1) {
            return;
        }
        (1, 0)
    };
    let (sni, dni) = (sn as i64, dn as i64);
    step1_v(wav, a, sn, f32::from_bits(K));
    step1_v(wav, b, dn, f32::from_bits(TWO_INV_K));
    step2_v::<F>(
        wav,
        b,
        a + 1,
        sn,
        sni.min(dni - a as i64),
        f32::from_bits(NEG_DELTA),
    );
    step2_v::<F>(
        wav,
        a,
        b + 1,
        dn,
        dni.min(sni - b as i64),
        f32::from_bits(NEG_GAMMA),
    );
    step2_v::<F>(
        wav,
        b,
        a + 1,
        sn,
        sni.min(dni - a as i64),
        f32::from_bits(NEG_BETA),
    );
    step2_v::<F>(
        wav,
        a,
        b + 1,
        dn,
        dni.min(sni - b as i64),
        f32::from_bits(NEG_ALPHA),
    );
}

/// Multiply-add fusion (read on the calling thread; the `FORCE_UNFUSED` in tests is
/// thread-local, if it is to be resolved on another thread the value is passed from here).
pub(super) fn fused_mode() -> bool {
    fused()
}

/// `opj_dwt_decode_tile_97`: `data` holds f32 bits.
#[cfg(test)]
pub(super) fn decode_97(data: &mut [i32], res: &[ResBox], numres: usize, w: usize) {
    decode_97_mode(data, res, numres, w, fused())
}

/// [`decode_97`] with the fusion mode given explicitly (`fused_mode()`).
pub(super) fn decode_97_mode(
    data: &mut [i32],
    res: &[ResBox],
    numres: usize,
    w: usize,
    fused: bool,
) {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 verified at runtime. (The unfused path writes `a*b + c`; Rust does not
        // spontaneously contract multiply-add into FMA, so two roundings are kept on AVX2/FMA targets too.)
        return unsafe {
            if !fused {
                decode_97_avx2::<false>(data, res, numres, w)
            } else if is_x86_feature_detected!("fma") {
                decode_97_avx2_fma(data, res, numres, w)
            } else {
                decode_97_avx2::<true>(data, res, numres, w)
            }
        };
    }
    if fused {
        decode_97_impl::<true>(data, res, numres, w)
    } else {
        decode_97_impl::<false>(data, res, numres, w)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn decode_97_avx2<const F: bool>(data: &mut [i32], res: &[ResBox], numres: usize, w: usize) {
    decode_97_impl::<F>(data, res, numres, w)
}

/// The fused (x86-64-v3 reference) instance with hardware FMA.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn decode_97_avx2_fma(data: &mut [i32], res: &[ResBox], numres: usize, w: usize) {
    decode_97_impl::<true>(data, res, numres, w)
}

#[inline(always)]
fn decode_97_impl<const F: bool>(data: &mut [i32], res: &[ResBox], numres: usize, w: usize) {
    if numres <= 1 {
        return;
    }
    let maxdim = res[1..numres]
        .iter()
        .map(|r| w_of(r).max(h_of(r)))
        .max()
        .unwrap_or(0);
    // OpenJPEG may write to the end of the array (2*i + 1 indices); +2 spare
    let mut wav = vec![[0f32; L]; maxdim + 2];
    let mut rw = w_of(&res[0]);
    let mut rh = h_of(&res[0]);
    let fb = |v: i32| f32::from_bits(v as u32);
    let tb = |f: f32| f.to_bits() as i32;
    for r in &res[1..numres] {
        let (sn_h, sn_v) = (rw, rh);
        rw = w_of(r);
        rh = h_of(r);
        let dn_h = rw.saturating_sub(sn_h);
        let cas_h = r.0 & 1 != 0;
        let (lo, hi) = if cas_h { (1, 0) } else { (0, 1) };
        // horizontal: low samples interleaved to even, high to odd positions (reversed for cas)
        let pos_h = |i: usize| {
            if i < sn_h {
                lo + 2 * i
            } else {
                hi + 2 * (i - sn_h)
            }
        };
        for j0 in (0..rh).step_by(L) {
            let nv = L.min(rh - j0);
            gather_rows(data, w, j0, nv, sn_h + dn_h, &mut wav, pos_h, fb);
            v8dwt_decode_v::<F>(&mut wav, sn_h, dn_h, cas_h);
            scatter_rows(data, w, j0, nv, &wav[..rw], tb);
        }
        let dn_v = rh.saturating_sub(sn_v);
        let cas_v = r.1 & 1 != 0;
        let (lo, hi) = if cas_v { (1, 0) } else { (0, 1) };
        let pos_v = |i: usize| {
            if i < sn_v {
                lo + 2 * i
            } else {
                hi + 2 * (i - sn_v)
            }
        };
        for x0 in (0..rw).step_by(L) {
            let nv = L.min(rw - x0);
            gather_cols(data, w, x0, nv, sn_v + dn_v, &mut wav, pos_v, fb);
            v8dwt_decode_v::<F>(&mut wav, sn_v, dn_v, cas_v);
            scatter_cols(data, w, x0, nv, &wav[..rh], tb);
        }
    }
}

// ------------------------------------------------------------------------------------------------ MCT

/// `opj_mct_decode` (RCT, integer)
pub(super) fn rct(c0: &mut [i32], c1: &mut [i32], c2: &mut [i32]) {
    for ((y, u), v) in c0.iter_mut().zip(c1.iter_mut()).zip(c2.iter_mut()) {
        let g = y.wrapping_sub(u.wrapping_add(*v) >> 2);
        let r = v.wrapping_add(g);
        let b = u.wrapping_add(g);
        *y = r;
        *u = g;
        *v = b;
    }
}

/// `opj_mct_decode_real` (ICT; with the `fmadd` order of the Homebrew arm64 build)
pub(super) fn ict(c0: &mut [i32], c1: &mut [i32], c2: &mut [i32]) {
    if fused() {
        ict_n::<true>(c0, c1, c2)
    } else {
        ict_n::<false>(c0, c1, c2)
    }
}

#[inline(always)]
fn ict_n<const F: bool>(c0: &mut [i32], c1: &mut [i32], c2: &mut [i32]) {
    let madd = |a: f32, b: f32, c: f32| if F { a.mul_add(b, c) } else { a * b + c };
    let k_r = f32::from_bits(0x3fb374bc); // 1.402
    let k_gu = f32::from_bits(0xbeb031cf); // -0.34413
    let k_gv = f32::from_bits(0xbf36d1e1); // -0.71414
    let k_b = f32::from_bits(0x3fe2d0e5); // 1.772
    for ((a, b), c) in c0.iter_mut().zip(c1.iter_mut()).zip(c2.iter_mut()) {
        let y = f32::from_bits(*a as u32);
        let u = f32::from_bits(*b as u32);
        let v = f32::from_bits(*c as u32);
        let r = madd(v, k_r, y);
        let g = madd(v, k_gv, madd(u, k_gu, y));
        let bb = madd(u, k_b, y);
        *a = r.to_bits() as i32;
        *b = g.to_bits() as i32;
        *c = bb.to_bits() as i32;
    }
}

#[cfg(test)]
mod lane_tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    /// Random tile box + resolution levels (ceiling division like `opj_tcd`)
    fn boxes(rng: &mut Rng) -> (Vec<ResBox>, usize, usize, usize) {
        let numres = 1 + rng.below(7) as usize;
        let (x0, y0) = (rng.below(40) as i32, rng.below(40) as i32);
        // small sizes (lines/columns of length 1, 2, 3) frequent
        let (tw, th) = if rng.below(3) == 0 {
            (1 + rng.below(5) as i32, 1 + rng.below(5) as i32)
        } else {
            (1 + rng.below(90) as i32, 1 + rng.below(70) as i32)
        };
        let cd = |a: i32, s: u32| (a + (1 << s) - 1) >> s;
        let res: Vec<ResBox> = (0..numres)
            .map(|k| {
                let s = (numres - 1 - k) as u32;
                (cd(x0, s), cd(y0, s), cd(x0 + tw, s), cd(y0 + th, s))
            })
            .collect();
        let top = res[numres - 1];
        let (w, h) = (w_of(&top), h_of(&top));
        (res, numres, w, h)
    }

    #[test]
    fn dwt53_striped_matches_scalar() {
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        for it in 0..3000 {
            let (res, numres, w, h) = boxes(&mut rng);
            let big = it % 5 == 0; // overflow/wrap boundaries
            let orig: Vec<i32> = (0..w * h)
                .map(|_| {
                    if big {
                        rng.next() as i32
                    } else {
                        rng.below(4096) as i32 - 2048
                    }
                })
                .collect();
            let (mut a, mut b) = (orig.clone(), orig.clone());
            decode_53(&mut a, &res, numres, w);
            decode_53_scalar(&mut b, &res, numres, w);
            assert_eq!(a, b, "it={it} res={res:?}");
        }
    }

    #[test]
    fn dwt97_striped_matches_scalar() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        for unfused in [false, true] {
            FORCE_UNFUSED.with(|f| f.set(unfused));
            for it in 0..2000 {
                let (res, numres, w, h) = boxes(&mut rng);
                let orig: Vec<i32> = (0..w * h)
                    .map(|_| {
                        let v = (rng.below(1 << 20) as f32 - (1 << 19) as f32) / 64.0;
                        v.to_bits() as i32
                    })
                    .collect();
                let (mut a, mut b) = (orig.clone(), orig.clone());
                decode_97(&mut a, &res, numres, w);
                decode_97_scalar(&mut b, &res, numres, w);
                assert_eq!(a, b, "unfused={unfused} it={it} res={res:?}");
            }
            FORCE_UNFUSED.with(|f| f.set(false));
        }
    }
}
