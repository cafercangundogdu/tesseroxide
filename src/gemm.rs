// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/arch/intsimdmatrix.cpp, src/arch/simddetect.cpp,
// src/arch/dotproductsse.cpp, src/arch/dotproductavx.cpp, src/arch/dotproductfma.cpp,
// src/arch/dotproductavx512.cpp
//   (C) Copyright 2017, Google Inc.
//   (C) Copyright 2014, Google Inc.
//   (C) Copyright 2015, Google Inc.
//   (C) Copyright 2022
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! int8 x int8 -> int32 matrix multiplication. The results are EXACT (no overflow/saturation), so they are
//! bit-exact with Tesseract's IntSimdMatrix GEMV regardless of the addition order.
//!
//! Kernels:
//!  * VNNI (AVX512-VNNI, zmm): vpdpbusd(u8, i8). Input u = x + 128 (x ∈ `[-127,127]` -> `[1,255]`);
//!    sum(u*w) = sum(x*w) + 128*sum(w) -> the row sum is subtracted in advance. 64 MAC in one instruction.
//!  * AVX-VNNI (VEX, ymm; Alder Lake and later, without AVX-512): same math, 8-row ymm.
//!  * AVX2: widened to i16, k-pair interleave + vpmaddwd.
//!  * aarch64 (gemm_neon.rs): i8mm `smmla`, dotprod `sdot`, plain NEON `smull+sadalp`.
//!  * Scalar: k-pair layout, weights read sequentially (the compiler vectorizes).
//!
//! f32 (tessdata_best): the addition order of the `DotProduct` variant Tesseract selects for the CPU (NEON, AVX,
//! AVX512F, FMA, SSE, Generic) is imitated bit-exact ([`DotKind`], [`gemm_f32`]).
use std::sync::OnceLock;

use crate::act::{Site, mul_add_at};

#[cfg(target_arch = "aarch64")]
use crate::gemm_neon;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Isa {
    Scalar,
    /// x86_64 AVX2
    Avx2,
    /// x86_64 AVX512F+BW+VNNI
    Vnni512,
    /// x86_64 AVX2 + AVX-VNNI (VEX-encoded vpdpbusd, ymm)
    AvxVnni,
    /// aarch64 base NEON (ARMv8.0)
    Neon,
    /// aarch64 NEON + dotprod (sdot)
    NeonDot,
    /// aarch64 NEON + dotprod + i8mm (smmla)
    I8mm,
}

impl Isa {
    /// Can it run safely on this CPU?
    pub fn available(self) -> bool {
        match self {
            Isa::Scalar => true,
            #[cfg(target_arch = "x86_64")]
            Isa::Avx2 => is_x86_feature_detected!("avx2"),
            #[cfg(target_arch = "x86_64")]
            Isa::Vnni512 => {
                is_x86_feature_detected!("avx2")
                    && is_x86_feature_detected!("avx512f")
                    && is_x86_feature_detected!("avx512bw")
                    && is_x86_feature_detected!("avx512vnni")
            }
            #[cfg(target_arch = "x86_64")]
            Isa::AvxVnni => is_x86_feature_detected!("avx2") && is_x86_feature_detected!("avxvnni"),
            #[cfg(target_arch = "aarch64")]
            Isa::Neon => std::arch::is_aarch64_feature_detected!("neon"),
            #[cfg(target_arch = "aarch64")]
            Isa::NeonDot => {
                Isa::Neon.available() && std::arch::is_aarch64_feature_detected!("dotprod")
            }
            #[cfg(target_arch = "aarch64")]
            Isa::I8mm => {
                Isa::NeonDot.available() && std::arch::is_aarch64_feature_detected!("i8mm")
            }
            #[allow(unreachable_patterns)]
            _ => false,
        }
    }

    /// The best kernel the CPU supports.
    /// On Apple M series smmla is not faster than sdot (M2 Pro measurement: GEMM 180 vs 207 GMAC/s, GEMV
    /// 77 vs 78-139) -> NeonDot is preferred there. On cores like Neoverse N2/V1/V2 smmla
    /// does twice the MAC per cycle -> I8mm comes first.
    pub fn detect() -> Isa {
        const ORDER: [Isa; 6] = if cfg!(target_vendor = "apple") {
            [
                Isa::Vnni512,
                Isa::AvxVnni,
                Isa::Avx2,
                Isa::NeonDot,
                Isa::I8mm,
                Isa::Neon,
            ]
        } else {
            [
                Isa::Vnni512,
                Isa::AvxVnni,
                Isa::Avx2,
                Isa::I8mm,
                Isa::NeonDot,
                Isa::Neon,
            ]
        };
        ORDER
            .into_iter()
            .find(|i| i.available())
            .unwrap_or(Isa::Scalar)
    }

    fn parse(s: &str) -> Option<Isa> {
        Some(match s {
            "scalar" => Isa::Scalar,
            "avx2" => Isa::Avx2,
            "vnni" | "vnni512" | "avx512" => Isa::Vnni512,
            "avxvnni" | "avx-vnni" | "vnni256" => Isa::AvxVnni,
            "neon" => Isa::Neon,
            "dot" | "dotprod" | "neondot" | "sdot" => Isa::NeonDot,
            "i8mm" | "mmla" | "smmla" => Isa::I8mm,
            _ => return None,
        })
    }
}

/// The active kernel. The `TESSEROXIDE_ISA` override is applied only if the CPU supports it; for an unknown or
/// unsupported value it falls back to automatic selection (with a warning) — it never produces SIGILL/UB.
pub fn isa() -> Isa {
    static I: OnceLock<Isa> = OnceLock::new();
    *I.get_or_init(|| {
        let v = std::env::var("TESSEROXIDE_ISA").ok();
        let (i, warn) = resolve_isa(v.as_deref());
        if let Some(w) = warn {
            eprintln!("tesseroxide: {w}");
        }
        i
    })
}

/// Intersects the `TESSEROXIDE_ISA` value with the CPU capabilities: (selected, warning if any).
fn resolve_isa(v: Option<&str>) -> (Isa, Option<String>) {
    let auto = Isa::detect();
    match v.map(str::trim) {
        None | Some("") | Some("auto") => (auto, None),
        Some(v) => match Isa::parse(v) {
            Some(i) if i.available() => (i, None),
            Some(i) => (
                auto,
                Some(format!(
                    "TESSEROXIDE_ISA={v} ({i:?}) not available on this CPU, using {auto:?}"
                )),
            ),
            None => (
                auto,
                Some(format!(
                    "TESSEROXIDE_ISA={v} not recognized, using {auto:?}"
                )),
            ),
        },
    }
}

/// A buffer whose first element is 64-byte aligned (cache-line / AVX-512 width): the packed weights are read
/// with full-width vector loads, and their speed must not depend on where the allocator happened to put them
/// (a 16- or 48-byte offset makes every 32-byte AVX2 load of a row group straddle two cache lines).
#[derive(Clone, Debug, Default)]
pub struct Aligned<T> {
    buf: Vec<T>,
    off: usize,
    len: usize,
}

impl<T: Copy + Default> Aligned<T> {
    /// `len` default (zero) elements.
    pub fn zeroed(len: usize) -> Self {
        let sz = std::mem::size_of::<T>().max(1);
        let buf = vec![T::default(); len + 64 / sz];
        let off = ((64 - buf.as_ptr() as usize % 64) % 64) / sz;
        Aligned { buf, off, len }
    }
    /// A 64-byte aligned copy of `v`.
    pub fn from_slice(v: &[T]) -> Self {
        let mut a = Self::zeroed(v.len());
        a.copy_from_slice(v);
        a
    }
}

impl<T> std::ops::Deref for Aligned<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.buf[self.off..self.off + self.len]
    }
}
impl<T> std::ops::DerefMut for Aligned<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.buf[self.off..self.off + self.len]
    }
}

pub struct PackedI8 {
    pub m: usize,
    pub k: usize,
    /// output stride (m rounded up to 16)
    pub mp: usize,
    isa: Isa,
    // On non-x86 architectures the VNNI fields stay empty.
    /// VNNI: w8[(g*mp + r)*4 + e] = W[r][4g+e]
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
    w8: Aligned<i8>,
    /// VNNI correction: 128 * row sum
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
    corr: Aligned<i32>,
    /// AVX2/scalar: w16[(p*mp + r)*2 + e] = W[r][2p+e]
    w16: Aligned<i16>,
    /// aarch64: "panel" layout for Neon/NeonDot, "mmla" for I8mm (gemm_neon.rs)
    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    wa: Aligned<i8>,
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
    kg: usize, // number of 4-groups (VNNI)
    kp2: usize, // number of 2-pairs (AVX2/scalar)
    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    kq: usize, // aarch64: k rounded up to 16
}

impl PackedI8 {
    /// `src` is row-major, row length is `stride`, the columns used are [c0, c0+k)
    pub fn new(src: &[i8], m: usize, stride: usize, c0: usize, k: usize) -> Self {
        Self::with_isa(src, m, stride, c0, k, isa())
    }

