// Derived from libjpeg-turbo 3.2.0 (https://github.com/libjpeg-turbo/libjpeg-turbo),
// IJG License (C code), Zlib (SIMD code): src/jidctint.c, simd/arm/jidctint-neon.c,
// simd/x86_64/jidctint-sse2.asm, simd/x86_64/jidctint-avx2.asm
//   Copyright (C) 1991-1998, Thomas G. Lane.
//   Copyright (C) 2015, 2020, 2022, 2026, D. R. Commander.
//   Copyright (C) 2020, Arm Limited.
//   Copyright (C) 2020, 2024-2025, D. R. Commander.
//   Copyright 2009 Pierre Ossman <ossman@cendio.se> for Cendio AB
//   Copyright (C) 2009, 2016, 2020, 2024-2025, D. R. Commander.
//   Copyright (C) 2018, Matthias Räncker.
//   Copyright (C) 2023, Aliaksiej Kandracienka.
//   Copyright (C) 1999-2006, MIYASAKA Masaru.
//   Copyright (C) 2009, 2016, 2018, 2020, 2024-2025, D. R. Commander.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 3.

//! `jpeg_idct_islow` as libjpeg-turbo 3.2.0 actually runs it on each platform.
//!
//! libjpeg-turbo always uses its SIMD IDCT where one exists (`jsimd_can_idct_islow`): Arm Neon on aarch64
//! (`simd/arm/jidctint-neon.c`), SSE2/AVX2 on x86-64 (`simd/x86_64/jidctint-{sse2,avx2}.asm`). For valid
//! data these are bit-identical to the C code (`jidctint.c`), but they compute in 16-bit lanes, so for extreme
//! (corrupt or hand-made) coefficients they differ from C and from each other:
//!
//! - dequantization `coef * quant` is a wrapping 16-bit multiply (`vmul_s16` / `pmullw`; also the quantization
//!   table is `short` in SIMD builds), and `in0 ± in4`, `in7 + in3`, `in5 + in1` are wrapping 16-bit adds;
//! - Neon: pass 1 narrows with `vrshrn` (exact rounding, then truncation to 16 bits); pass 2 takes the high half of
//!   the 32-bit sums (`vaddhn`), then `vqrshrn` by 2 (saturating to i8) and adds 128;
//! - x86: rounding is a wrapping 32-bit add followed by `psrad` and `packssdw` (saturation to i16); pass 2 is
//!   saturated to i16 then to i8 (`packsswb`) and 128 is added. When rows 1-7 of the whole block are zero, pass 1
//!   takes a shortcut that wraps `dc << 2` to 16 bits instead of saturating it.
//!
//! The C range limit (`& 1023` wrap-around table) is replaced by saturation in both SIMD versions.
//! [`model`] is the scalar specification of both SIMD variants; the kernels here ([`neon`], [`sse2`], [`avx2`])
//! are ports of the libjpeg-turbo code and are tested bit-for-bit against it. Other targets use the C version
//! (`idct_islow` in `jpeg.rs`).

/// `jidctint.c` constants (CONST_BITS = 13)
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

/// Which SIMD flavour of `jpeg_idct_islow` libjpeg-turbo uses on this platform
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sem {
    /// aarch64 (`jidctint-neon.c`)
    Neon,
    /// x86-64 (`jidctint-sse2.asm` / `jidctint-avx2.asm`, identical arithmetic)
    X86,
}

/// Scalar specification of the libjpeg-turbo SIMD IDCT (`sem`): `out[r * stride + c]`.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) mod model {
    use super::*;

    #[inline]
    fn w16(v: i32) -> i32 {
        v as i16 as i32
    }
    #[inline]
    fn sat16(v: i32) -> i32 {
        v.clamp(i16::MIN as i32, i16::MAX as i32)
    }

    /// One 1-D pass on 16-bit inputs; the eight 32-bit (wrapping) sums before descaling, outputs 0..8.
    /// The grouping of the products follows libjpeg-turbo (`vmull/vmlal`, `pmaddwd` pairs); in wrapping 32-bit
    /// arithmetic the grouping does not change the result.
    pub(crate) fn pass(x: [i32; 8]) -> [i32; 8] {
        let m = |a: i32, k: i32| a.wrapping_mul(k);
        let (z2, z3) = (x[2], x[6]);
        let tmp2 = m(z2, F_0_541).wrapping_add(m(z3, F_0_541 - F_1_847));
        let tmp3 = m(z2, F_0_541 + F_0_765).wrapping_add(m(z3, F_0_541));
        let tmp0 = w16(x[0] + x[4]) << 13;
        let tmp1 = w16(x[0] - x[4]) << 13;
        let (tmp10, tmp13) = (tmp0.wrapping_add(tmp3), tmp0.wrapping_sub(tmp3));
        let (tmp11, tmp12) = (tmp1.wrapping_add(tmp2), tmp1.wrapping_sub(tmp2));
        let (z3s, z4s) = (w16(x[7] + x[3]), w16(x[5] + x[1]));
        let z3 = m(z3s, F_1_175 - F_1_961).wrapping_add(m(z4s, F_1_175));
        let z4 = m(z3s, F_1_175).wrapping_add(m(z4s, F_1_175 - F_0_390));
        let t0 = m(x[7], F_0_298 - F_0_899)
            .wrapping_sub(m(x[1], F_0_899))
            .wrapping_add(z3);
        let t1 = m(x[5], F_2_053 - F_2_562)
            .wrapping_sub(m(x[3], F_2_562))
            .wrapping_add(z4);
        let t2 = m(x[3], F_3_072 - F_2_562)
            .wrapping_sub(m(x[5], F_2_562))
            .wrapping_add(z3);
        let t3 = m(x[1], F_1_501 - F_0_899)
            .wrapping_sub(m(x[7], F_0_899))
            .wrapping_add(z4);
        [
            tmp10.wrapping_add(t3),
            tmp11.wrapping_add(t2),
            tmp12.wrapping_add(t1),
            tmp13.wrapping_add(t0),
            tmp13.wrapping_sub(t0),
            tmp12.wrapping_sub(t1),
            tmp11.wrapping_sub(t2),
            tmp10.wrapping_sub(t3),
        ]
    }

    pub(crate) fn idct(coef: &[i16; 64], q: &[i16; 64], out: &mut [u8], stride: usize, sem: Sem) {
        let mut ws = [[0i32; 8]; 8]; // ws[row][col]
        let dc_only = coef[8..].iter().all(|&c| c == 0);
        for c in 0..8 {
            let d: [i32; 8] =
                std::array::from_fn(|k| coef[k * 8 + c].wrapping_mul(q[k * 8 + c]) as i32);
            if sem == Sem::X86 && dc_only {
                for row in ws.iter_mut() {
                    row[c] = w16(d[0] << 2);
                }
                continue;
            }
            let v = pass(d);
            for k in 0..8 {
                ws[k][c] = match sem {
                    Sem::Neon => w16(((v[k] as i64 + 1024) >> 11) as i32),
                    Sem::X86 => sat16(v[k].wrapping_add(1024) >> 11),
                };
            }
        }
        for (r, row) in ws.iter().enumerate() {
            let v = pass(*row);
            for k in 0..8 {
                let s = match sem {
                    Sem::Neon => ((((v[k] >> 16) + 2) >> 2).clamp(-128, 127)) as i8,
                    Sem::X86 => sat16(v[k].wrapping_add(1 << 17) >> 18).clamp(-128, 127) as i8,
                };
                out[r * stride + k] = (s as u8).wrapping_add(128);
            }
        }
    }
}

