// Derived from libjpeg-turbo 3.2.0 (https://github.com/libjpeg-turbo/libjpeg-turbo),
// IJG License (C code), Zlib (SIMD code): src/jdcolor.c, simd/arm/jdcolext-neon.c,
// simd/x86_64/jdcolext-sse2.asm
//   Copyright (C) 1991-1997, Thomas G. Lane.
//   Copyright 2009 Pierre Ossman <ossman@cendio.se> for Cendio AB
//   Copyright (C) 2009, 2011-2012, 2014-2015, 2022, 2024-2025, D. R. Commander.
//   Copyright (C) 2013, Linaro Limited.
//   Copyright (C) 2020, Arm Limited.
//   Copyright (C) 2020, 2025, D. R. Commander.
//   Copyright 2009, 2012 Pierre Ossman <ossman@cendio.se> for Cendio AB
//   Copyright (C) 2009, 2012, 2016, 2024-2025, D. R. Commander.
//   Copyright (C) 2018, Matthias Räncker.
//   Copyright (C) 2023, Aliaksiej Kandracienka.
//   Copyright (C) 1999-2006, MIYASAKA Masaru.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 3.

//! YCbCr -> RGB (`jdcolor.c` `ycc_rgb_convert`) straight into Leptonica's 32 bpp pixel word
//! (`composeRGBPixel`: `R << 24 | G << 16 | B << 8`, alpha byte 0).
//!
//! Ports of libjpeg-turbo's SIMD converters: `jdcolext-neon.c` (aarch64) and the `jdcolext-sse2.asm`
//! arithmetic (x86-64). libjpeg-turbo's constants differ from the C tables (`FIX(1.402)` = 91881 in C,
//! `22971 * 4` = 91884 in Neon; the SSE2 code splits the factors as `1 + 0.402`, `2 - 0.228`, `-0.344 + 0.286 - 1`),
//! but for every 8-bit input all three give the C table result — checked exhaustively in the tests, so the
//! scalar table code is the reference on every platform.
use std::mem::MaybeUninit;

/// C tables (`build_ycc_rgb_table`)
pub(super) struct YccTables {
    cr_r: [i32; 256],
    cb_b: [i32; 256],
    cr_g: [i64; 256],
    cb_g: [i64; 256],
}

pub(super) fn ycc_tables() -> YccTables {
    const SCALEBITS: i32 = 16;
    const ONE_HALF: i64 = 1 << (SCALEBITS - 1);
    let fix = |x: f64| (x * (1i64 << SCALEBITS) as f64 + 0.5) as i64;
    let mut t = YccTables {
        cr_r: [0; 256],
        cb_b: [0; 256],
        cr_g: [0; 256],
        cb_g: [0; 256],
    };
    for i in 0..256 {
        let x = i as i64 - 128;
        t.cr_r[i] = ((fix(1.40200) * x + ONE_HALF) >> SCALEBITS) as i32;
        t.cb_b[i] = ((fix(1.77200) * x + ONE_HALF) >> SCALEBITS) as i32;
        t.cr_g[i] = -fix(0.71414) * x;
        t.cb_g[i] = -fix(0.34414) * x + ONE_HALF;
    }
    t
}

impl YccTables {
    /// (R, G, B) of one pixel (`ycc_rgb_convert`, `range_limit` = clamp to 0..=255)
    #[inline]
    pub(super) fn rgb(&self, y: u8, cb: u8, cr: u8) -> (u8, u8, u8) {
        let yy = y as i32;
        let (cb, cr) = (cb as usize, cr as usize);
        let c = |v: i32| v.clamp(0, 255) as u8;
        (
            c(yy + self.cr_r[cr]),
            c(yy + ((self.cb_g[cb] + self.cr_g[cr]) >> 16) as i32),
            c(yy + self.cb_b[cb]),
        )
    }
}

/// Table path for `out.len()` pixels (reference; tails of the vector paths)
pub(super) fn ycc_row_scalar(
    t: &YccTables,
    y: &[u8],
    cb: &[u8],
    cr: &[u8],
    out: &mut [MaybeUninit<u32>],
) {
    for (((o, &yy), &cb), &cr) in out.iter_mut().zip(y).zip(cb).zip(cr) {
        let (r, g, b) = t.rgb(yy, cb, cr);
        o.write((r as u32) << 24 | (g as u32) << 16 | (b as u32) << 8);
    }
}

