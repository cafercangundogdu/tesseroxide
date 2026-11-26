// Derived from libjpeg-turbo 3.2.0 (https://github.com/libjpeg-turbo/libjpeg-turbo),
// Zlib: simd/arm/jfdctint-neon.c, simd/arm/jquanti-neon.c, simd/x86_64/jfdctint-sse2.asm,
// simd/x86_64/jquanti-sse2.asm, simd/x86_64/jchuff-sse2.asm
//   Copyright (C) 2020, Arm Limited.
//   Copyright (C) 2020, 2024-2025, D. R. Commander.
//   Copyright (C) 2020-2021, Arm Limited.
//   Copyright (C) 2024-2025, D. R. Commander.
//   Copyright 2009 Pierre Ossman <ossman@cendio.se> for Cendio AB
//   Copyright (C) 2009, 2016, 2020, 2024-2025, D. R. Commander.
//   Copyright (C) 2023, Aliaksiej Kandracienka.
//   Copyright (C) 1999-2006, MIYASAKA Masaru.
//   Copyright (C) 2009, 2016, 2024-2025, D. R. Commander.
//   Copyright (C) 2018, Matthias Räncker.
//   Copyright (C) 2009-2011, 2014-2016, 2019, 2021, 2023-2025, D. R. Commander.
//   Copyright (C) 2015, Matthieu Darbois.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 3.

//! FDCT islow + quantization as libjpeg-turbo 3.2.0 runs them in a SIMD build: ports of
//! `simd/arm/jfdctint-neon.c` + `jquanti-neon.c` (aarch64) and of the `jfdctint-sse2.asm` + `jquanti-sse2.asm`
//! arithmetic (x86-64; the AVX2 versions compute the same lanes). Input: one 8×8 block of `sample - 128`
//! (row-major `DCTELEM`, i16); output: quantized coefficients in natural order.
//!
//! The kernels compute in 16-bit lanes (wrapping adds, `vrshrn` / `packssdw` narrowing) where the C code
//! (`jfdctint.c` + `quantize` in `jcdctmgr.c`) uses wider integers; for 8-bit samples no intermediate leaves the
//! 16-bit range, so all three agree — the tests check the ports against the C formulas on random and extreme
//! blocks.

/// `compute_reciprocal` divisor table of one quantization table (SIMD build layout)
#[derive(Clone)]
pub(super) struct Divisors {
    pub recip: [u16; 64],
    pub corr: [u16; 64],
    /// `1 << (32 - r)` (x86 `pmulhuw` scale)
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
    pub scale: [u16; 64],
    /// `r - 16`
    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    pub shift: [i16; 64],
}

impl Divisors {
    /// From `(recip, corr, r)` triples (`reciprocal` in jpegenc.rs, `r` = total shift)
    pub(super) fn new(d: &[(u32, u32, u32); 64]) -> Divisors {
        Divisors {
            recip: d.map(|x| x.0 as u16),
            corr: d.map(|x| x.1 as u16),
            scale: d.map(|x| (1u32 << (32 - x.2)) as u16),
            shift: d.map(|x| x.2 as i16 - 16),
        }
    }
}

#[cfg(target_arch = "aarch64")]
pub(super) mod neon {
    use super::Divisors;
    use std::arch::aarch64::*;

    const F_0_298: i16 = 2446;
    const F_0_390: i16 = 3196;
    const F_0_541: i16 = 4433;
    const F_0_765: i16 = 6270;
    const F_0_899: i16 = 7373;
    const F_1_175: i16 = 9633;
    const F_1_501: i16 = 12299;
    const F_1_847: i16 = 15137;
    const F_1_961: i16 = 16069;
    const F_2_053: i16 = 16819;
    const F_2_562: i16 = 20995;
    const F_3_072: i16 = 25172;
    /// `jsimd_fdct_islow_neon_consts`
    const CONSTS: [i16; 12] = [
        F_0_298, -F_0_390, F_0_541, F_0_765, -F_0_899, F_1_175, F_1_501, -F_1_847, -F_1_961,
        F_2_053, -F_2_562, F_3_072,
    ];