/// libjpeg-turbo `jsimd_idct_islow_neon`, ported intrinsic by intrinsic.
#[cfg(target_arch = "aarch64")]
pub(super) mod neon {
    use super::*;
    use std::arch::aarch64::*;

    /// `jsimd_idct_islow_neon_consts` as three d-registers
    const CONSTS: [i16; 12] = [
        F_0_899 as i16,
        F_0_541 as i16,
        F_2_562 as i16,
        (F_0_298 - F_0_899) as i16,
        (F_1_501 - F_0_899) as i16,
        (F_2_053 - F_2_562) as i16,
        (F_0_541 + F_0_765) as i16,
        F_1_175 as i16,
        (F_1_175 - F_0_390) as i16,
        (F_0_541 - F_1_847) as i16,
        (F_3_072 - F_2_562) as i16,
        (F_1_175 - F_1_961) as i16,
    ];

    #[inline(always)]
    unsafe fn consts() -> (int16x4_t, int16x4_t, int16x4_t) {
        unsafe {
            (
                vld1_s16(CONSTS.as_ptr()),
                vld1_s16(CONSTS.as_ptr().add(4)),
                vld1_s16(CONSTS.as_ptr().add(8)),
            )
        }
    }

    /// Dequantization + IDCT of one block; `out` row `r` starts at `out + r * stride` (8 bytes each).
    ///
    /// # Safety
    /// `coef`/`q` point to 64 values, `out` to 8 rows of 8 bytes at `stride`.
    #[inline(always)]
    pub(crate) unsafe fn idct(coef: *const i16, q: *const i16, out: *mut u8, stride: usize) {
        unsafe {
            let mut wl = [0i16; 32];
            let mut wr = [0i16; 32];
            let (wl, wr) = (wl.as_mut_ptr(), wr.as_mut_ptr());
            let row = |k: usize, o: usize| vld1_s16(coef.add(k * 8 + o));
            let qr = |k: usize, o: usize| vld1_s16(q.add(k * 8 + o));
            let bits = |v: int16x4_t| vget_lane_s64::<0>(vreinterpret_s64_s16(v));

            // left 4x8 half
            let r: [int16x4_t; 8] = std::array::from_fn(|k| row(k, 0));
            let qv: [int16x4_t; 8] = std::array::from_fn(|k| qr(k, 0));
            let mut bm = vorr_s16(vorr_s16(vorr_s16(r[7], r[6]), r[5]), r[4]);
            if bits(bm) == 0 {
                bm = vorr_s16(vorr_s16(vorr_s16(bm, r[3]), r[2]), r[1]);
                if bits(bm) == 0 {
                    let dc = vshl_n_s16::<2>(vmul_s16(r[0], qv[0]));
                    let quad = int16x4x4_t(dc, dc, dc, dc);
                    vst4_s16(wl, quad);
                    vst4_s16(wr, quad);
                } else {
                    pass1_sparse(&r, &qv, wl, wr);
                }
            } else {
                pass1_regular(&r, &qv, wl, wr);
            }

            // right 4x8 half
            let r: [int16x4_t; 8] = std::array::from_fn(|k| row(k, 4));
            let qv: [int16x4_t; 8] = std::array::from_fn(|k| qr(k, 4));
            let mut bm = vorr_s16(vorr_s16(vorr_s16(r[7], r[6]), r[5]), r[4]);
            let rows_4567 = bits(bm);
            bm = vorr_s16(vorr_s16(vorr_s16(bm, r[3]), r[2]), r[1]);
            let right_ac = bits(bm);
            let mut right_ac_dc = 1i64;
            if right_ac == 0 {
                right_ac_dc = bits(vorr_s16(bm, r[0]));
                if right_ac_dc != 0 {
                    let dc = vshl_n_s16::<2>(vmul_s16(r[0], qv[0]));
                    let quad = int16x4x4_t(dc, dc, dc, dc);
                    vst4_s16(wl.add(16), quad);
                    vst4_s16(wr.add(16), quad);
                }
            } else if rows_4567 == 0 {
                pass1_sparse(&r, &qv, wl.add(16), wr.add(16));
            } else {
                pass1_regular(&r, &qv, wl.add(16), wr.add(16));
            }

            if right_ac_dc == 0 {
                pass2::<true>(wl, out, stride);
                pass2::<true>(wr, out.add(4 * stride), stride);
            } else {
                pass2::<false>(wl, out, stride);
                pass2::<false>(wr, out.add(4 * stride), stride);
            }
        }
    }