    /// Pack for a specific kernel (tests/measurement). An ISA the CPU lacks falls back to scalar.
    pub fn with_isa(src: &[i8], m: usize, stride: usize, c0: usize, k: usize, isa: Isa) -> Self {
        let isa = if isa.available() { isa } else { Isa::Scalar };
        let mp = m.div_ceil(16) * 16;
        let kg = k.div_ceil(4);
        let kp2 = k.div_ceil(2);
        let kq = k.div_ceil(16) * 16;
        let (mut w8, mut corr, mut w16, mut wa) = (
            Aligned::default(),
            Aligned::default(),
            Aligned::default(),
            Aligned::default(),
        );
        let at = |r: usize, c: usize| src[r * stride + c0 + c];
        match isa {
            Isa::Vnni512 | Isa::AvxVnni => {
                w8 = Aligned::zeroed(kg * mp * 4);
                corr = Aligned::zeroed(mp);
                for r in 0..m {
                    for c in 0..k {
                        w8[((c / 4) * mp + r) * 4 + c % 4] = at(r, c);
                        corr[r] += 128 * at(r, c) as i32;
                    }
                }
            }
            #[cfg(target_arch = "aarch64")]
            Isa::I8mm => wa = Aligned::from_slice(&gemm_neon::pack_mmla(m, mp, k, kq, at)),
            #[cfg(target_arch = "aarch64")]
            Isa::Neon | Isa::NeonDot => {
                wa = Aligned::from_slice(&gemm_neon::pack_panel(m, mp, k, kq, at))
            }
            _ => {
                w16 = Aligned::zeroed(kp2 * mp * 2);
                for r in 0..m {
                    for c in 0..k {
                        w16[((c / 2) * mp + r) * 2 + c % 2] = at(r, c) as i16;
                    }
                }
            }
        }
        let _ = &mut wa;
        Self {
            m,
            k,
            mp,
            isa,
            w8,
            corr,
            w16,
            wa,
            kg,
            kp2,
            kq,
        }
    }

    pub fn isa(&self) -> Isa {
        self.isa
    }
}