    /// One pass (8 lanes): `P2` selects the pass 2 descaling. Returns outputs 0..8.
    #[inline(always)]
    unsafe fn pass<const P2: bool>(c: [int16x8_t; 8]) -> [int16x8_t; 8] {
        unsafe {
            let k0 = vld1_s16(CONSTS.as_ptr());
            let k1 = vld1_s16(CONSTS.as_ptr().add(4));
            let k2 = vld1_s16(CONSTS.as_ptr().add(8));
            let tmp0 = vaddq_s16(c[0], c[7]);
            let tmp7 = vsubq_s16(c[0], c[7]);
            let tmp1 = vaddq_s16(c[1], c[6]);
            let tmp6 = vsubq_s16(c[1], c[6]);
            let tmp2 = vaddq_s16(c[2], c[5]);
            let tmp5 = vsubq_s16(c[2], c[5]);
            let tmp3 = vaddq_s16(c[3], c[4]);
            let tmp4 = vsubq_s16(c[3], c[4]);
            let tmp10 = vaddq_s16(tmp0, tmp3);
            let tmp13 = vsubq_s16(tmp0, tmp3);
            let tmp11 = vaddq_s16(tmp1, tmp2);
            let tmp12 = vsubq_s16(tmp1, tmp2);
            let (o0, o4) = if P2 {
                (
                    vrshrq_n_s16::<2>(vaddq_s16(tmp10, tmp11)),
                    vrshrq_n_s16::<2>(vsubq_s16(tmp10, tmp11)),
                )
            } else {
                (
                    vshlq_n_s16::<2>(vaddq_s16(tmp10, tmp11)),
                    vshlq_n_s16::<2>(vsubq_s16(tmp10, tmp11)),
                )
            };
            let n = |l: int32x4_t, h: int32x4_t| {
                if P2 {
                    vcombine_s16(vrshrn_n_s32::<15>(l), vrshrn_n_s32::<15>(h))
                } else {
                    vcombine_s16(vrshrn_n_s32::<11>(l), vrshrn_n_s32::<11>(h))
                }
            };
            let lo = vget_low_s16;
            let hi = vget_high_s16;
            let t1213 = vaddq_s16(tmp12, tmp13);
            let z1_l = vmull_lane_s16::<2>(lo(t1213), k0);
            let z1_h = vmull_lane_s16::<2>(hi(t1213), k0);
            let o2 = n(
                vmlal_lane_s16::<3>(z1_l, lo(tmp13), k0),
                vmlal_lane_s16::<3>(z1_h, hi(tmp13), k0),
            );
            let o6 = n(
                vmlal_lane_s16::<3>(z1_l, lo(tmp12), k1),
                vmlal_lane_s16::<3>(z1_h, hi(tmp12), k1),
            );
            let z1 = vaddq_s16(tmp4, tmp7);
            let z2 = vaddq_s16(tmp5, tmp6);
            let z3 = vaddq_s16(tmp4, tmp6);
            let z4 = vaddq_s16(tmp5, tmp7);
            let z5_l = vmlal_lane_s16::<1>(vmull_lane_s16::<1>(lo(z3), k1), lo(z4), k1);
            let z5_h = vmlal_lane_s16::<1>(vmull_lane_s16::<1>(hi(z3), k1), hi(z4), k1);
            let t4_l = vmull_lane_s16::<0>(lo(tmp4), k0);
            let t4_h = vmull_lane_s16::<0>(hi(tmp4), k0);
            let t5_l = vmull_lane_s16::<1>(lo(tmp5), k2);
            let t5_h = vmull_lane_s16::<1>(hi(tmp5), k2);
            let t6_l = vmull_lane_s16::<3>(lo(tmp6), k2);
            let t6_h = vmull_lane_s16::<3>(hi(tmp6), k2);
            let t7_l = vmull_lane_s16::<2>(lo(tmp7), k1);
            let t7_h = vmull_lane_s16::<2>(hi(tmp7), k1);
            let z1_l = vmull_lane_s16::<0>(lo(z1), k1);
            let z1_h = vmull_lane_s16::<0>(hi(z1), k1);
            let z2_l = vmull_lane_s16::<2>(lo(z2), k2);
            let z2_h = vmull_lane_s16::<2>(hi(z2), k2);
            let z3_l = vaddq_s32(vmull_lane_s16::<0>(lo(z3), k2), z5_l);
            let z3_h = vaddq_s32(vmull_lane_s16::<0>(hi(z3), k2), z5_h);
            let z4_l = vaddq_s32(vmull_lane_s16::<1>(lo(z4), k0), z5_l);
            let z4_h = vaddq_s32(vmull_lane_s16::<1>(hi(z4), k0), z5_h);
            let o7 = n(
                vaddq_s32(vaddq_s32(t4_l, z1_l), z3_l),
                vaddq_s32(vaddq_s32(t4_h, z1_h), z3_h),
            );
            let o5 = n(
                vaddq_s32(vaddq_s32(t5_l, z2_l), z4_l),
                vaddq_s32(vaddq_s32(t5_h, z2_h), z4_h),
            );
            let o3 = n(
                vaddq_s32(vaddq_s32(t6_l, z2_l), z3_l),
                vaddq_s32(vaddq_s32(t6_h, z2_h), z3_h),
            );
            let o1 = n(
                vaddq_s32(vaddq_s32(t7_l, z1_l), z4_l),
                vaddq_s32(vaddq_s32(t7_h, z1_h), z4_h),
            );
            [o0, o1, o2, o3, o4, o5, o6, o7]
        }
    }