    #[inline(always)]
    unsafe fn store_pass1(
        t: (int32x4_t, int32x4_t, int32x4_t, int32x4_t),
        t10: int32x4_t,
        t11: int32x4_t,
        t12: int32x4_t,
        t13: int32x4_t,
        w1: *mut i16,
        w2: *mut i16,
    ) {
        unsafe {
            let (t0, t1, t2, t3) = t;
            let r0123 = int16x4x4_t(
                vrshrn_n_s32::<11>(vaddq_s32(t10, t3)),
                vrshrn_n_s32::<11>(vaddq_s32(t11, t2)),
                vrshrn_n_s32::<11>(vaddq_s32(t12, t1)),
                vrshrn_n_s32::<11>(vaddq_s32(t13, t0)),
            );
            let r4567 = int16x4x4_t(
                vrshrn_n_s32::<11>(vsubq_s32(t13, t0)),
                vrshrn_n_s32::<11>(vsubq_s32(t12, t1)),
                vrshrn_n_s32::<11>(vsubq_s32(t11, t2)),
                vrshrn_n_s32::<11>(vsubq_s32(t10, t3)),
            );
            vst4_s16(w1, r0123);
            vst4_s16(w2, r4567);
        }
    }

    #[inline(always)]
    unsafe fn pass1_regular(r: &[int16x4_t; 8], q: &[int16x4_t; 8], w1: *mut i16, w2: *mut i16) {
        unsafe {
            let (c0, c1, c2) = consts();
            let z2 = vmul_s16(r[2], q[2]);
            let z3 = vmul_s16(r[6], q[6]);
            let mut tmp2 = vmull_lane_s16::<1>(z2, c0);
            let mut tmp3 = vmull_lane_s16::<2>(z2, c1);
            tmp2 = vmlal_lane_s16::<1>(tmp2, z3, c2);
            tmp3 = vmlal_lane_s16::<1>(tmp3, z3, c0);
            let z2 = vmul_s16(r[0], q[0]);
            let z3 = vmul_s16(r[4], q[4]);
            let tmp0 = vshll_n_s16::<13>(vadd_s16(z2, z3));
            let tmp1 = vshll_n_s16::<13>(vsub_s16(z2, z3));
            let (tmp10, tmp13) = (vaddq_s32(tmp0, tmp3), vsubq_s32(tmp0, tmp3));
            let (tmp11, tmp12) = (vaddq_s32(tmp1, tmp2), vsubq_s32(tmp1, tmp2));
            let t0s = vmul_s16(r[7], q[7]);
            let t1s = vmul_s16(r[5], q[5]);
            let t2s = vmul_s16(r[3], q[3]);
            let t3s = vmul_s16(r[1], q[1]);
            let odd = odd_part(t0s, t1s, t2s, t3s, c0, c1, c2);
            store_pass1(odd, tmp10, tmp11, tmp12, tmp13, w1, w2);
        }
    }

    #[inline(always)]
    unsafe fn odd_part(
        t0s: int16x4_t,
        t1s: int16x4_t,
        t2s: int16x4_t,
        t3s: int16x4_t,
        c0: int16x4_t,
        c1: int16x4_t,
        c2: int16x4_t,
    ) -> (int32x4_t, int32x4_t, int32x4_t, int32x4_t) {
        unsafe {
            let z3s = vadd_s16(t0s, t2s);
            let z4s = vadd_s16(t1s, t3s);
            let mut z3 = vmull_lane_s16::<3>(z3s, c2);
            let mut z4 = vmull_lane_s16::<3>(z3s, c1);
            z3 = vmlal_lane_s16::<3>(z3, z4s, c1);
            z4 = vmlal_lane_s16::<0>(z4, z4s, c2);
            let mut t0 = vmull_lane_s16::<3>(t0s, c0);
            let mut t1 = vmull_lane_s16::<1>(t1s, c1);
            let mut t2 = vmull_lane_s16::<2>(t2s, c2);
            let mut t3 = vmull_lane_s16::<0>(t3s, c1);
            t0 = vmlsl_lane_s16::<0>(t0, t3s, c0);
            t1 = vmlsl_lane_s16::<2>(t1, t2s, c0);
            t2 = vmlsl_lane_s16::<2>(t2, t1s, c0);
            t3 = vmlsl_lane_s16::<0>(t3, t0s, c0);
            (
                vaddq_s32(t0, z3),
                vaddq_s32(t1, z4),
                vaddq_s32(t2, z3),
                vaddq_s32(t3, z4),
            )
        }
    }