thread_local! {
    static XBUF: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `out[j*mp + r] = sum_k W[r][k] * x[j*xs + k]`  (j < n)
/// Version that writes the output without zeroing it (into uninit capacity): out = n*mp elements.
pub fn gemm_i8_into(a: &PackedI8, x: &[i8], xs: usize, n: usize, out: &mut Vec<i32>) {
    out.clear();
    out.reserve(n * a.mp);
    let spare = out.spare_capacity_mut();
    // SAFETY: MaybeUninit<i32> and i32 have the same layout; all kernels write the whole range [0, n*mp)
    // (including the padding rows: the padding weights are 0, so 0 is written).
    let sl = unsafe { std::slice::from_raw_parts_mut(spare.as_mut_ptr() as *mut i32, n * a.mp) };
    gemm_i8(a, x, xs, n, sl);
    unsafe { out.set_len(n * a.mp) };
}

pub fn gemm_i8(a: &PackedI8, x: &[i8], xs: usize, n: usize, out: &mut [i32]) {
    assert!(n == 0 || x.len() >= (n - 1) * xs + a.k);
    assert!(out.len() >= n * a.mp);
    if n == 0 {
        return;
    }
    XBUF.with(|b| {
        let mut b = b.borrow_mut();
        match a.isa {
            #[cfg(target_arch = "x86_64")]
            Isa::Vnni512 | Isa::AvxVnni => {
                // u8 = x + 128, padded to 4 (pad value 128 => x=0)
                let kk = a.kg * 4;
                b.clear();
                b.reserve(n * kk);
                // padding without memset: each column is k bytes + 128 (x=0) padding
                for j in 0..n {
                    b.extend(x[j * xs..j * xs + a.k].iter().map(|&s| (s as u8) ^ 0x80));
                    b.extend(std::iter::repeat_n(128u8, kk - a.k));
                }
                // SAFETY: isa is selected only if the CPU supports it (with_isa/isa()).
                unsafe {
                    if a.isa == Isa::Vnni512 {
                        gemm_vnni512(a, &b, n, out)
                    } else {
                        gemm_avxvnni(a, &b, n, out)
                    }
                }
            }
            #[cfg(target_arch = "x86_64")]
            Isa::Avx2 => {
                let kk = a.kp2 * 2;
                b.clear();
                b.resize(n * kk * 2, 0);
                let x16 =
                    unsafe { std::slice::from_raw_parts_mut(b.as_mut_ptr() as *mut i16, n * kk) };
                for j in 0..n {
                    for c in 0..a.k {
                        x16[j * kk + c] = x[j * xs + c] as i16;
                    }
                }
                unsafe { gemm_avx2(a, x16.as_ptr(), n, out) };
            }
            #[cfg(target_arch = "aarch64")]
            Isa::I8mm => {
                let xp = x.as_ptr();
                gemm_neon::pack_x_mmla(&mut b, a.k, a.kq, n, |j| unsafe { xp.add(j * xs) });
                // SAFETY: isa is I8mm only if the CPU has i8mm (with_isa/isa()).
                unsafe { gemm_neon::gemm_mmla(&a.wa, a.mp, a.kq, &b, n, out) };
            }
            #[cfg(target_arch = "aarch64")]
            Isa::Neon | Isa::NeonDot => {
                // The kernel reads kq bytes from each column. Since the weights in [k, kq) are 0, the
                // values of the x bytes there do not affect the result (0 * x = 0, integer) -> as long as they
                // are readable, x is used in place. Only the last columns that would go past the end of x are
                // copied into a zero-padded buffer.
                let nd = if x.len() >= a.kq {
                    ((x.len() - a.kq) / xs.max(1) + 1).min(n)
                } else {
                    0
                };
                let nd = if xs == 0 {
                    if x.len() >= a.kq { n } else { 0 }
                } else {
                    nd
                };
                b.clear();
                b.resize((n - nd) * a.kq, 0);
                for j in nd..n {
                    let d = &mut b[(j - nd) * a.kq..(j - nd) * a.kq + a.k];
                    // SAFETY: i8 and u8 have the same layout
                    d.copy_from_slice(unsafe {
                        &*(&x[j * xs..j * xs + a.k] as *const [i8] as *const [u8])
                    });
                }
                let (xp, bp) = (x.as_ptr(), b.as_ptr() as *const i8);
                let kq = a.kq;
                // SAFETY: for j < nd, j*xs + kq <= x.len(); the others are inside the buffer.
                let xcol = |j: usize| unsafe {
                    if j < nd {
                        xp.add(j * xs)
                    } else {
                        bp.add((j - nd) * kq)
                    }
                };
                // SAFETY: isa is selected only if the CPU supports it.
                unsafe {
                    if a.isa == Isa::NeonDot {
                        gemm_neon::gemm_dot(&a.wa, a.mp, a.kq, xcol, n, out)
                    } else {
                        gemm_neon::gemm_neon(&a.wa, a.mp, a.kq, xcol, n, out)
                    }
                }
            }
            Isa::Scalar => gemm_scalar(a, x, xs, n, out),
            #[allow(unreachable_patterns)]
            _ => unreachable!(
                "PackedI8 cannot be packed with an ISA unavailable on this architecture"
            ),
        }
    });
}

/// Scalar: k-pair outside, rows inside -> w16 is read sequentially, the inner loop vectorizes.
fn gemm_scalar(a: &PackedI8, x: &[i8], xs: usize, n: usize, out: &mut [i32]) {
    let mp = a.mp;
    for j in 0..n {
        let o = &mut out[j * mp..(j + 1) * mp];
        o.fill(0);
        let xj = &x[j * xs..j * xs + a.k];
        for p in 0..a.kp2 {
            let x0 = xj[2 * p] as i32;
            let x1 = if 2 * p + 1 < a.k {
                xj[2 * p + 1] as i32
            } else {
                0
            };
            let wr = &a.w16[p * mp * 2..(p + 1) * mp * 2];
            for (acc, w) in o.iter_mut().zip(wr.chunks_exact(2)) {
                *acc += w[0] as i32 * x0 + w[1] as i32 * x1;
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx512bw,avx512vnni")]
#[allow(unsafe_op_in_unsafe_fn)] // the body is entirely pointer/intrinsic operations
unsafe fn gemm_vnni512(a: &PackedI8, xu: &[u8], n: usize, out: &mut [i32]) {
    use std::arch::x86_64::*;
    let (mp, kg) = (a.mp, a.kg);
    let wp = a.w8.as_ptr() as *const i32;
    let xp = xu.as_ptr() as *const i32;
    let op = out.as_mut_ptr();
    const R: usize = 4; // panel: 4 zmm = 64 outputs
    let mut rb = 0;
    while rb < mp {
        let nreg = ((mp - rb) / 16).min(R);
        let corr: [__m512i; R] = std::array::from_fn(|q| {
            if q < nreg {
                _mm512_loadu_si512(a.corr.as_ptr().add(rb + q * 16) as *const _)
            } else {
                _mm512_setzero_si512()
            }
        });
        let mut j = 0;
        while j < n {
            let two = j + 1 < n;
            let x0 = xp.add(j * kg);
            let x1 = if two { xp.add((j + 1) * kg) } else { x0 };
            let mut a0 = [_mm512_setzero_si512(); R];
            let mut a1 = [_mm512_setzero_si512(); R];
            for g in 0..kg {
                let xa = _mm512_set1_epi32(*x0.add(g));
                let xb = _mm512_set1_epi32(*x1.add(g));
                let wr = wp.add(g * mp + rb);
                for q in 0..nreg {
                    let w = _mm512_loadu_si512(wr.add(q * 16) as *const _);
                    a0[q] = _mm512_dpbusd_epi32(a0[q], xa, w);
                    a1[q] = _mm512_dpbusd_epi32(a1[q], xb, w);
                }
            }
            for q in 0..nreg {
                _mm512_storeu_si512(
                    op.add(j * mp + rb + q * 16) as *mut _,
                    _mm512_sub_epi32(a0[q], corr[q]),
                );
                if two {
                    _mm512_storeu_si512(
                        op.add((j + 1) * mp + rb + q * 16) as *mut _,
                        _mm512_sub_epi32(a1[q], corr[q]),
                    );
                }
            }
            j += 2;
        }
        rb += nreg * 16;
    }
}

/// AVX-VNNI (VEX) tile: R ymm row registers (8 rows each) x C columns, all accumulators independent
/// (integer: exact in any order). `xp`: u8 columns as i32 groups of 4 (`kg` per column).
#[cfg(target_arch = "x86_64")]
#[inline(always)]
#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn avxvnni_tile<const R: usize, const C: usize>(
    wp: *const i32,
    mp: usize,
    rb: usize,
    kg: usize,
    xp: *const i32,
    j: usize,
    corr: *const i32,
    op: *mut i32,
) {
    use std::arch::x86_64::*;
    let mut acc = [[_mm256_setzero_si256(); R]; C];
    let wr0 = wp.add(rb);
    for g in 0..kg {
        let wr = wr0.add(g * mp);
        let xb: [__m256i; C] =
            std::array::from_fn(|c| _mm256_set1_epi32(*xp.add((j + c) * kg + g)));
        for i in 0..R {
            let w = _mm256_loadu_si256(wr.add(i * 8) as *const __m256i);
            for c in 0..C {
                acc[c][i] = _mm256_dpbusd_avx_epi32(acc[c][i], xb[c], w);
            }
        }
    }
    for i in 0..R {
        let cv = _mm256_loadu_si256(corr.add(rb + i * 8) as *const __m256i);
        for c in 0..C {
            _mm256_storeu_si256(
                op.add((j + c) * mp + rb + i * 8) as *mut __m256i,
                _mm256_sub_epi32(acc[c][i], cv),
            );
        }
    }
}

/// Row-panel / column-block shape of [`gemm_avxvnni`] for `n` columns: (row registers, columns).
/// Measured on Raptor Lake (i9-14900K) P- and E-cores: one column -> 8 row registers
/// (8 independent dpbusd chains hide the 5-cycle latency); several columns -> 6 x 2 (12 accumulators;
/// P-core 768x192: n=2 ~300, n=8 ~230, Wx GEMMs ~220-270 GMAC/s vs 4 x 2: 130-190).
#[cfg(target_arch = "x86_64")]
fn avxvnni_shape(n: usize) -> (usize, usize) {
    static OVR: OnceLock<Option<(usize, usize)>> = OnceLock::new();
    // measurement knob: TESSEROXIDE_I8_TILE=r,c (r in 1..=8, c in 1..=4)
    let ovr = *OVR.get_or_init(|| {
        let v = std::env::var("TESSEROXIDE_I8_TILE").ok()?;
        let (r, c) = v.split_once(',')?;
        let (r, c) = (r.trim().parse().ok()?, c.trim().parse().ok()?);
        ((1..=8).contains(&r) && (1..=4).contains(&c)).then_some((r, c))
    });
    if let Some(rc) = ovr {
        return rc;
    }
    if n == 1 { (8, 1) } else { (6, 2) }
}

/// AVX-VNNI (VEX): ymm version of gemm_vnni512, tiled ([`avxvnni_tile`], [`avxvnni_shape`]).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,avxvnni")]
#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn gemm_avxvnni(a: &PackedI8, xu: &[u8], n: usize, out: &mut [i32]) {
    let (mp, kg) = (a.mp, a.kg);
    let wp = a.w8.as_ptr() as *const i32;
    let xp = xu.as_ptr() as *const i32;
    let op = out.as_mut_ptr();
    let corr = a.corr.as_ptr();
    let (rmax, cmax) = avxvnni_shape(n);
    macro_rules! tile {
        ($r:expr, $c:expr, $rb:expr, $j:expr) => {
            seq_macro_rc!($r, $c, avxvnni_tile, wp, mp, $rb, kg, xp, $j, corr, op)
        };
    }
    let mut rb = 0;
    while rb < mp {
        let r = ((mp - rb) / 8).min(rmax);
        let mut j = 0;
        while j < n {
            let c = (n - j).min(cmax);
            tile!(r, c, rb, j);
            j += c;
        }
        rb += r * 8;
    }
}

/// Dispatches `$f::<R, C>(args)` for runtime r in 1..=8, c in 1..=4.
#[cfg(target_arch = "x86_64")]
macro_rules! seq_macro_rc {
    ($r:expr, $c:expr, $f:ident, $($arg:expr),*) => {
        match ($r, $c) {
            (1, 1) => $f::<1, 1>($($arg),*), (1, 2) => $f::<1, 2>($($arg),*), (1, 3) => $f::<1, 3>($($arg),*), (1, 4) => $f::<1, 4>($($arg),*),
            (2, 1) => $f::<2, 1>($($arg),*), (2, 2) => $f::<2, 2>($($arg),*), (2, 3) => $f::<2, 3>($($arg),*), (2, 4) => $f::<2, 4>($($arg),*),
            (3, 1) => $f::<3, 1>($($arg),*), (3, 2) => $f::<3, 2>($($arg),*), (3, 3) => $f::<3, 3>($($arg),*), (3, 4) => $f::<3, 4>($($arg),*),
            (4, 1) => $f::<4, 1>($($arg),*), (4, 2) => $f::<4, 2>($($arg),*), (4, 3) => $f::<4, 3>($($arg),*), (4, 4) => $f::<4, 4>($($arg),*),
            (5, 1) => $f::<5, 1>($($arg),*), (5, 2) => $f::<5, 2>($($arg),*), (5, 3) => $f::<5, 3>($($arg),*), (5, 4) => $f::<5, 4>($($arg),*),
            (6, 1) => $f::<6, 1>($($arg),*), (6, 2) => $f::<6, 2>($($arg),*), (6, 3) => $f::<6, 3>($($arg),*), (6, 4) => $f::<6, 4>($($arg),*),
            (7, 1) => $f::<7, 1>($($arg),*), (7, 2) => $f::<7, 2>($($arg),*), (7, 3) => $f::<7, 3>($($arg),*), (7, 4) => $f::<7, 4>($($arg),*),
            (8, 1) => $f::<8, 1>($($arg),*), (8, 2) => $f::<8, 2>($($arg),*), (8, 3) => $f::<8, 3>($($arg),*), (8, 4) => $f::<8, 4>($($arg),*),
            _ => unreachable!("tile shape"),
        }
    };
}
#[cfg(target_arch = "x86_64")]
use seq_macro_rc;

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn gemm_avx2(a: &PackedI8, x16: *const i16, n: usize, out: &mut [i32]) {
    use std::arch::x86_64::*;
    let (mp, kp2) = (a.mp, a.kp2);
    let wp = a.w16.as_ptr() as *const i32;
    let xp = x16 as *const i32;
    let op = out.as_mut_ptr();
    let mut rb = 0;
    while rb < mp {
        let nreg = ((mp - rb) / 8).min(4);
        let mut j = 0;
        while j < n {
            let two = j + 1 < n;
            let x0 = xp.add(j * kp2);
            let x1 = if two { xp.add((j + 1) * kp2) } else { x0 };
            let mut a0 = [_mm256_setzero_si256(); 4];
            let mut a1 = [_mm256_setzero_si256(); 4];
            for p in 0..kp2 {
                let xa = _mm256_set1_epi32(*x0.add(p));
                let xb = _mm256_set1_epi32(*x1.add(p));
                let wr = wp.add(p * mp + rb);
                for q in 0..nreg {
                    let w = _mm256_loadu_si256(wr.add(q * 8) as *const __m256i);
                    a0[q] = _mm256_add_epi32(a0[q], _mm256_madd_epi16(w, xa));
                    a1[q] = _mm256_add_epi32(a1[q], _mm256_madd_epi16(w, xb));
                }
            }
            for q in 0..nreg {
                _mm256_storeu_si256(op.add(j * mp + rb + q * 8) as *mut __m256i, a0[q]);
                if two {
                    _mm256_storeu_si256(op.add((j + 1) * mp + rb + q * 8) as *mut __m256i, a1[q]);
                }
            }
            j += 2;
        }
        rb += nreg * 8;
    }
}

/// f32 matrix: M x Kp (padded to a multiple of 8), `out[n][m] = W[m]·x[n]`
pub struct PackedF32 {
    pub m: usize,
    pub k: usize,
    pub kp: usize,
    /// 64-byte aligned (see [`Aligned`])
    pub w: Aligned<f32>,
}
impl PackedF32 {
    pub fn new(src: &[f32], m: usize, stride: usize, c0: usize, k: usize) -> Self {
        let kp = k.div_ceil(8) * 8;
        let mut w = Aligned::zeroed(m * kp);
        for r in 0..m {
            w[r * kp..r * kp + k].copy_from_slice(&src[r * stride + c0..r * stride + c0 + k]);
        }
        Self { m, k, kp, w }
    }
}

// ---------------------------------------------------------------------------------------------
// f32 dot product (tessdata_best): the addition order of Tesseract's `DotProduct` variants, bit-exact.
//
// Tesseract `WeightMatrix::MatrixDotVector` (float) computes `DotProduct(w[i], u, k) + bias` for each output;
// it selects the `DotProduct` pointer according to the CPU in `SIMDDetect` (src/arch/simddetect.cpp):
//   x86: AVX-512F -> DotProductAVX512F, AVX2/AVX -> DotProductAVX, SSE4.1 -> DotProductSSE, otherwise Generic
//        (DotProductFMA is selected only with `dotproduct=fma`!)
//   aarch64: DotProductNEON
// Each variant sums in a different order; the scalar emulations below write that order bit-exact, and the SIMD
// kernels perform the same per-lane operations and pass the reduction through the same scalar code.

/// Tesseract's `DotProduct` variant.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DotKind {
    /// DotProductGeneric (simddetect.cpp): sequential `total += u[k] * v[k]`
    Generic,
    /// DotProductSSE (dotproductsse.cpp, -msse4.1): 4 lanes mul+add, two `hadd`, sequential tail
    Sse,
    /// DotProductAVX (dotproductavx.cpp, -mavx): 8 lanes mul+add, `tmp[0]+...+tmp[7]`, sequential tail
    Avx,
    /// DotProductFMA (dotproductfma.cpp, -mfma): 16-blocks, 2x8 lanes FMA, `hadd`, fused tail
    Fma,
    /// DotProductAVX512F (dotproductavx512.cpp, -mavx512f): 16 lanes FMA, `_mm512_reduce_add_ps`
    /// (halving tree), fused tail
    Avx512,
    /// DotProductNEON (dotproductneon.cpp, FAST_FLOAT A64): 2x4 lanes FMA, faddp, compiler-dependent tail
    Neon,
}

impl DotKind {
    /// The automatic selection of Tesseract `SIMDDetect` for this CPU.
    pub fn detect() -> DotKind {
        #[cfg(target_arch = "aarch64")]
        {
            DotKind::Neon
        }
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx512f") {
                DotKind::Avx512
            } else if is_x86_feature_detected!("avx") {
                // AVX2 or only AVX: both are DotProductAVX
                DotKind::Avx
            } else if is_x86_feature_detected!("sse4.1") {
                DotKind::Sse
            } else {
                DotKind::Generic
            }
        }
        #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
        {
            DotKind::Generic
        }
    }

    /// Tesseract's `dotproduct` parameter values (+ `avx512`). The variants Tesseract could
    /// not select on this architecture are rejected.
    fn parse(s: &str) -> Option<DotKind> {
        let k = match s {
            "generic" | "std::inner_product" => DotKind::Generic,
            "sse" => DotKind::Sse,
            "avx" | "avx2" => DotKind::Avx,
            "fma" => DotKind::Fma,
            "avx512" | "avx512f" => DotKind::Avx512,
            "neon" => DotKind::Neon,
            _ => return None,
        };
        let ok = if cfg!(target_arch = "aarch64") {
            matches!(k, DotKind::Neon | DotKind::Generic)
        } else {
            k != DotKind::Neon
        };
        ok.then_some(k)
    }

    /// Can the SIMD kernel run on this CPU? (If not, the scalar emulation is used; the result is the same.)
    pub fn simd_available(self) -> bool {
        match self {
            #[cfg(target_arch = "x86_64")]
            DotKind::Avx => is_x86_feature_detected!("avx"),
            #[cfg(target_arch = "x86_64")]
            DotKind::Fma => is_x86_feature_detected!("avx") && is_x86_feature_detected!("fma"),
            #[cfg(target_arch = "x86_64")]
            DotKind::Avx512 => is_x86_feature_detected!("avx512f"),
            #[cfg(target_arch = "aarch64")]
            DotKind::Neon => true,
            _ => false,
        }
    }
}