    /// `vqtbl4q` byte indices of the zigzag order (`jsimd_huff_encode_one_block_neon` reorders the same way):
    /// for zigzag row `j` (8 coefficients), byte indices into coefficients 0-31 (`LO`) and 32-63 (`HI`);
    /// 255 (= 0 from the table lookup) where the coefficient lives in the other half
    const ZZ_IDX: ([u8; 128], [u8; 128]) = {
        let nat: [u8; 64] = [
            0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34,
            27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37,
            44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
        ];
        let (mut lo, mut hi) = ([255u8; 128], [255u8; 128]);
        let mut i = 0;
        while i < 64 {
            let n = nat[i];
            if n < 32 {
                lo[2 * i] = 2 * n;
                lo[2 * i + 1] = 2 * n + 1;
            } else {
                hi[2 * i] = 2 * (n - 32);
                hi[2 * i + 1] = 2 * (n - 32) + 1;
            }
            i += 1;
        }
        (lo, hi)
    };

    /// Zigzag reordering by table lookups and the nonzero bit mask (bit `i` = `zz[i] != 0`)
    ///
    /// # Safety
    /// NEON (always present on aarch64).
    #[inline(always)]
    pub(crate) unsafe fn zigzag_mask(coef: &[i16; 64]) -> ([i16; 64], u64) {
        unsafe {
            let p = coef.as_ptr() as *const u8;
            let t0 = uint8x16x4_t(
                vld1q_u8(p),
                vld1q_u8(p.add(16)),
                vld1q_u8(p.add(32)),
                vld1q_u8(p.add(48)),
            );
            let t1 = uint8x16x4_t(
                vld1q_u8(p.add(64)),
                vld1q_u8(p.add(80)),
                vld1q_u8(p.add(96)),
                vld1q_u8(p.add(112)),
            );
            let mut zz = [0i16; 64];
            let mut mask = 0u64;
            let bits = vcreate_u8(0x8040_2010_0804_0201);
            for j in 0..8 {
                let lo = vqtbl4q_u8(t0, vld1q_u8(ZZ_IDX.0.as_ptr().add(16 * j)));
                let hi = vqtbl4q_u8(t1, vld1q_u8(ZZ_IDX.1.as_ptr().add(16 * j)));
                let row = vreinterpretq_s16_u8(vorrq_u8(lo, hi));
                vst1q_s16(zz.as_mut_ptr().add(8 * j), row);
                let nz = vmovn_u16(vtstq_s16(row, row));
                mask |= (vaddv_u8(vand_u8(nz, bits)) as u64) << (8 * j);
            }
            (zz, mask)
        }
    }