    #[inline(always)]
    unsafe fn pass1_sparse(r: &[int16x4_t; 8], q: &[int16x4_t; 8], w1: *mut i16, w2: *mut i16) {
        unsafe {
            let (c0, c1, c2) = consts();
            let z2 = vmul_s16(r[2], q[2]);
            let tmp2 = vmull_lane_s16::<1>(z2, c0);
            let tmp3 = vmull_lane_s16::<2>(z2, c1);
            let z2 = vmul_s16(r[0], q[0]);
            let tmp0 = vshll_n_s16::<13>(z2);
            let tmp1 = vshll_n_s16::<13>(z2);
            let (tmp10, tmp13) = (vaddq_s32(tmp0, tmp3), vsubq_s32(tmp0, tmp3));
            let (tmp11, tmp12) = (vaddq_s32(tmp1, tmp2), vsubq_s32(tmp1, tmp2));
            let t2s = vmul_s16(r[3], q[3]);
            let t3s = vmul_s16(r[1], q[1]);
            let odd = odd_sparse(t2s, t3s, c0, c1, c2);
            store_pass1(odd, tmp10, tmp11, tmp12, tmp13, w1, w2);
        }
    }

    #[inline(always)]
    unsafe fn odd_sparse(
        t2s: int16x4_t,
        t3s: int16x4_t,
        c0: int16x4_t,
        c1: int16x4_t,
        c2: int16x4_t,
    ) -> (int32x4_t, int32x4_t, int32x4_t, int32x4_t) {
        unsafe {
            let (z3s, z4s) = (t2s, t3s);
            let mut z3 = vmull_lane_s16::<3>(z3s, c2);
            let mut z4 = vmull_lane_s16::<3>(z3s, c1);
            z3 = vmlal_lane_s16::<3>(z3, z4s, c1);
            z4 = vmlal_lane_s16::<0>(z4, z4s, c2);
            (
                vmlsl_lane_s16::<0>(z3, t3s, c0),
                vmlsl_lane_s16::<2>(z4, t2s, c0),
                vmlal_lane_s16::<2>(z3, t2s, c2),
                vmlal_lane_s16::<0>(z4, t3s, c1),
            )
        }
    }

    /// Pass 2 on a 4-row workspace half (`SPARSE`: rows 4-7 of the input are zero)
    #[inline(always)]
    unsafe fn pass2<const SPARSE: bool>(ws: *const i16, out: *mut u8, stride: usize) {
        unsafe {
            let (c0, c1, c2) = consts();
            let w = |k: usize| vld1_s16(ws.add(k * 4));
            let (tmp10, tmp11, tmp12, tmp13, t0, t1, t2, t3);
            if SPARSE {
                let z2 = w(2);
                let tmp2 = vmull_lane_s16::<1>(z2, c0);
                let tmp3 = vmull_lane_s16::<2>(z2, c1);
                let z2 = w(0);
                let tmp0 = vshll_n_s16::<13>(z2);
                let tmp1 = vshll_n_s16::<13>(z2);
                (tmp10, tmp13) = (vaddq_s32(tmp0, tmp3), vsubq_s32(tmp0, tmp3));
                (tmp11, tmp12) = (vaddq_s32(tmp1, tmp2), vsubq_s32(tmp1, tmp2));
                // libjpeg-turbo computes z3 then z4 in a different instruction order here (same values)
                (t0, t1, t2, t3) = odd_sparse(w(3), w(1), c0, c1, c2);
            } else {
                let (z2, z3) = (w(2), w(6));
                let mut tmp2 = vmull_lane_s16::<1>(z2, c0);
                let mut tmp3 = vmull_lane_s16::<2>(z2, c1);
                tmp2 = vmlal_lane_s16::<1>(tmp2, z3, c2);
                tmp3 = vmlal_lane_s16::<1>(tmp3, z3, c0);
                let (z2, z3) = (w(0), w(4));
                let tmp0 = vshll_n_s16::<13>(vadd_s16(z2, z3));
                let tmp1 = vshll_n_s16::<13>(vsub_s16(z2, z3));
                (tmp10, tmp13) = (vaddq_s32(tmp0, tmp3), vsubq_s32(tmp0, tmp3));
                (tmp11, tmp12) = (vaddq_s32(tmp1, tmp2), vsubq_s32(tmp1, tmp2));
                (t0, t1, t2, t3) = odd_part(w(7), w(5), w(3), w(1), c0, c1, c2);
            }
            let c02 = vcombine_s16(vaddhn_s32(tmp10, t3), vaddhn_s32(tmp12, t1));
            let c13 = vcombine_s16(vaddhn_s32(tmp11, t2), vaddhn_s32(tmp13, t0));
            let c46 = vcombine_s16(vsubhn_s32(tmp13, t0), vsubhn_s32(tmp11, t2));
            let c57 = vcombine_s16(vsubhn_s32(tmp12, t1), vsubhn_s32(tmp10, t3));
            let center = vdup_n_u8(128);
            let u = |v: int16x8_t| vadd_u8(vreinterpret_u8_s8(vqrshrn_n_s16::<2>(v)), center);
            let (c02, c13, c46, c57) = (u(c02), u(c13), u(c46), u(c57));
            let z0123 = vzip_u8(c02, c13);
            let z4567 = vzip_u8(c46, c57);
            let cols = uint16x4x4_t(
                vreinterpret_u16_u8(z0123.0),
                vreinterpret_u16_u8(z0123.1),
                vreinterpret_u16_u8(z4567.0),
                vreinterpret_u16_u8(z4567.1),
            );
            vst4_lane_u16::<0>(out as *mut u16, cols);
            vst4_lane_u16::<1>(out.add(stride) as *mut u16, cols);
            vst4_lane_u16::<2>(out.add(2 * stride) as *mut u16, cols);
            vst4_lane_u16::<3>(out.add(3 * stride) as *mut u16, cols);
        }
    }
}