/// The active f32 dot-product variant: `TESSEROXIDE_DOTPRODUCT` (to match a reference run with Tesseract
/// `-c dotproduct=...`: generic, sse, avx, avx2, fma, avx512, neon) or
/// Tesseract's automatic selection. `native` (OpenMP simd reduction, order undefined) is not supported.
pub fn dot_kind() -> DotKind {
    static D: OnceLock<DotKind> = OnceLock::new();
    *D.get_or_init(|| {
        let auto = DotKind::detect();
        match std::env::var("TESSEROXIDE_DOTPRODUCT").as_deref().map(str::trim) {
            Err(_) | Ok("") | Ok("auto") => auto,
            Ok(v) => DotKind::parse(v).unwrap_or_else(|| {
                eprintln!("tesseroxide: TESSEROXIDE_DOTPRODUCT={v} not supported on this architecture, using {auto:?}");
                auto
            }),
        }
    })
}

/// How the reference Tesseract build compiled the tail loop `result += *u++ * *v++` of
/// `DotProductFMA` / `DotProductAVX512F` (`rem = n % 16` elements). It depends on the compiler and on
/// the optimization level, so it is chosen at runtime ([`x86_tail`]). Verified by disassembly
/// (GCC 11–15, clang 18–21, Ubuntu 26.04 `libtesseract5` 5.5.0) and by bit-exact reference runs
/// (Skylake-SP AVX-512, i9-14900K `dotproduct=fma`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum X86Tail {
    /// clang (`-O2`/`-O3`): every element `vfmadd231ss` (single rounding).
    Fused,
    /// GCC `-O3` (Tesseract's cmake `Release`): if `rem >= 8` one 8-wide `vmulps` block whose products
    /// are added in order (unfused); DotProductFMA then also a 4-wide block if >= 4 remain (unfused);
    /// the remaining elements `vfmadd231ss` (fused).
    GccO3,
    /// GCC `-O2` (autotools build, distribution packages such as Debian/Ubuntu): vectorized the same way
    /// but nothing is contracted -> every product rounded separately; also MSVC (`/fp:precise`, not verified).
    Unfused,
}

impl X86Tail {
    /// Default for the compiler that builds Tesseract on this target ([`crate::act::CXX`]); for GCC the
    /// upstream cmake `Release` build (`-O3`) that `docker/build_tesseract.sh` and CI use.
    pub const DEFAULT: X86Tail = match crate::act::CXX {
        crate::act::Cxx::Clang => X86Tail::Fused,
        crate::act::Cxx::Gcc => X86Tail::GccO3,
        crate::act::Cxx::Msvc => X86Tail::Unfused,
    };

    fn parse(s: &str) -> Option<X86Tail> {
        Some(match s.trim() {
            "fused" | "clang" => X86Tail::Fused,
            "gcc" | "gcc-o3" | "o3" | "cmake" => X86Tail::GccO3,
            "unfused" | "gcc-o2" | "o2" | "distro" | "autotools" | "msvc" => X86Tail::Unfused,
            _ => return None,
        })
    }

    /// `r` + the products `w[c] * x[c]` for `c in from..k` in Tesseract's order and rounding.
    /// `block4`: DotProductFMA (has the extra 4-wide block under GCC `-O3`).
    #[inline(always)]
    pub fn sum(self, mut r: f32, w: &[f32], x: &[f32], from: usize, k: usize, block4: bool) -> f32 {
        let mut c = from;
        match self {
            X86Tail::Fused => {}
            X86Tail::Unfused => {
                while c < k {
                    r += w[c] * x[c];
                    c += 1;
                }
            }
            X86Tail::GccO3 => {
                if k - c >= 8 {
                    for i in 0..8 {
                        r += w[c + i] * x[c + i];
                    }
                    c += 8;
                }
                if block4 && k - c >= 4 {
                    for i in 0..4 {
                        r += w[c + i] * x[c + i];
                    }
                    c += 4;
                }
            }
        }
        while c < k {
            r = w[c].mul_add(x[c], r);
            c += 1;
        }
        r
    }
}

/// The active [`X86Tail`]: `TESSEROXIDE_X86_DOT_TAIL=fused|gcc-o3|gcc-o2` (aliases: `clang`, `cmake`,
/// `distro`, `unfused`) to match a Tesseract built differently, else [`X86Tail::DEFAULT`]. Only matters
/// for `DotProductFMA` / `DotProductAVX512F` (AVX-512 CPUs, or `dotproduct=fma`).
pub fn x86_tail() -> X86Tail {
    static T: OnceLock<X86Tail> = OnceLock::new();
    *T.get_or_init(|| match std::env::var("TESSEROXIDE_X86_DOT_TAIL") {
        Err(_) => X86Tail::DEFAULT,
        Ok(v) if v.trim().is_empty() || v.trim() == "auto" => X86Tail::DEFAULT,
        Ok(v) => X86Tail::parse(&v).unwrap_or_else(|| {
            eprintln!(
                "tesseroxide: TESSEROXIDE_X86_DOT_TAIL={v} not recognized, using {:?}",
                X86Tail::DEFAULT
            );
            X86Tail::DEFAULT
        }),
    })
}

/// How the reference compiled the tail `result += *u++ * *v++` of DotProductAVX (`n % 8` elements) and
/// DotProductSSE (`n % 4`, or all `n < 4`). These files are compiled with `-mavx` / `-msse4.1`, which add no
/// FMA, so on an x86-64 (v1/v2) build the tail is never contracted ([`X86Tail::Unfused`]). On an x86-64-v3
/// build ([`crate::act::X86Level::V3`]; disassembly of Ubuntu 26.04 amd64v3 GCC 15.2, -O3) it is
/// vectorized like DotProductFMA's: a 4-wide `vmulps` block added in order when >= 4 remain, the rest
/// `vfmadd231ss` -> [`X86Tail::GccO3`] with its 4-wide block. The main loops are not contracted there either.
pub fn avx_sse_tail() -> X86Tail {
    if crate::act::fused(Site::X86DotTail) && crate::act::x86_level() == crate::act::X86Level::V3 {
        X86Tail::GccO3
    } else {
        X86Tail::Unfused
    }
}