/// One row: `out.len()` pixels (`y`, `cb`, `cr` at least as long).
pub(super) fn ycc_row(t: &YccTables, y: &[u8], cb: &[u8], cr: &[u8], out: &mut [MaybeUninit<u32>]) {
    let n = out.len();
    assert!(y.len() >= n && cb.len() >= n && cr.len() >= n);
    let done = n & !15;
    #[cfg(target_arch = "aarch64")]
    // SAFETY: lengths asserted above; NEON is always present on aarch64
    unsafe {
        neon::row(
            y.as_ptr(),
            cb.as_ptr(),
            cr.as_ptr(),
            out.as_mut_ptr() as *mut u8,
            done,
        )
    };
    #[cfg(target_arch = "x86_64")]
    // SAFETY: lengths asserted above; SSE2 is part of the x86-64 baseline
    unsafe {
        sse2::row(
            y.as_ptr(),
            cb.as_ptr(),
            cr.as_ptr(),
            out.as_mut_ptr() as *mut u8,
            done,
        )
    };
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    let done = 0;
    ycc_row_scalar(t, &y[done..n], &cb[done..n], &cr[done..n], &mut out[done..]);
}

#[cfg(target_arch = "aarch64")]
mod neon {
    use std::arch::aarch64::*;

    /// `jdcolext-neon.c` constants: -F_0_344, F_0_714, F_1_402, F_1_772
    const CONSTS: [i16; 4] = [-11277, 23401, 22971, 29033];