/// libjpeg-turbo `jsimd_idct_islow_sse2` arithmetic in SSE2 intrinsics (baseline on x86-64). The register
/// schedule differs from the assembly, the per-lane operations are the same.
#[cfg(target_arch = "x86_64")]
pub(super) mod sse2 {
    use super::*;
    use std::arch::x86_64::*;

    #[inline(always)]
    unsafe fn pair(a: i32, b: i32) -> __m128i {
        unsafe { _mm_set1_epi32(((b as u32) << 16 | (a as u16 as u32)) as i32) }
    }

    /// One pass on 8 lanes; returns the eight `packssdw((x + round) >> SH)` results.
    #[inline(always)]
    pub(crate) unsafe fn pass<const SH: i32>(x: &[__m128i; 8]) -> [__m128i; 8] {
        unsafe {
            let rnd = _mm_set1_epi32(1 << (SH - 1));
            let zero = _mm_setzero_si128();
            let (l26, h26) = (
                _mm_unpacklo_epi16(x[2], x[6]),
                _mm_unpackhi_epi16(x[2], x[6]),
            );
            let (k3, k2) = (
                pair(F_0_541 + F_0_765, F_0_541),
                pair(F_0_541, F_0_541 - F_1_847),
            );
            let (tmp3l, tmp3h) = (_mm_madd_epi16(l26, k3), _mm_madd_epi16(h26, k3));
            let (tmp2l, tmp2h) = (_mm_madd_epi16(l26, k2), _mm_madd_epi16(h26, k2));
            let s = _mm_add_epi16(x[0], x[4]);
            let d = _mm_sub_epi16(x[0], x[4]);
            let tmp0l = _mm_srai_epi32::<3>(_mm_unpacklo_epi16(zero, s));
            let tmp0h = _mm_srai_epi32::<3>(_mm_unpackhi_epi16(zero, s));
            let tmp1l = _mm_srai_epi32::<3>(_mm_unpacklo_epi16(zero, d));
            let tmp1h = _mm_srai_epi32::<3>(_mm_unpackhi_epi16(zero, d));
            let (t10l, t10h) = (_mm_add_epi32(tmp0l, tmp3l), _mm_add_epi32(tmp0h, tmp3h));
            let (t13l, t13h) = (_mm_sub_epi32(tmp0l, tmp3l), _mm_sub_epi32(tmp0h, tmp3h));
            let (t11l, t11h) = (_mm_add_epi32(tmp1l, tmp2l), _mm_add_epi32(tmp1h, tmp2h));
            let (t12l, t12h) = (_mm_sub_epi32(tmp1l, tmp2l), _mm_sub_epi32(tmp1h, tmp2h));
            // odd part
            let z3 = _mm_add_epi16(x[3], x[7]);
            let z4 = _mm_add_epi16(x[1], x[5]);
            let (l34, h34) = (_mm_unpacklo_epi16(z3, z4), _mm_unpackhi_epi16(z3, z4));
            let (kz3, kz4) = (
                pair(F_1_175 - F_1_961, F_1_175),
                pair(F_1_175, F_1_175 - F_0_390),
            );
            let (z3l, z3h) = (_mm_madd_epi16(l34, kz3), _mm_madd_epi16(h34, kz3));
            let (z4l, z4h) = (_mm_madd_epi16(l34, kz4), _mm_madd_epi16(h34, kz4));
            let (l71, h71) = (
                _mm_unpacklo_epi16(x[7], x[1]),
                _mm_unpackhi_epi16(x[7], x[1]),
            );
            let (k0, k3) = (
                pair(F_0_298 - F_0_899, -F_0_899),
                pair(-F_0_899, F_1_501 - F_0_899),
            );
            let t0l = _mm_add_epi32(_mm_madd_epi16(l71, k0), z3l);
            let t0h = _mm_add_epi32(_mm_madd_epi16(h71, k0), z3h);
            let t3l = _mm_add_epi32(_mm_madd_epi16(l71, k3), z4l);
            let t3h = _mm_add_epi32(_mm_madd_epi16(h71, k3), z4h);
            let (l53, h53) = (
                _mm_unpacklo_epi16(x[5], x[3]),
                _mm_unpackhi_epi16(x[5], x[3]),
            );
            let (k1, k2) = (
                pair(F_2_053 - F_2_562, -F_2_562),
                pair(-F_2_562, F_3_072 - F_2_562),
            );
            let t1l = _mm_add_epi32(_mm_madd_epi16(l53, k1), z4l);
            let t1h = _mm_add_epi32(_mm_madd_epi16(h53, k1), z4h);
            let t2l = _mm_add_epi32(_mm_madd_epi16(l53, k2), z3l);
            let t2h = _mm_add_epi32(_mm_madd_epi16(h53, k2), z3h);
            let o = |l: __m128i, h: __m128i| {
                _mm_packs_epi32(
                    _mm_srai_epi32::<SH>(_mm_add_epi32(l, rnd)),
                    _mm_srai_epi32::<SH>(_mm_add_epi32(h, rnd)),
                )
            };
            [
                o(_mm_add_epi32(t10l, t3l), _mm_add_epi32(t10h, t3h)),
                o(_mm_add_epi32(t11l, t2l), _mm_add_epi32(t11h, t2h)),
                o(_mm_add_epi32(t12l, t1l), _mm_add_epi32(t12h, t1h)),
                o(_mm_add_epi32(t13l, t0l), _mm_add_epi32(t13h, t0h)),
                o(_mm_sub_epi32(t13l, t0l), _mm_sub_epi32(t13h, t0h)),
                o(_mm_sub_epi32(t12l, t1l), _mm_sub_epi32(t12h, t1h)),
                o(_mm_sub_epi32(t11l, t2l), _mm_sub_epi32(t11h, t2h)),
                o(_mm_sub_epi32(t10l, t3l), _mm_sub_epi32(t10h, t3h)),
            ]
        }
    }