/// The scalar emulation of the `kind` variant (by definition the same order as Tesseract).
pub fn dot_ref(kind: DotKind, u: &[f32], v: &[f32]) -> f32 {
    match kind {
        DotKind::Generic => dot_tess_generic(u, v),
        DotKind::Sse => dot_tess_sse(u, v),
        DotKind::Avx => dot_tess_avx(u, v),
        DotKind::Fma => dot_tess_fma(u, v),
        DotKind::Avx512 => dot_tess_avx512(u, v),
        DotKind::Neon => dot_tess_neon(u, v),
    }
}

/// DotProductGeneric: `for k: total += u[k] * v[k]` ([`Site::DotGeneric`]: fused on aarch64).
/// On x86-64-v3 GCC -O3 vectorizes the loop: 8-wide `vmulps` blocks and one 4-wide block added in order
/// (unfused), only the last `< 4` elements `vfmadd231ss`.
pub fn dot_tess_generic(u: &[f32], v: &[f32]) -> f32 {
    let n = u.len().min(v.len());
    let mut t = 0f32;
    let mut c = 0;
    if cfg!(target_arch = "x86_64")
        && crate::act::x86_level() == crate::act::X86Level::V3
        && crate::act::fused(Site::DotGeneric)
    {
        let n8 = n / 8 * 8;
        let unfused = if n - n8 >= 4 { n8 + 4 } else { n8 };
        while c < unfused {
            t += u[c] * v[c];
            c += 1;
        }
    }
    while c < n {
        t = mul_add_at(Site::DotGeneric, t, u[c], v[c]);
        c += 1;
    }
    t
}

/// DotProductSSE: the first group of 4 `sum = u*v`, then `sum += u*v` (4-wide), `hadd(hadd(sum, 0), 0)`
/// = (s0+s1)+(s2+s3), sequential tail ([`avx_sse_tail`]).
pub fn dot_tess_sse(u: &[f32], v: &[f32]) -> f32 {
    let n = u.len().min(v.len());
    let mut s = [0f32; 4];
    let mut off = 0;
    if n >= 4 {
        for l in 0..4 {
            s[l] = u[l] * v[l];
        }
        off = 4;
        while off + 4 <= n {
            for l in 0..4 {
                s[l] += u[off + l] * v[off + l];
            }
            off += 4;
        }
    }
    let r = (s[0] + s[1]) + (s[2] + s[3]);
    avx_sse_tail().sum(r, u, v, off, n, true)
}

/// The reduction of DotProductAVX: `tmp[0] + tmp[1] + ... + tmp[7]` (left to right)
#[inline(always)]
fn hsum_seq8(t: &[f32; 8]) -> f32 {
    ((((((t[0] + t[1]) + t[2]) + t[3]) + t[4]) + t[5]) + t[6]) + t[7]
}

/// DotProductAVX: 8 lanes `t += u*v` (separate mul + add, also on x86-64-v3), sequential horizontal sum,
/// sequential tail ([`avx_sse_tail`]).
pub fn dot_tess_avx(u: &[f32], v: &[f32]) -> f32 {
    let n = u.len().min(v.len());
    let q = n / 8 * 8;
    let mut t = [0f32; 8];
    for c in (0..q).step_by(8) {
        for l in 0..8 {
            t[l] += u[c + l] * v[c + l];
        }
    }
    avx_sse_tail().sum(hsum_seq8(&t), u, v, q, n, true)
}

/// `_mm256_hadd_ps(t0, t1)` + sequential sum (DotProductFMA)
#[inline(always)]
fn hadd_seq_fma(t0: &[f32; 8], t1: &[f32; 8]) -> f32 {
    let h = [
        t0[0] + t0[1],
        t0[2] + t0[3],
        t1[0] + t1[1],
        t1[2] + t1[3],
        t0[4] + t0[5],
        t0[6] + t0[7],
        t1[4] + t1[5],
        t1[6] + t1[7],
    ];
    hsum_seq8(&h)
}

/// DotProductFMA: in 16-blocks the first 8 -> t0, the second 8 -> t1 (fma), `hadd(t0, t1)`, sequential sum,
/// tail (< 16) `result += u*v` (compiler-dependent rounding: [`x86_tail`]).
pub fn dot_tess_fma(u: &[f32], v: &[f32]) -> f32 {
    dot_tess_fma_with(x86_tail(), u, v)
}

/// [`dot_tess_fma`] with an explicit tail mode.
pub fn dot_tess_fma_with(tail: X86Tail, u: &[f32], v: &[f32]) -> f32 {
    let n = u.len().min(v.len());
    let q = n / 16 * 16;
    let (mut t0, mut t1) = ([0f32; 8], [0f32; 8]);
    for c in (0..q).step_by(16) {
        for l in 0..8 {
            t0[l] = u[c + l].mul_add(v[c + l], t0[l]);
            t1[l] = u[c + 8 + l].mul_add(v[c + 8 + l], t1[l]);
        }
    }
    tail.sum(hadd_seq_fma(&t0, &t1), u, v, q, n, true)
}

/// `_mm512_reduce_add_ps` (GCC and clang headers): halving tree 16 -> 8 -> 4 -> 2 -> 1
#[inline(always)]
fn reduce16(t: &[f32; 16]) -> f32 {
    let s8: [f32; 8] = std::array::from_fn(|i| t[i + 8] + t[i]);
    let s4: [f32; 4] = std::array::from_fn(|i| s8[i + 4] + s8[i]);
    let s2 = [s4[0] + s4[2], s4[1] + s4[3]];
    s2[0] + s2[1]
}

/// DotProductAVX512F: 16 lanes fma, tree reduction, tail (< 16) `result += u*v`
/// (compiler-dependent rounding: [`x86_tail`]).
pub fn dot_tess_avx512(u: &[f32], v: &[f32]) -> f32 {
    dot_tess_avx512_with(x86_tail(), u, v)
}

/// [`dot_tess_avx512`] with an explicit tail mode.
pub fn dot_tess_avx512_with(tail: X86Tail, u: &[f32], v: &[f32]) -> f32 {
    let n = u.len().min(v.len());
    let q = n / 16 * 16;
    let mut t = [0f32; 16];
    for c in (0..q).step_by(16) {
        for l in 0..16 {
            t[l] = u[c + l].mul_add(v[c + l], t[l]);
        }
    }
    tail.sum(reduce16(&t), u, v, q, n, false)
}

/// Portable scalar equivalent of the Tesseract DotProductNEON (FAST_FLOAT, A64) addition order.
/// `mul_add` is a single-rounding FMA (bit-exact with fmadd/fmla on aarch64). The tail depends on the compiler:
/// [`Site::NeonDotTail4`] / [`Site::NeonDotTail`].
pub fn dot_tess_neon(u: &[f32], v: &[f32]) -> f32 {
    let n = u.len().min(v.len());
    let n8 = n / 8 * 8;
    let mut acc = [0f32; 8];
    for c in (0..n8).step_by(8) {
        for l in 0..8 {
            acc[l] = u[c + l].mul_add(v[c + l], acc[l]);
        }
    }
    let hs = |a: &[f32]| (a[0] + a[1]) + (a[2] + a[3]);
    let mut total = hs(&acc[..4]) + hs(&acc[4..]);
    // Tail: clang vectorizes groups of 4 as fmul + sequential fadd (no FMA), the rest fmadd;
    // GCC makes all of them sequential fmadd.
    let n4 = n8 + (n - n8) / 4 * 4;
    for c in n8..n4 {
        total = mul_add_at(Site::NeonDotTail4, total, u[c], v[c]);
    }
    for c in n4..n {
        total = mul_add_at(Site::NeonDotTail, total, u[c], v[c]);
    }
    total
}

/// `out[j*m + r] = DotProduct(W[r][0..k], x[j*kp ..][0..k])`  — with the [`dot_kind`] variant, bit-exact.
pub fn gemm_f32(a: &PackedF32, x: &[f32], n: usize, out: &mut [f32]) {
    gemm_f32_with(dot_kind(), isa() != Isa::Scalar, a, x, n, out)
}

/// With a specific variant; if `simd` is false (or the CPU does not support it) the scalar emulation. The result is
/// the same in either case (the tests check this).
pub fn gemm_f32_with(
    kind: DotKind,
    simd: bool,
    a: &PackedF32,
    x: &[f32],
    n: usize,
    out: &mut [f32],
) {
    assert!(x.len() >= n * a.kp && out.len() >= n * a.m);
    if simd && kind.simd_available() {
        // SAFETY: simd_available() checked the CPU features; the bounds were checked above.
        match kind {
            #[cfg(target_arch = "aarch64")]
            DotKind::Neon => {
                return unsafe { gemm_neon::gemm_f32_neon(&a.w, a.m, a.k, a.kp, x, n, out) };
            }
            // the x86-64-v3 tail shape has fused elements: needs FMA here, else the scalar emulation
            #[cfg(target_arch = "x86_64")]
            DotKind::Avx if avx_sse_tail() == X86Tail::Unfused => {
                return unsafe { x86f32::gemm_avx(a, x, n, out) };
            }
            #[cfg(target_arch = "x86_64")]
            DotKind::Avx if is_x86_feature_detected!("fma") => {
                return unsafe { x86f32::gemm_avx_v3(a, x, n, out) };
            }
            #[cfg(target_arch = "x86_64")]
            DotKind::Fma => return unsafe { x86f32::gemm_fma(a, x, n, out) },
            #[cfg(target_arch = "x86_64")]
            DotKind::Avx512 => return unsafe { x86f32::gemm_avx512(a, x, n, out) },
            _ => {}
        }
    }
    let (m, k, kp) = (a.m, a.k, a.kp);
    for j in 0..n {
        let xj = &x[j * kp..j * kp + k];
        for r in 0..m {
            out[j * m + r] = dot_ref(kind, &a.w[r * kp..r * kp + k], xj);
        }
    }
}