    /// `n` (multiple of 16) pixels; output bytes per pixel `0, B, G, R`
    #[inline(always)]
    pub(super) unsafe fn row(y: *const u8, cb: *const u8, cr: *const u8, out: *mut u8, n: usize) {
        unsafe {
            let consts = vld1_s16(CONSTS.as_ptr());
            let neg128 = vreinterpretq_u16_s16(vdupq_n_s16(-128));
            let zero = vdupq_n_u8(0);
            let mut x = 0;
            while x < n {
                let yv = vld1q_u8(y.add(x));
                let cbv = vld1q_u8(cb.add(x));
                let crv = vld1q_u8(cr.add(x));
                let cr_l = vreinterpretq_s16_u16(vaddw_u8(neg128, vget_low_u8(crv)));
                let cr_h = vreinterpretq_s16_u16(vaddw_u8(neg128, vget_high_u8(crv)));
                let cb_l = vreinterpretq_s16_u16(vaddw_u8(neg128, vget_low_u8(cbv)));
                let cb_h = vreinterpretq_s16_u16(vaddw_u8(neg128, vget_high_u8(cbv)));
                let g = |cb: int16x8_t, cr: int16x8_t| {
                    let lo = vmlsl_lane_s16::<1>(
                        vmull_lane_s16::<0>(vget_low_s16(cb), consts),
                        vget_low_s16(cr),
                        consts,
                    );
                    let hi = vmlsl_lane_s16::<1>(
                        vmull_lane_s16::<0>(vget_high_s16(cb), consts),
                        vget_high_s16(cr),
                        consts,
                    );
                    vcombine_s16(vrshrn_n_s32::<15>(lo), vrshrn_n_s32::<15>(hi))
                };
                let (g_l, g_h) = (g(cb_l, cr_l), g(cb_h, cr_h));
                let r_l = vqrdmulhq_lane_s16::<2>(vshlq_n_s16::<1>(cr_l), consts);
                let r_h = vqrdmulhq_lane_s16::<2>(vshlq_n_s16::<1>(cr_h), consts);
                let b_l = vqrdmulhq_lane_s16::<3>(vshlq_n_s16::<1>(cb_l), consts);
                let b_h = vqrdmulhq_lane_s16::<3>(vshlq_n_s16::<1>(cb_h), consts);
                let add_y = |d: int16x8_t, yv: uint8x8_t| {
                    vreinterpretq_s16_u16(vaddw_u8(vreinterpretq_u16_s16(d), yv))
                };
                let (yl, yh) = (vget_low_u8(yv), vget_high_u8(yv));
                let r = vcombine_u8(vqmovun_s16(add_y(r_l, yl)), vqmovun_s16(add_y(r_h, yh)));
                let g = vcombine_u8(vqmovun_s16(add_y(g_l, yl)), vqmovun_s16(add_y(g_h, yh)));
                let b = vcombine_u8(vqmovun_s16(add_y(b_l, yl)), vqmovun_s16(add_y(b_h, yh)));
                vst4q_u8(out.add(4 * x), uint8x16x4_t(zero, b, g, r));
                x += 16;
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
mod sse2 {
    use std::arch::x86_64::*;

    const F_0_344: i32 = 22554;
    const F_0_714: i32 = 46802;
    const F_1_402: i32 = 91881;
    const F_1_772: i32 = 116130;
    const F_0_402: i32 = F_1_402 - 65536;
    const F_0_285: i32 = 65536 - F_0_714;
    const F_0_228: i32 = 131072 - F_1_772;

    /// 8 pixels (16-bit lanes, Cb/Cr already minus 128): (R-Y, G-Y, B-Y) as in `jdcolext-sse2.asm`
    #[inline(always)]
    unsafe fn diffs(cb: __m128i, cr: __m128i) -> (__m128i, __m128i, __m128i) {
        unsafe {
            let one = _mm_set1_epi16(1);
            let b = _mm_srai_epi16::<1>(_mm_add_epi16(
                _mm_mulhi_epi16(_mm_add_epi16(cb, cb), _mm_set1_epi16(-F_0_228 as i16)),
                one,
            ));
            let b = _mm_add_epi16(_mm_add_epi16(b, cb), cb);
            let r = _mm_srai_epi16::<1>(_mm_add_epi16(
                _mm_mulhi_epi16(_mm_add_epi16(cr, cr), _mm_set1_epi16(F_0_402 as i16)),
                one,
            ));
            let r = _mm_add_epi16(r, cr);
            let k = _mm_set1_epi32(((F_0_285 as u32) << 16 | (-F_0_344 as u16 as u32)) as i32);
            let half = _mm_set1_epi32(1 << 15);
            let lo = _mm_srai_epi32::<16>(_mm_add_epi32(
                _mm_madd_epi16(_mm_unpacklo_epi16(cb, cr), k),
                half,
            ));
            let hi = _mm_srai_epi32::<16>(_mm_add_epi32(
                _mm_madd_epi16(_mm_unpackhi_epi16(cb, cr), k),
                half,
            ));
            let g = _mm_sub_epi16(_mm_packs_epi32(lo, hi), cr);
            (r, g, b)
        }
    }

    /// `n` (multiple of 16) pixels; output bytes per pixel `0, B, G, R`
    #[inline(always)]
    pub(super) unsafe fn row(y: *const u8, cb: *const u8, cr: *const u8, out: *mut u8, n: usize) {
        unsafe {
            let zero = _mm_setzero_si128();
            let c128 = _mm_set1_epi16(128);
            let mut x = 0;
            while x < n {
                let yv = _mm_loadu_si128(y.add(x) as *const __m128i);
                let cbv = _mm_loadu_si128(cb.add(x) as *const __m128i);
                let crv = _mm_loadu_si128(cr.add(x) as *const __m128i);
                let w = |v: __m128i, hi: bool| {
                    if hi {
                        _mm_unpackhi_epi8(v, zero)
                    } else {
                        _mm_unpacklo_epi8(v, zero)
                    }
                };
                let mut rgb = [[zero; 2]; 3];
                for h in 0..2 {
                    let hi = h == 1;
                    let (r, g, b) = diffs(
                        _mm_sub_epi16(w(cbv, hi), c128),
                        _mm_sub_epi16(w(crv, hi), c128),
                    );
                    let yy = w(yv, hi);
                    rgb[0][h] = _mm_add_epi16(r, yy);
                    rgb[1][h] = _mm_add_epi16(g, yy);
                    rgb[2][h] = _mm_add_epi16(b, yy);
                }
                let r = _mm_packus_epi16(rgb[0][0], rgb[0][1]);
                let g = _mm_packus_epi16(rgb[1][0], rgb[1][1]);
                let b = _mm_packus_epi16(rgb[2][0], rgb[2][1]);
                let zb_l = _mm_unpacklo_epi8(zero, b);
                let zb_h = _mm_unpackhi_epi8(zero, b);
                let gr_l = _mm_unpacklo_epi8(g, r);
                let gr_h = _mm_unpackhi_epi8(g, r);
                let o = out.add(4 * x) as *mut __m128i;
                _mm_storeu_si128(o, _mm_unpacklo_epi16(zb_l, gr_l));
                _mm_storeu_si128(o.add(1), _mm_unpackhi_epi16(zb_l, gr_l));
                _mm_storeu_si128(o.add(2), _mm_unpacklo_epi16(zb_h, gr_h));
                _mm_storeu_si128(o.add(3), _mm_unpackhi_epi16(zb_h, gr_h));
                x += 16;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All 2^24 (Y, Cb, Cr) triples (tails included: row length 256 + 3)
    #[test]
    fn ycc_row_matches_table() {
        let t = ycc_tables();
        let yv: Vec<u8> = (0..=255u8).chain([0, 255, 7]).collect();
        let n = yv.len();
        let (mut a, mut b) = (
            vec![MaybeUninit::new(0u32); n],
            vec![MaybeUninit::new(0u32); n],
        );
        for cb in 0..=255u8 {
            for cr in 0..=255u8 {
                let (cbv, crv) = (vec![cb; n], vec![cr; n]);
                ycc_row(&t, &yv, &cbv, &crv, &mut a);
                ycc_row_scalar(&t, &yv, &cbv, &crv, &mut b);
                // SAFETY: both rows fully written
                let (a, b): (Vec<u32>, Vec<u32>) = unsafe {
                    (
                        a.iter().map(|v| v.assume_init()).collect(),
                        b.iter().map(|v| v.assume_init()).collect(),
                    )
                };
                assert_eq!(a, b, "cb={cb} cr={cr}");
            }
        }
    }
}