    /// 8×8 transpose of 16-bit lanes
    #[inline(always)]
    pub(crate) unsafe fn transpose(x: &[__m128i; 8]) -> [__m128i; 8] {
        unsafe {
            let a0 = _mm_unpacklo_epi16(x[0], x[1]);
            let a1 = _mm_unpackhi_epi16(x[0], x[1]);
            let a2 = _mm_unpacklo_epi16(x[2], x[3]);
            let a3 = _mm_unpackhi_epi16(x[2], x[3]);
            let a4 = _mm_unpacklo_epi16(x[4], x[5]);
            let a5 = _mm_unpackhi_epi16(x[4], x[5]);
            let a6 = _mm_unpacklo_epi16(x[6], x[7]);
            let a7 = _mm_unpackhi_epi16(x[6], x[7]);
            let b0 = _mm_unpacklo_epi32(a0, a2);
            let b1 = _mm_unpackhi_epi32(a0, a2);
            let b2 = _mm_unpacklo_epi32(a1, a3);
            let b3 = _mm_unpackhi_epi32(a1, a3);
            let b4 = _mm_unpacklo_epi32(a4, a6);
            let b5 = _mm_unpackhi_epi32(a4, a6);
            let b6 = _mm_unpacklo_epi32(a5, a7);
            let b7 = _mm_unpackhi_epi32(a5, a7);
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

    /// # Safety
    /// `coef`/`q` point to 64 values, `out` to 8 rows of 8 bytes at `stride`.
    #[inline(always)]
    pub(crate) unsafe fn idct(coef: *const i16, q: *const i16, out: *mut u8, stride: usize) {
        unsafe {
            let ld = |p: *const i16, k: usize| _mm_loadu_si128(p.add(k * 8) as *const __m128i);
            let c: [__m128i; 8] = std::array::from_fn(|k| ld(coef, k));
            let mut or = c[1];
            for v in &c[2..] {
                or = _mm_or_si128(or, *v);
            }
            let ws = if _mm_movemask_epi8(_mm_cmpeq_epi8(or, _mm_setzero_si128())) == 0xffff {
                // rows 1-7 zero: pass 1 output = (dc * q) << 2 in every row (16-bit wrap), already transposed
                let dc = _mm_slli_epi16::<2>(_mm_mullo_epi16(c[0], ld(q, 0)));
                let lo = _mm_unpacklo_epi16(dc, dc);
                let hi = _mm_unpackhi_epi16(dc, dc);
                [
                    _mm_shuffle_epi32::<0x00>(lo),
                    _mm_shuffle_epi32::<0x55>(lo),
                    _mm_shuffle_epi32::<0xaa>(lo),
                    _mm_shuffle_epi32::<0xff>(lo),
                    _mm_shuffle_epi32::<0x00>(hi),
                    _mm_shuffle_epi32::<0x55>(hi),
                    _mm_shuffle_epi32::<0xaa>(hi),
                    _mm_shuffle_epi32::<0xff>(hi),
                ]
            } else {
                let d: [__m128i; 8] = std::array::from_fn(|k| _mm_mullo_epi16(c[k], ld(q, k)));
                transpose(&pass::<11>(&d))
            };
            // ws[k] = column k of the pass 1 output (lane = row)
            let o = transpose(&pass::<18>(&ws));
            let center = _mm_set1_epi8(-128);
            for r in 0..4 {
                let p = _mm_add_epi8(_mm_packs_epi16(o[2 * r], o[2 * r + 1]), center);
                _mm_storel_epi64(out.add(2 * r * stride) as *mut __m128i, p);
                _mm_storel_epi64(
                    out.add((2 * r + 1) * stride) as *mut __m128i,
                    _mm_unpackhi_epi64(p, p),
                );
            }
        }
    }
}

/// The same arithmetic as [`sse2`] with the 32-bit stages of both column halves in one 256-bit register
/// (libjpeg-turbo selects `jsimd_idct_islow_avx2` when AVX2 is available; its lanes compute exactly what the
/// SSE2 version computes).
#[cfg(target_arch = "x86_64")]
pub(super) mod avx2 {
    use super::*;
    use std::arch::x86_64::*;

    #[inline(always)]
    unsafe fn pair(a: i32, b: i32) -> __m256i {
        unsafe { _mm256_set1_epi32(((b as u32) << 16 | (a as u16 as u32)) as i32) }
    }

    /// Interleaved 16-bit pairs of `a`, `b` for all 8 lanes (low half: lanes 0-3, high half: 4-7)
    #[inline(always)]
    unsafe fn w(a: __m128i, b: __m128i) -> __m256i {
        unsafe { _mm256_set_m128i(_mm_unpackhi_epi16(a, b), _mm_unpacklo_epi16(a, b)) }
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn pass<const SH: i32>(x: &[__m128i; 8]) -> [__m128i; 8] {
        unsafe {
            let rnd = _mm256_set1_epi32(1 << (SH - 1));
            let zero = _mm_setzero_si128();
            let p26 = w(x[2], x[6]);
            let tmp3 = _mm256_madd_epi16(p26, pair(F_0_541 + F_0_765, F_0_541));
            let tmp2 = _mm256_madd_epi16(p26, pair(F_0_541, F_0_541 - F_1_847));
            let tmp0 = _mm256_srai_epi32::<3>(w(zero, _mm_add_epi16(x[0], x[4])));
            let tmp1 = _mm256_srai_epi32::<3>(w(zero, _mm_sub_epi16(x[0], x[4])));
            let (t10, t13) = (_mm256_add_epi32(tmp0, tmp3), _mm256_sub_epi32(tmp0, tmp3));
            let (t11, t12) = (_mm256_add_epi32(tmp1, tmp2), _mm256_sub_epi32(tmp1, tmp2));
            let p34 = w(_mm_add_epi16(x[3], x[7]), _mm_add_epi16(x[1], x[5]));
            let z3 = _mm256_madd_epi16(p34, pair(F_1_175 - F_1_961, F_1_175));
            let z4 = _mm256_madd_epi16(p34, pair(F_1_175, F_1_175 - F_0_390));
            let p71 = w(x[7], x[1]);
            let t0 = _mm256_add_epi32(
                _mm256_madd_epi16(p71, pair(F_0_298 - F_0_899, -F_0_899)),
                z3,
            );
            let t3 = _mm256_add_epi32(
                _mm256_madd_epi16(p71, pair(-F_0_899, F_1_501 - F_0_899)),
                z4,
            );
            let p53 = w(x[5], x[3]);
            let t1 = _mm256_add_epi32(
                _mm256_madd_epi16(p53, pair(F_2_053 - F_2_562, -F_2_562)),
                z4,
            );
            let t2 = _mm256_add_epi32(
                _mm256_madd_epi16(p53, pair(-F_2_562, F_3_072 - F_2_562)),
                z3,
            );
            let o = |v: __m256i| {
                let v = _mm256_srai_epi32::<SH>(_mm256_add_epi32(v, rnd));
                _mm_packs_epi32(_mm256_castsi256_si128(v), _mm256_extracti128_si256::<1>(v))
            };
            [
                o(_mm256_add_epi32(t10, t3)),
                o(_mm256_add_epi32(t11, t2)),
                o(_mm256_add_epi32(t12, t1)),
                o(_mm256_add_epi32(t13, t0)),
                o(_mm256_sub_epi32(t13, t0)),
                o(_mm256_sub_epi32(t12, t1)),
                o(_mm256_sub_epi32(t11, t2)),
                o(_mm256_sub_epi32(t10, t3)),
            ]
        }
    }

    /// # Safety
    /// AVX2 available; `coef`/`q` point to 64 values, `out` to 8 rows of 8 bytes at `stride`.
    #[target_feature(enable = "avx2")]
    pub(crate) unsafe fn idct(coef: *const i16, q: *const i16, out: *mut u8, stride: usize) {
        unsafe {
            let ld = |p: *const i16, k: usize| _mm_loadu_si128(p.add(k * 8) as *const __m128i);
            let c: [__m128i; 8] = std::array::from_fn(|k| ld(coef, k));
            let mut or = c[1];
            for v in &c[2..] {
                or = _mm_or_si128(or, *v);
            }
            let ws = if _mm_movemask_epi8(_mm_cmpeq_epi8(or, _mm_setzero_si128())) == 0xffff {
                let dc = _mm_slli_epi16::<2>(_mm_mullo_epi16(c[0], ld(q, 0)));
                let lo = _mm_unpacklo_epi16(dc, dc);
                let hi = _mm_unpackhi_epi16(dc, dc);
                [
                    _mm_shuffle_epi32::<0x00>(lo),
                    _mm_shuffle_epi32::<0x55>(lo),
                    _mm_shuffle_epi32::<0xaa>(lo),
                    _mm_shuffle_epi32::<0xff>(lo),
                    _mm_shuffle_epi32::<0x00>(hi),
                    _mm_shuffle_epi32::<0x55>(hi),
                    _mm_shuffle_epi32::<0xaa>(hi),
                    _mm_shuffle_epi32::<0xff>(hi),
                ]
            } else {
                let d: [__m128i; 8] = std::array::from_fn(|k| _mm_mullo_epi16(c[k], ld(q, k)));
                sse2::transpose(&pass::<11>(&d))
            };
            let o = sse2::transpose(&pass::<18>(&ws));
            let center = _mm_set1_epi8(-128);
            for r in 0..4 {
                let p = _mm_add_epi8(_mm_packs_epi16(o[2 * r], o[2 * r + 1]), center);
                _mm_storel_epi64(out.add(2 * r * stride) as *mut __m128i, p);
                _mm_storel_epi64(
                    out.add((2 * r + 1) * stride) as *mut __m128i,
                    _mm_unpackhi_epi64(p, p),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    /// Random blocks shaped to hit every branch of the kernels: sparse, DC only, rows 4-7 zero, right half zero,
    /// typical ranges, extremes (full i16 range and wrapping products), single coefficients.
    fn block(rng: &mut Rng, kind: u64) -> ([i16; 64], [i16; 64]) {
        let q: [i16; 64] = std::array::from_fn(|_| match kind % 4 {
            0 => rng.next() as i16,
            1 => 1 + (rng.next() % 120) as i16,
            _ => 1 + (rng.next() % 16) as i16,
        });
        let mut coef: [i16; 64] = std::array::from_fn(|k| {
            let r = rng.next();
            match kind % 9 {
                0 | 1 => {
                    if k == 0 || r.is_multiple_of(5) {
                        ((r >> 8) % 256) as i16 - 128
                    } else {
                        0
                    }
                }
                2 => {
                    if k == 0 {
                        (r >> 8) as i16
                    } else {
                        0
                    }
                }
                3 => ((r >> 8) % 4096) as i16 - 2048,
                4 => {
                    if k / 8 < 4 {
                        ((r >> 8) % 600) as i16 - 300
                    } else {
                        0
                    }
                }
                5 => {
                    if k % 8 < 4 {
                        ((r >> 8) % 600) as i16 - 300
                    } else {
                        0
                    }
                }
                6 => {
                    if k % 8 < 4 && k / 8 < 4 {
                        (r >> 8) as i16
                    } else {
                        0
                    }
                }
                7 => [i16::MIN, i16::MAX, -1, 1, 0][(r % 5) as usize],
                _ => (r >> 8) as i16,
            }
        });
        if kind % 13 == 12 {
            coef = [0; 64];
            coef[(rng.next() % 64) as usize] = rng.next() as i16;
        }
        (coef, q)
    }

    fn check(name: &str, sem: Sem, kernel: unsafe fn(*const i16, *const i16, *mut u8, usize)) {
        let mut rng = Rng(0x0123_4567_89ab_cdef);
        for it in 0..300_000u64 {
            let (coef, q) = block(&mut rng, it);
            let (mut a, mut b) = ([7u8; 8 * 11], [7u8; 8 * 11]);
            // SAFETY: 64 values each; 8 rows of stride 11 fit in 88 bytes
            unsafe { kernel(coef.as_ptr(), q.as_ptr(), a.as_mut_ptr(), 11) };
            model::idct(&coef, &q, &mut b, 11, sem);
            assert_eq!(a, b, "{name} it={it} coef={coef:?} q={q:?}");
        }
    }

    /// Exact (i64) C islow: pass 1 values and the final descaled values, `None` if any intermediate leaves the
    /// range in which the 16-bit SIMD arithmetic is exact (dequantized values, 16-bit sums, pass 1 output) or a
    /// final value falls outside [-512, 511] (where the C range table wraps and SIMD saturates).
    fn c_in_range(coef: &[i16; 64], q: &[i16; 64]) -> bool {
        let fits = |v: i64| (-32768..=32767).contains(&v);
        let mut ws = [[0i64; 8]; 8];
        for c in 0..8 {
            let d: [i64; 8] = std::array::from_fn(|k| coef[k * 8 + c] as i64 * q[k * 8 + c] as i64);
            if !d.iter().all(|&v| fits(v))
                || !fits(d[0] + d[4])
                || !fits(d[0] - d[4])
                || !fits(d[7] + d[3])
                || !fits(d[5] + d[1])
            {
                return false;
            }
            let v = model::pass(d.map(|v| v as i32));
            for k in 0..8 {
                ws[k][c] = (v[k] as i64 + 1024) >> 11;
                if !fits(ws[k][c]) {
                    return false;
                }
            }
        }
        for row in &ws {
            let x = *row;
            if !fits(x[0] + x[4]) || !fits(x[0] - x[4]) || !fits(x[7] + x[3]) || !fits(x[5] + x[1])
            {
                return false;
            }
            let v = model::pass(x.map(|v| v as i32));
            if !v
                .iter()
                .all(|&s| (-512..=511).contains(&((s as i64 + (1 << 17)) >> 18)))
            {
                return false;
            }
        }
        true
    }

    /// For in-range data (what valid 8-bit JPEGs produce) both SIMD variants equal the C `jpeg_idct_islow`.
    #[test]
    fn model_matches_c_for_valid_data() {
        let mut rng = Rng(99);
        let mut n = 0;
        for it in 0..300_000u64 {
            let (coef, q) = block(&mut rng, it);
            let q = q.map(|v| (v as u16 % 256).max(1) as i16);
            // every other block scaled down towards the typical magnitude of real data
            let coef = if it % 2 == 0 {
                coef.map(|v| v % 48)
            } else {
                coef
            };
            if !c_in_range(&coef, &q) {
                continue;
            }
            n += 1;
            let qu = q.map(|v| v as u16);
            let mut c = [0u8; 64];
            super::super::idct_islow(&coef, &qu, &mut c, 8);
            for sem in [Sem::Neon, Sem::X86] {
                let mut m = [0u8; 64];
                model::idct(&coef, &q, &mut m, 8, sem);
                assert_eq!(m, c, "{sem:?} it={it}");
            }
        }
        assert!(n > 50_000, "{n}");
    }

    #[cfg(target_arch = "aarch64")]
    #[test]
    fn neon_matches_model() {
        unsafe fn k(c: *const i16, q: *const i16, o: *mut u8, s: usize) {
            unsafe { neon::idct(c, q, o, s) }
        }
        check("neon", Sem::Neon, k);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_matches_model() {
        if !is_x86_feature_detected!("avx2") {
            eprintln!("no AVX2: skipped");
            return;
        }
        unsafe fn k(c: *const i16, q: *const i16, o: *mut u8, s: usize) {
            unsafe { avx2::idct(c, q, o, s) }
        }
        check("avx2", Sem::X86, k);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn sse2_matches_model() {
        unsafe fn k(c: *const i16, q: *const i16, o: *mut u8, s: usize) {
            unsafe { sse2::idct(c, q, o, s) }
        }
        check("sse2", Sem::X86, k);
    }
}