/// x86 SIMD f32 kernels. Tiles of R rows x C columns (lines of a batch): the weight vectors loaded for a
/// k-chunk are reused for all C columns, and for one R-row block all n columns are processed before the
/// next block, so a weight block (R x kp floats, a few KB) stays in L1 while the columns pass over it —
/// the weight matrix is streamed from L2/L3/memory once per call instead of once per column.
/// Every (row, column) output keeps its own lane accumulators that perform exactly Tesseract's operations
/// in Tesseract's order; the reduction and tail go through the code of the scalar emulation -> the result is
/// bit-identical to the 1x1 tile and independent of R, C and n.
#[cfg(target_arch = "x86_64")]
#[allow(unsafe_op_in_unsafe_fn, clippy::needless_range_loop)]
mod x86f32 {
    use super::*;
    use std::arch::x86_64::*;

    /// DotProductAVX per-row tail of an x86-64 (v1/v2) build: `r += w*x`, never contracted
    #[inline(always)]
    unsafe fn tail(mut r: f32, w: *const f32, x: *const f32, from: usize, k: usize) -> f32 {
        for c in from..k {
            r += *w.add(c) * *x.add(c);
        }
        r
    }

    /// Row-block-outer, column-inner tiling. `$one::<R, C>(w, kp, x, k, tail) -> [[f32; R]; C]`
    /// (x: column j at `x + j * kp`).
    macro_rules! tiles {
        ($a:expr, $x:expr, $n:expr, $out:expr, $one:ident, $C:expr, $tl:expr) => {{
            let (m, k, kp, n) = ($a.m, $a.k, $a.kp, $n);
            let wp = $a.w.as_ptr();
            let xp = $x.as_ptr();
            let tl = $tl;
            let mut r = 0;
            while r < m {
                let full = r + 4 <= m;
                let mut j = 0;
                while j < n {
                    let wr = wp.add(r * kp);
                    let xj = xp.add(j * kp);
                    if j + $C <= n {
                        if full {
                            let res = $one::<4, { $C }>(wr, kp, xj, k, tl);
                            for c in 0..$C {
                                for i in 0..4 {
                                    $out[(j + c) * m + r + i] = res[c][i];
                                }
                            }
                        } else {
                            let res = $one::<1, { $C }>(wr, kp, xj, k, tl);
                            for c in 0..$C {
                                $out[(j + c) * m + r] = res[c][0];
                            }
                        }
                        j += $C;
                    } else {
                        if full {
                            let res = $one::<4, 1>(wr, kp, xj, k, tl);
                            for i in 0..4 {
                                $out[j * m + r + i] = res[0][i];
                            }
                        } else {
                            $out[j * m + r] = $one::<1, 1>(wr, kp, xj, k, tl)[0][0];
                        }
                        j += 1;
                    }
                }
                r += if full { 4 } else { 1 };
            }
        }};
    }

    #[inline(always)]
    unsafe fn avx_tile_body<const R: usize, const C: usize, const V3: bool>(
        w: *const f32,
        kp: usize,
        x: *const f32,
        k: usize,
    ) -> [[f32; R]; C] {
        let q = k / 8 * 8;
        let mut t = [[_mm256_setzero_ps(); R]; C];
        let mut c = 0;
        while c < q {
            let wv: [__m256; R] = std::array::from_fn(|i| _mm256_loadu_ps(w.add(i * kp + c)));
            for j in 0..C {
                let xv = _mm256_loadu_ps(x.add(j * kp + c));
                for i in 0..R {
                    t[j][i] = _mm256_add_ps(t[j][i], _mm256_mul_ps(wv[i], xv));
                }
            }
            c += 8;
        }
        std::array::from_fn(|j| {
            std::array::from_fn(|i| {
                let mut a = [0f32; 8];
                _mm256_storeu_ps(a.as_mut_ptr(), t[j][i]);
                if V3 {
                    let (wr, xr) = (
                        std::slice::from_raw_parts(w.add(i * kp), k),
                        std::slice::from_raw_parts(x.add(j * kp), k),
                    );
                    X86Tail::GccO3.sum(hsum_seq8(&a), wr, xr, q, k, true)
                } else {
                    tail(hsum_seq8(&a), w.add(i * kp), x.add(j * kp), q, k)
                }
            })
        })
    }

    /// DotProductAVX tile of an x86-64 (v1/v2) reference build (unfused tail).
    #[inline(always)]
    unsafe fn avx_tile<const R: usize, const C: usize>(
        w: *const f32,
        kp: usize,
        x: *const f32,
        k: usize,
        _tl: X86Tail,
    ) -> [[f32; R]; C] {
        avx_tile_body::<R, C, false>(w, kp, x, k)
    }

    /// DotProductAVX tile of an x86-64-v3 reference build ([`avx_sse_tail`]: 4-wide unfused block, fused rest).
    #[inline(always)]
    unsafe fn avx_tile_v3<const R: usize, const C: usize>(
        w: *const f32,
        kp: usize,
        x: *const f32,
        k: usize,
        _tl: X86Tail,
    ) -> [[f32; R]; C] {
        avx_tile_body::<R, C, true>(w, kp, x, k)
    }

    #[target_feature(enable = "avx")]
    pub(super) unsafe fn gemm_avx(a: &PackedF32, x: &[f32], n: usize, out: &mut [f32]) {
        // 4 rows x 2 columns: 8 accumulators + 4 weight + 1 x register (16 ymm)
        tiles!(a, x, n, out, avx_tile, 2, X86Tail::Unfused)
    }

    /// [`gemm_avx`] for an x86-64-v3 reference: same main loop, the tail per [`avx_sse_tail`] (hardware FMA).
    #[target_feature(enable = "avx,fma")]
    pub(super) unsafe fn gemm_avx_v3(a: &PackedF32, x: &[f32], n: usize, out: &mut [f32]) {
        tiles!(a, x, n, out, avx_tile_v3, 2, X86Tail::GccO3)
    }

    #[inline(always)]
    unsafe fn fma_tile<const R: usize, const C: usize>(
        w: *const f32,
        kp: usize,
        x: *const f32,
        k: usize,
        tl: X86Tail,
    ) -> [[f32; R]; C] {
        let q = k / 16 * 16;
        let mut t0 = [[_mm256_setzero_ps(); R]; C];
        let mut t1 = [[_mm256_setzero_ps(); R]; C];
        let mut c = 0;
        while c < q {
            for j in 0..C {
                let x0 = _mm256_loadu_ps(x.add(j * kp + c));
                let x1 = _mm256_loadu_ps(x.add(j * kp + c + 8));
                for i in 0..R {
                    t0[j][i] = _mm256_fmadd_ps(_mm256_loadu_ps(w.add(i * kp + c)), x0, t0[j][i]);
                    t1[j][i] =
                        _mm256_fmadd_ps(_mm256_loadu_ps(w.add(i * kp + c + 8)), x1, t1[j][i]);
                }
            }
            c += 16;
        }
        std::array::from_fn(|j| {
            std::array::from_fn(|i| {
                let (mut a0, mut a1) = ([0f32; 8], [0f32; 8]);
                _mm256_storeu_ps(a0.as_mut_ptr(), t0[j][i]);
                _mm256_storeu_ps(a1.as_mut_ptr(), t1[j][i]);
                tl.sum(
                    hadd_seq_fma(&a0, &a1),
                    std::slice::from_raw_parts(w.add(i * kp), k),
                    std::slice::from_raw_parts(x.add(j * kp), k),
                    q,
                    k,
                    true,
                )
            })
        })
    }

    #[target_feature(enable = "avx,fma")]
    pub(super) unsafe fn gemm_fma(a: &PackedF32, x: &[f32], n: usize, out: &mut [f32]) {
        // 4 rows x 2 columns x 2 accumulator sets = 16 ymm (the weights are re-loaded from L1 per column)
        tiles!(a, x, n, out, fma_tile, 2, x86_tail())
    }

    #[inline(always)]
    unsafe fn avx512_tile<const R: usize, const C: usize>(
        w: *const f32,
        kp: usize,
        x: *const f32,
        k: usize,
        tl: X86Tail,
    ) -> [[f32; R]; C] {
        let q = k / 16 * 16;
        let mut t = [[_mm512_setzero_ps(); R]; C];
        let mut c = 0;
        while c < q {
            let wv: [__m512; R] = std::array::from_fn(|i| _mm512_loadu_ps(w.add(i * kp + c)));
            for j in 0..C {
                let xv = _mm512_loadu_ps(x.add(j * kp + c));
                for i in 0..R {
                    t[j][i] = _mm512_fmadd_ps(wv[i], xv, t[j][i]);
                }
            }
            c += 16;
        }
        std::array::from_fn(|j| {
            std::array::from_fn(|i| {
                let mut a = [0f32; 16];
                _mm512_storeu_ps(a.as_mut_ptr(), t[j][i]);
                tl.sum(
                    reduce16(&a),
                    std::slice::from_raw_parts(w.add(i * kp), k),
                    std::slice::from_raw_parts(x.add(j * kp), k),
                    q,
                    k,
                    false,
                )
            })
        })
    }