    /// `jsimd_fdct_islow_neon` + `jsimd_quantize_neon`
    ///
    /// # Safety
    /// NEON (always present on aarch64).
    #[inline(always)]
    pub(crate) unsafe fn fdct_quant(data: &[i16; 64], dv: &Divisors, out: &mut [i16; 64]) {
        unsafe {
            let r0123 = vld4q_s16(data.as_ptr());
            let r4567 = vld4q_s16(data.as_ptr().add(32));
            let c04 = vuzpq_s16(r0123.0, r4567.0);
            let c15 = vuzpq_s16(r0123.1, r4567.1);
            let c26 = vuzpq_s16(r0123.2, r4567.2);
            let c37 = vuzpq_s16(r0123.3, r4567.3);
            let col = pass::<false>([c04.0, c15.0, c26.0, c37.0, c04.1, c15.1, c26.1, c37.1]);
            // transpose (vtrn/vzip as in libjpeg-turbo)
            let c01 = vtrnq_s16(col[0], col[1]);
            let c23 = vtrnq_s16(col[2], col[3]);
            let c45 = vtrnq_s16(col[4], col[5]);
            let c67 = vtrnq_s16(col[6], col[7]);
            let r = vreinterpretq_s32_s16;
            let c0145_l = vtrnq_s32(r(c01.0), r(c45.0));
            let c0145_h = vtrnq_s32(r(c01.1), r(c45.1));
            let c2367_l = vtrnq_s32(r(c23.0), r(c67.0));
            let c2367_h = vtrnq_s32(r(c23.1), r(c67.1));
            let r04 = vzipq_s32(c0145_l.0, c2367_l.0);
            let r15 = vzipq_s32(c0145_h.0, c2367_h.0);
            let r26 = vzipq_s32(c0145_l.1, c2367_l.1);
            let r37 = vzipq_s32(c0145_h.1, c2367_h.1);
            let s = vreinterpretq_s16_s32;
            let rows = pass::<true>([
                s(r04.0),
                s(r15.0),
                s(r26.0),
                s(r37.0),
                s(r04.1),
                s(r15.1),
                s(r26.1),
                s(r37.1),
            ]);
            for (k, row) in rows.iter().enumerate() {
                let recip = vld1q_u16(dv.recip.as_ptr().add(k * 8));
                let corr = vld1q_u16(dv.corr.as_ptr().add(k * 8));
                let shift = vld1q_s16(dv.shift.as_ptr().add(k * 8));
                let sign = vshrq_n_s16::<15>(*row);
                let a = vaddq_u16(vreinterpretq_u16_s16(vabsq_s16(*row)), corr);
                let pl = vreinterpretq_s32_u32(vmull_u16(vget_low_u16(a), vget_low_u16(recip)));
                let ph = vreinterpretq_s32_u32(vmull_u16(vget_high_u16(a), vget_high_u16(recip)));
                let q = vcombine_s16(vshrn_n_s32::<16>(pl), vshrn_n_s32::<16>(ph));
                let q =
                    vreinterpretq_s16_u16(vshlq_u16(vreinterpretq_u16_s16(q), vnegq_s16(shift)));
                let q = vsubq_s16(veorq_s16(q, sign), sign);
                vst1q_s16(out.as_mut_ptr().add(k * 8), q);
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
pub(super) mod sse2 {
    use super::Divisors;
    use std::arch::x86_64::*;

    const F_0_298: i32 = 2446;
    const F_0_390: i32 = 3196;
    const F_0_541: i32 = 4433;
    const F_0_765: i32 = 6270;
    const F_0_899: i32 = 7373;
    const F_1_175: i32 = 9633;
    const F_1_501: i32 = 12299;
    const F_1_847: i32 = 15137;
    const F_1_961: i32 = 16069;
    const F_2_053: i32 = 16819;
    const F_2_562: i32 = 20995;
    const F_3_072: i32 = 25172;

    #[inline(always)]
    unsafe fn pair(a: i32, b: i32) -> __m128i {
        unsafe { _mm_set1_epi32(((b as u32) << 16 | (a as u16 as u32)) as i32) }
    }

    /// One pass of `jsimd_fdct_islow_sse2` on 8 lanes (inputs `data0..7`), outputs `data0..7`.
    #[inline(always)]
    unsafe fn pass<const P2: bool>(d: [__m128i; 8]) -> [__m128i; 8] {
        unsafe {
            let tmp6 = _mm_sub_epi16(d[1], d[6]);
            let tmp7 = _mm_sub_epi16(d[0], d[7]);
            let tmp1 = _mm_add_epi16(d[1], d[6]);
            let tmp0 = _mm_add_epi16(d[0], d[7]);
            let tmp3 = _mm_add_epi16(d[3], d[4]);
            let tmp2 = _mm_add_epi16(d[2], d[5]);
            let tmp4 = _mm_sub_epi16(d[3], d[4]);
            let tmp5 = _mm_sub_epi16(d[2], d[5]);
            let tmp10 = _mm_add_epi16(tmp0, tmp3);
            let tmp11 = _mm_add_epi16(tmp1, tmp2);
            let tmp13 = _mm_sub_epi16(tmp0, tmp3);
            let tmp12 = _mm_sub_epi16(tmp1, tmp2);
            let (o0, o4) = if P2 {
                let two = _mm_set1_epi16(2);
                (
                    _mm_srai_epi16::<2>(_mm_add_epi16(_mm_add_epi16(tmp10, tmp11), two)),
                    _mm_srai_epi16::<2>(_mm_add_epi16(_mm_sub_epi16(tmp10, tmp11), two)),
                )
            } else {
                (
                    _mm_slli_epi16::<2>(_mm_add_epi16(tmp10, tmp11)),
                    _mm_slli_epi16::<2>(_mm_sub_epi16(tmp10, tmp11)),
                )
            };
            let desc = |l: __m128i, h: __m128i| {
                if P2 {
                    let r = _mm_set1_epi32(1 << 14);
                    _mm_packs_epi32(
                        _mm_srai_epi32::<15>(_mm_add_epi32(l, r)),
                        _mm_srai_epi32::<15>(_mm_add_epi32(h, r)),
                    )
                } else {
                    let r = _mm_set1_epi32(1 << 10);
                    _mm_packs_epi32(
                        _mm_srai_epi32::<11>(_mm_add_epi32(l, r)),
                        _mm_srai_epi32::<11>(_mm_add_epi32(h, r)),
                    )
                }
            };
            let (l, h) = (
                _mm_unpacklo_epi16(tmp13, tmp12),
                _mm_unpackhi_epi16(tmp13, tmp12),
            );
            let (k2, k6) = (
                pair(F_0_541 + F_0_765, F_0_541),
                pair(F_0_541, F_0_541 - F_1_847),
            );
            let o2 = desc(_mm_madd_epi16(l, k2), _mm_madd_epi16(h, k2));
            let o6 = desc(_mm_madd_epi16(l, k6), _mm_madd_epi16(h, k6));
            let z3 = _mm_add_epi16(tmp4, tmp6);
            let z4 = _mm_add_epi16(tmp5, tmp7);
            let (l, h) = (_mm_unpacklo_epi16(z3, z4), _mm_unpackhi_epi16(z3, z4));
            let (kz3, kz4) = (
                pair(F_1_175 - F_1_961, F_1_175),
                pair(F_1_175, F_1_175 - F_0_390),
            );
            let (z3l, z3h) = (_mm_madd_epi16(l, kz3), _mm_madd_epi16(h, kz3));
            let (z4l, z4h) = (_mm_madd_epi16(l, kz4), _mm_madd_epi16(h, kz4));
            let (l, h) = (
                _mm_unpacklo_epi16(tmp4, tmp7),
                _mm_unpackhi_epi16(tmp4, tmp7),
            );
            let (k4, k7) = (
                pair(F_0_298 - F_0_899, -F_0_899),
                pair(-F_0_899, F_1_501 - F_0_899),
            );
            let o7 = desc(
                _mm_add_epi32(_mm_madd_epi16(l, k4), z3l),
                _mm_add_epi32(_mm_madd_epi16(h, k4), z3h),
            );
            let o1 = desc(
                _mm_add_epi32(_mm_madd_epi16(l, k7), z4l),
                _mm_add_epi32(_mm_madd_epi16(h, k7), z4h),
            );
            let (l, h) = (
                _mm_unpacklo_epi16(tmp5, tmp6),
                _mm_unpackhi_epi16(tmp5, tmp6),
            );
            let (k5, k6_) = (
                pair(F_2_053 - F_2_562, -F_2_562),
                pair(-F_2_562, F_3_072 - F_2_562),
            );
            let o5 = desc(
                _mm_add_epi32(_mm_madd_epi16(l, k5), z4l),
                _mm_add_epi32(_mm_madd_epi16(h, k5), z4h),
            );
            let o3 = desc(
                _mm_add_epi32(_mm_madd_epi16(l, k6_), z3l),
                _mm_add_epi32(_mm_madd_epi16(h, k6_), z3h),
            );
            [o0, o1, o2, o3, o4, o5, o6, o7]
        }
    }

    /// 8×8 transpose of 16-bit lanes
    #[inline(always)]
    unsafe fn transpose(x: &[__m128i; 8]) -> [__m128i; 8] {
        unsafe {
            let a: [__m128i; 8] = std::array::from_fn(|i| {
                let (p, q) = (x[(i / 2) * 2], x[(i / 2) * 2 + 1]);
                if i % 2 == 0 {
                    _mm_unpacklo_epi16(p, q)
                } else {
                    _mm_unpackhi_epi16(p, q)
                }
            });
            // a0 = 00 10 01 11 02 12 03 13, a1 = 04 14 ..., a2 = 20 30 21 31 ..., a3 = 24 34 ...
            let b0 = _mm_unpacklo_epi32(a[0], a[2]);
            let b1 = _mm_unpackhi_epi32(a[0], a[2]);
            let b2 = _mm_unpacklo_epi32(a[1], a[3]);
            let b3 = _mm_unpackhi_epi32(a[1], a[3]);
            let b4 = _mm_unpacklo_epi32(a[4], a[6]);
            let b5 = _mm_unpackhi_epi32(a[4], a[6]);
            let b6 = _mm_unpacklo_epi32(a[5], a[7]);
            let b7 = _mm_unpackhi_epi32(a[5], a[7]);
            [
                _mm_unpacklo_epi64(b0, b4),
                _mm_unpackhi_epi64(b0, b4),
                _mm_unpacklo_epi64(b1, b5),
                _mm_unpackhi_epi64(b1, b5),
                _mm_unpacklo_epi64(b2, b6),
                _mm_unpackhi_epi64(b2, b6),
                _mm_unpacklo_epi64(b3, b7),
                _mm_unpackhi_epi64(b3, b7),
            ]
        }
    }

    /// Bit mask of the nonzero coefficients (bit `i` = `zz[i] != 0`; `pcmpeqw` + `pmovmskb` as in
    /// `jchuff-sse2.asm`)
    ///
    /// # Safety
    /// SSE2 (x86-64 baseline).
    #[inline(always)]
    pub(crate) unsafe fn nonzero_mask(zz: &[i16; 64]) -> u64 {
        unsafe {
            let zero = _mm_setzero_si128();
            let mut m = 0u64;
            for j in 0..4 {
                let a = _mm_loadu_si128(zz.as_ptr().add(16 * j) as *const __m128i);
                let b = _mm_loadu_si128(zz.as_ptr().add(16 * j + 8) as *const __m128i);
                let eq = _mm_packs_epi16(_mm_cmpeq_epi16(a, zero), _mm_cmpeq_epi16(b, zero));
                m |= ((!_mm_movemask_epi8(eq) as u32 & 0xffff) as u64) << (16 * j);
            }
            m
        }
    }

    /// `jsimd_fdct_islow_sse2` + `jsimd_quantize_sse2`
    ///
    /// # Safety
    /// SSE2 (x86-64 baseline).
    #[inline(always)]
    pub(crate) unsafe fn fdct_quant(data: &[i16; 64], dv: &Divisors, out: &mut [i16; 64]) {
        unsafe {
            let rows: [__m128i; 8] =
                std::array::from_fn(
                    |k| _mm_loadu_si128(data.as_ptr().add(k * 8) as *const __m128i),
                );
            // pass 1 on rows: lanes = rows after the transpose (data_j = column j)
            let p1 = pass::<false>(transpose(&rows));
            // pass 2 on columns: lanes = columns (data_k = row k of the pass 1 output)
            let p2 = pass::<true>(transpose(&p1));
            for (k, v) in p2.iter().enumerate() {
                let ld = |a: &[u16; 64]| _mm_loadu_si128(a.as_ptr().add(k * 8) as *const __m128i);
                let sign = _mm_srai_epi16::<15>(*v);
                let a = _mm_sub_epi16(_mm_xor_si128(*v, sign), sign);
                let a = _mm_add_epi16(a, ld(&dv.corr));
                let a = _mm_mulhi_epu16(a, ld(&dv.recip));
                let a = _mm_mulhi_epu16(a, ld(&dv.scale));
                let q = _mm_sub_epi16(_mm_xor_si128(a, sign), sign);
                _mm_storeu_si128(out.as_mut_ptr().add(k * 8) as *mut __m128i, q);
            }
        }
    }
}