    #[target_feature(enable = "avx512f")]
    pub(super) unsafe fn gemm_avx512(a: &PackedF32, x: &[f32], n: usize, out: &mut [f32]) {
        // 4 rows x 4 columns: 16 accumulators + 4 weight + 1 x register (32 zmm)
        tiles!(a, x, n, out, avx512_tile, 4, x86_tail())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simple LCG (so the tests have no dependencies and are repeatable)
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) as u32
        }
        fn i8(&mut self) -> i8 {
            // favor the extreme values: -128, -127, 127, 0
            match self.next() % 16 {
                0 => -128,
                1 => -127,
                2 => 127,
                3 => 0,
                _ => self.next() as u8 as i8,
            }
        }
        fn f32(&mut self) -> f32 {
            (self.next() as f32 / u32::MAX as f32) * 4.0 - 2.0
        }
    }

    const ALL: [Isa; 7] = [
        Isa::Scalar,
        Isa::Avx2,
        Isa::Vnni512,
        Isa::AvxVnni,
        Isa::Neon,
        Isa::NeonDot,
        Isa::I8mm,
    ];

    #[allow(clippy::too_many_arguments)]
    fn naive(
        src: &[i8],
        stride: usize,
        c0: usize,
        m: usize,
        k: usize,
        x: &[i8],
        xs: usize,
        n: usize,
        mp: usize,
    ) -> Vec<i32> {
        let mut o = vec![0i32; n * mp];
        for j in 0..n {
            for r in 0..m {
                o[j * mp + r] = (0..k)
                    .map(|c| src[r * stride + c0 + c] as i32 * x[j * xs + c] as i32)
                    .sum();
            }
        }
        o
    }

    fn check_i8(
        rng: &mut Rng,
        m: usize,
        k: usize,
        n: usize,
        extra_stride: usize,
        c0: usize,
        xpad: usize,
    ) {
        let stride = c0 + k + extra_stride;
        let src: Vec<i8> = (0..m * stride).map(|_| rng.i8()).collect();
        let xs = k + xpad;
        // x is exactly the required length: no byte beyond the last column (in-place read bound test)
        let xlen = if n == 0 { 0 } else { (n - 1) * xs + k };
        // the VNNI path does not support x = -128 (u8 offset); the Tesseract input is already [-127, 127]
        let x: Vec<i8> = (0..xlen).map(|_| rng.i8().max(-127)).collect();
        let mp = m.div_ceil(16) * 16;
        let want = naive(&src, stride, c0, m, k, &x, xs, n, mp);
        for isa in ALL {
            if !isa.available() {
                continue;
            }
            let a = PackedI8::with_isa(&src, m, stride, c0, k, isa);
            assert_eq!(a.isa(), isa);
            let mut out = vec![0x5a5a5a5ai32; n * a.mp];
            gemm_i8(&a, &x, xs, n, &mut out);
            assert_eq!(out, want, "{isa:?} m={m} k={k} n={n} xs={xs} c0={c0}");
            let mut v = vec![7i32; 3];
            gemm_i8_into(&a, &x, xs, n, &mut v);
            assert_eq!(v, want, "into {isa:?} m={m} k={k} n={n}");
        }
    }

    #[test]
    fn gemm_i8_all_isas_match_naive() {
        let mut rng = Rng(12345);
        for &m in &[1usize, 5, 16, 17, 31, 33, 48, 64, 65, 100] {
            for &k in &[1usize, 3, 4, 7, 8, 9, 15, 16, 17, 31, 32, 33, 48, 100] {
                for &n in &[1usize, 2, 3, 4, 5, 7, 8, 13] {
                    check_i8(&mut rng, m, k, n, 0, 0, 0);
                }
            }
        }
        // strided/offset weights and spaced x columns
        for &(m, k, n) in &[
            (48usize, 96usize, 1usize),
            (192, 48, 11),
            (40, 20, 6),
            (16, 9, 37),
            (768, 192, 3),
        ] {
            check_i8(&mut rng, m, k, n, 5, 3, 7);
            check_i8(&mut rng, m, k, n, 1, 1, 1);
        }
    }

    #[test]
    fn gemm_i8_extremes() {
        // all weights -128, all x -127 (no overflow in i32, only large sums)
        for &(m, k, n) in &[(17usize, 257usize, 3usize), (64, 1000, 2)] {
            let src = vec![-128i8; m * k];
            let x = vec![-127i8; n * k];
            let want = (128 * 127 * k) as i32;
            for isa in ALL {
                if !isa.available() {
                    continue;
                }
                let a = PackedI8::with_isa(&src, m, k, 0, k, isa);
                let mut out = vec![0; n * a.mp];
                gemm_i8(&a, &x, k, n, &mut out);
                for j in 0..n {
                    assert!(
                        out[j * a.mp..j * a.mp + m].iter().all(|&v| v == want),
                        "{isa:?}"
                    );
                    assert!(
                        out[j * a.mp + m..(j + 1) * a.mp].iter().all(|&v| v == 0),
                        "{isa:?} dolgu"
                    );
                }
            }
        }
        // x = -128 (except VNNI: the u8 offset assumes x ∈ [-127, 127])
        let (m, k, n) = (20usize, 37usize, 5usize);
        let mut rng = Rng(7);
        let src: Vec<i8> = (0..m * k).map(|_| rng.i8()).collect();
        let x: Vec<i8> = (0..n * k)
            .map(|i| if i % 3 == 0 { -128 } else { rng.i8() })
            .collect();
        let mp = m.div_ceil(16) * 16;
        let want = naive(&src, k, 0, m, k, &x, k, n, mp);
        for isa in ALL {
            if !isa.available() || matches!(isa, Isa::Vnni512 | Isa::AvxVnni) {
                continue;
            }
            let a = PackedI8::with_isa(&src, m, k, 0, k, isa);
            let mut out = vec![0; n * a.mp];
            gemm_i8(&a, &x, k, n, &mut out);
            assert_eq!(out, want, "{isa:?}");
        }
    }

    #[test]
    fn gemm_i8_n_zero() {
        let a = PackedI8::new(&[1, 2, 3, 4], 2, 2, 0, 2);
        let mut out = vec![];
        gemm_i8(&a, &[], 2, 0, &mut out);
        gemm_i8_into(&a, &[], 2, 0, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn isa_override_is_safe() {
        // unknown -> auto, with a warning
        let (i, w) = resolve_isa(Some("bogus"));
        assert_eq!(i, Isa::detect());
        assert!(w.is_some());
        assert_eq!(resolve_isa(None), (Isa::detect(), None));
        assert_eq!(resolve_isa(Some("auto")).0, Isa::detect());
        assert_eq!(resolve_isa(Some("scalar")), (Isa::Scalar, None));
        for (s, want) in [
            ("avx2", Isa::Avx2),
            ("vnni", Isa::Vnni512),
            ("avxvnni", Isa::AvxVnni),
            ("neon", Isa::Neon),
            ("dotprod", Isa::NeonDot),
            ("i8mm", Isa::I8mm),
        ] {
            let (i, w) = resolve_isa(Some(s));
            assert!(i.available(), "{s} -> {i:?} not available");
            if want.available() {
                assert_eq!((i, w), (want, None));
            } else {
                assert_eq!(i, Isa::detect());
                assert!(w.is_some());
            }
        }
        // packing with an ISA the CPU lacks falls back to scalar and gives the correct result
        for isa in ALL {
            let a = PackedI8::with_isa(&[1, -2, 3, -4, 5, 6], 2, 3, 0, 3, isa);
            assert!(a.isa().available());
            let mut out = vec![0; a.mp];
            gemm_i8(&a, &[1, 1, 1], 3, 1, &mut out);
            assert_eq!(&out[..2], &[2, 7]);
        }
    }

    /// The variants Tesseract can select on this architecture
    fn kinds() -> Vec<DotKind> {
        if cfg!(target_arch = "aarch64") {
            vec![DotKind::Neon, DotKind::Generic]
        } else {
            vec![
                DotKind::Generic,
                DotKind::Sse,
                DotKind::Avx,
                DotKind::Fma,
                DotKind::Avx512,
            ]
        }
    }

    #[test]
    fn gemm_f32_simd_matches_emulation() {
        // The SIMD kernel of each variant (if the CPU supports it; on x86 CI AVX/FMA/AVX-512 run) is bit-exact
        // with the scalar emulation. k: multiples of 16/8/4 and all tail lengths.
        let mut rng = Rng(99);
        for kind in kinds() {
            let mut ran_simd = false;
            for &m in &[1usize, 3, 4, 5, 8, 13] {
                for &k in &[
                    1usize, 3, 4, 5, 7, 8, 9, 12, 15, 16, 17, 23, 31, 32, 33, 48, 99, 111,
                ] {
                    for &n in &[1usize, 2, 3, 5, 8, 9] {
                        let src: Vec<f32> = (0..m * (k + 2)).map(|_| rng.f32()).collect();
                        let a = PackedF32::new(&src, m, k + 2, 1, k);
                        let mut x = vec![0f32; n * a.kp];
                        for j in 0..n {
                            for c in 0..k {
                                x[j * a.kp + c] = rng.f32();
                            }
                        }
                        let mut got = vec![0f32; n * m];
                        gemm_f32_with(kind, true, &a, &x, n, &mut got);
                        ran_simd |= kind.simd_available();
                        for j in 0..n {
                            for r in 0..m {
                                let w = &src[r * (k + 2) + 1..r * (k + 2) + 1 + k];
                                let xv = &x[j * a.kp..j * a.kp + k];
                                let want = dot_ref(kind, w, xv);
                                assert_eq!(
                                    got[j * m + r].to_bits(),
                                    want.to_bits(),
                                    "{kind:?} m={m} k={k} n={n} r={r} j={j}"
                                );
                                let e: f64 =
                                    w.iter().zip(xv).map(|(a, b)| *a as f64 * *b as f64).sum();
                                assert!(
                                    (want as f64 - e).abs() < 1e-4,
                                    "{kind:?} k={k}: {want} vs {e}"
                                );
                            }
                        }
                    }
                }
            }
            eprintln!(
                "  {kind:?}: SIMD {}",
                if ran_simd {
                    "checked"
                } else {
                    "not available on this CPU (emulation only)"
                }
            );
        }
    }

    #[test]
    fn dot_kind_tesseract_selection() {
        let d = DotKind::detect();
        if cfg!(target_arch = "aarch64") {
            assert_eq!(d, DotKind::Neon);
        }
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx512f") {
            assert_eq!(d, DotKind::Avx512);
        } else if is_x86_feature_detected!("avx") {
            assert_eq!(d, DotKind::Avx);
        }
        if std::env::var_os("TESSEROXIDE_DOTPRODUCT").is_none() {
            assert_eq!(dot_kind(), d);
        }
        assert_eq!(
            DotKind::parse("avx2"),
            if cfg!(target_arch = "aarch64") {
                None
            } else {
                Some(DotKind::Avx)
            }
        );
        assert_eq!(
            DotKind::parse("neon").is_some(),
            cfg!(target_arch = "aarch64")
        );
        assert_eq!(DotKind::parse("native"), None);
    }

    fn uv(n: usize) -> (Vec<f32>, Vec<f32>) {
        let u = (0..n)
            .map(|i| 0.3 + i as f32 * 1.7e-3 + (i % 3) as f32 * 0.11)
            .collect();
        let v = (0..n)
            .map(|i| 0.9 - i as f32 * 3.1e-3 - (i % 5) as f32 * 0.07)
            .collect();
        (u, v)
    }

    #[test]
    fn dot_tess_neon_order() {
        // k=15: 8-wide body (lane l: u[l], u[l+8]... fma) + ((a0+a1)+(a2+a3)) + ((a4+a5)+(a6+a7))
        // + group of 4 tail (clang: fmul+fadd, GCC: fmadd) + 3 elements (fmadd)
        let (u, v) = uv(15);
        let mut acc = [0f32; 8];
        for c in 0..8 {
            acc[c] = u[c].mul_add(v[c], acc[c]);
        }
        let mut t =
            ((acc[0] + acc[1]) + (acc[2] + acc[3])) + ((acc[4] + acc[5]) + (acc[6] + acc[7]));
        for c in 8..12 {
            t = if crate::act::fused(Site::NeonDotTail4) {
                u[c].mul_add(v[c], t)
            } else {
                t + u[c] * v[c]
            };
        }
        for c in 12..15 {
            t = if crate::act::fused(Site::NeonDotTail) {
                u[c].mul_add(v[c], t)
            } else {
                t + u[c] * v[c]
            };
        }
        assert_eq!(dot_tess_neon(&u, &v).to_bits(), t.to_bits());
        if cfg!(target_arch = "aarch64") {
            let a = PackedF32::new(&u, 1, 15, 0, 15);
            let mut x = v.clone();
            x.resize(a.kp, 0.0);
            let mut out = [0f32; 1];
            gemm_f32_with(DotKind::Neon, true, &a, &x, 1, &mut out);
            assert_eq!(out[0].to_bits(), t.to_bits());
        }
    }

    #[test]
    fn dot_tess_x86_orderings() {
        // dotproductavx.cpp: 8 lanes mul+add, tmp[0]+...+tmp[7], separate tail
        let (u, v) = uv(21);
        let mut t = [0f32; 8];
        for c in 0..16 {
            t[c % 8] += u[c] * v[c];
        }
        let mut r = t.iter().skip(1).fold(t[0], |s, &x| s + x);
        for c in 16..21 {
            r += u[c] * v[c];
        }
        assert_eq!(dot_tess_avx(&u, &v).to_bits(), r.to_bits());

        // Tail shapes (disassembly of dotproductfma.cpp / dotproductavx512.cpp, see X86Tail):
        // the number of leading tail elements that are NOT contracted, per mode, rem = 0..15.
        let unfused = |mode: X86Tail, fma: bool, rem: usize| -> usize {
            match mode {
                X86Tail::Fused => 0,
                X86Tail::Unfused => rem,
                X86Tail::GccO3 if fma => rem / 4 * 4, // 8-block (+ 4-block)
                X86Tail::GccO3 => {
                    if rem >= 8 {
                        8
                    } else {
                        0
                    }
                }
            }
        };
        for mode in [X86Tail::Fused, X86Tail::GccO3, X86Tail::Unfused] {
            for rem in 0..16 {
                let n = 32 + rem;
                let (u, v) = uv(n);
                let tail = |mut r: f32, nu: usize| {
                    for c in 32..n {
                        r = if c < 32 + nu {
                            r + u[c] * v[c]
                        } else {
                            u[c].mul_add(v[c], r)
                        };
                    }
                    r
                };
                // dotproductfma.cpp: t0 <- block[0..8], t1 <- block[8..16] (fma); hadd(t0,t1) order; tail
                let (mut t0, mut t1) = ([0f32; 8], [0f32; 8]);
                for b in 0..2 {
                    for l in 0..8 {
                        t0[l] = u[16 * b + l].mul_add(v[16 * b + l], t0[l]);
                        t1[l] = u[16 * b + 8 + l].mul_add(v[16 * b + 8 + l], t1[l]);
                    }
                }
                let h = [
                    t0[0] + t0[1],
                    t0[2] + t0[3],
                    t1[0] + t1[1],
                    t1[2] + t1[3],
                    t0[4] + t0[5],
                    t0[6] + t0[7],
                    t1[4] + t1[5],
                    t1[6] + t1[7],
                ];
                let r = tail(
                    h.iter().skip(1).fold(h[0], |s, &x| s + x),
                    unfused(mode, true, rem),
                );
                assert_eq!(
                    dot_tess_fma_with(mode, &u, &v).to_bits(),
                    r.to_bits(),
                    "fma {mode:?} rem={rem}"
                );

                // dotproductavx512.cpp: 16 lanes fma, (hi+lo) halving tree, tail
                let mut t = [0f32; 16];
                for c in 0..32 {
                    t[c % 16] = u[c].mul_add(v[c], t[c % 16]);
                }
                let a8: Vec<f32> = (0..8).map(|i| t[i] + t[i + 8]).collect();
                let a4: Vec<f32> = (0..4).map(|i| a8[i] + a8[i + 4]).collect();
                let r = tail((a4[0] + a4[2]) + (a4[1] + a4[3]), unfused(mode, false, rem));
                assert_eq!(
                    dot_tess_avx512_with(mode, &u, &v).to_bits(),
                    r.to_bits(),
                    "avx512 {mode:?} rem={rem}"
                );
            }
        }
        // the modes really differ on these inputs (otherwise the test above proves nothing)
        let mut rng = Rng(5);
        let (mut fg, mut gu) = (false, false);
        for _ in 0..500 {
            let u: Vec<f32> = (0..45).map(|_| rng.f32()).collect();
            let v: Vec<f32> = (0..45).map(|_| rng.f32()).collect();
            let r: Vec<u32> = [X86Tail::Fused, X86Tail::GccO3, X86Tail::Unfused]
                .iter()
                .map(|&m| dot_tess_fma_with(m, &u, &v).to_bits())
                .collect();
            fg |= r[0] != r[1];
            gu |= r[1] != r[2];
        }
        assert!(
            fg && gu,
            "tail modes indistinguishable: fused/gcc-o3 {fg}, gcc-o3/unfused {gu}"
        );
        assert_eq!(
            X86Tail::DEFAULT,
            match crate::act::CXX {
                crate::act::Cxx::Clang => X86Tail::Fused,
                crate::act::Cxx::Gcc => X86Tail::GccO3,
                crate::act::Cxx::Msvc => X86Tail::Unfused,
            }
        );
        if std::env::var_os("TESSEROXIDE_X86_DOT_TAIL").is_none() {
            assert_eq!(x86_tail(), X86Tail::DEFAULT);
        }
        assert_eq!(X86Tail::parse("distro"), Some(X86Tail::Unfused));
        assert_eq!(X86Tail::parse("cmake"), Some(X86Tail::GccO3));
        assert_eq!(X86Tail::parse("x"), None);

        // dotproductsse.cpp: first 4 = u*v, then += (4-wide), (s0+s1)+(s2+s3), separate tail
        let (u, v) = uv(14);
        let mut s: Vec<f32> = (0..4).map(|l| u[l] * v[l]).collect();
        for c in 4..12 {
            s[c % 4] += u[c] * v[c];
        }
        let mut r = (s[0] + s[1]) + (s[2] + s[3]);
        for c in 12..14 {
            r += u[c] * v[c];
        }
        assert_eq!(dot_tess_sse(&u, &v).to_bits(), r.to_bits());
        // n < 4: tail only (from zero)
        let (u, v) = uv(3);
        assert_eq!(
            dot_tess_sse(&u, &v).to_bits(),
            ((0.0 + u[0] * v[0]) + u[1] * v[1] + u[2] * v[2]).to_bits()
        );
    }
}
