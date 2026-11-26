// Derived from Leptonica 1.87.0 (https://github.com/DanBloomberg/leptonica),
// BSD-2-Clause: src/jpegio.c
//   Copyright (C) 2001 Leptonica.  All rights reserved.
// Derived from libjpeg-turbo 3.2.0 (https://github.com/libjpeg-turbo/libjpeg-turbo),
// IJG License: src/jccolor.c, src/jcsample.c, src/jfdctint.c, src/jcdctmgr.c, src/jchuff.c,
// src/jcparam.c, src/jstdhuff.c and related files listed in NOTICE
//   Copyright (C) 1991-1996, Thomas G. Lane.
//   Copyright 2009 Pierre Ossman <ossman@cendio.se> for Cendio AB
//   Copyright (C) 2009-2012, 2015, 2022, 2024-2025, D. R. Commander.
//   Copyright (C) 1999, Ken Murchison.
//   Copyright (C) 2015, 2019, 2022, 2024-2026, D. R. Commander.
//   Copyright (C) 2015, 2020, 2022, D. R. Commander.
//   Copyright (C) 1994-1996, Thomas G. Lane.
//   Copyright (C) 1999-2006, MIYASAKA Masaru.
//   Copyright (C) 2011, 2014-2015, 2022, 2024-2026, D. R. Commander.
//   Copyright (C) 1991-1997, Thomas G. Lane.
//   Copyright (C) 2009-2011, 2014-2016, 2018-2026, D. R. Commander.
//   Copyright (C) 2015, Matthieu Darbois.
//   Copyright (C) 2018, Matthias Räncker.
//   Copyright (C) 2020, Arm Limited.
//   Copyright (C) 2022, Felix Hanau.
//   Copyright (C) 1991-1998, Thomas G. Lane.
//   Copyright (C) 2009-2011, 2018, 2023-2024, D. R. Commander.
//   Copyright (C) 2013, 2022, 2024, D. R. Commander.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, sections 2 and 3.

//! Baseline JPEG encoder: bit-exact port of Leptonica `pixWriteStreamJpeg` (optimize_coding=FALSE, JFIF,
//! quality-scaled standard tables) + the libjpeg-turbo 3.x default compression path:
//! `rgb_ycc_convert` (jccolor.c), `fullsize_downsample`/`h2v2_downsample` + edge expansion
//! (jcsample.c, jcprepct.c), `jpeg_fdct_islow` (jfdctint.c), quantization by reciprocal multiply
//! (jcdctmgr.c `compute_reciprocal`/`quantize`), dummy edge blocks (jccoefct.c), standard Huffman
//! coding (jchuff.c) and markers (jcmarker.c). Color: YCbCr 4:2:0; gray: single component.
use crate::io::Image;

#[path = "jpegenc_simd.rs"]
mod simd;
use simd::Divisors;

const NATURAL: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

const STD_LUM_Q: [u32; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];
const STD_CHR_Q: [u32; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

const BITS_DC_LUM: [u8; 17] = [0, 0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const VAL_DC: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const BITS_DC_CHR: [u8; 17] = [0, 0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
const BITS_AC_LUM: [u8; 17] = [0, 0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d];
const VAL_AC_LUM: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
    0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7,
    0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5,
    0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2,
    0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];
const BITS_AC_CHR: [u8; 17] = [0, 0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77];
const VAL_AC_CHR: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
    0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0,
    0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26,
    0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5,
    0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3,
    0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda,
    0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];

/// jpeg_add_quant_table (force_baseline)
fn quant_table(base: &[u32; 64], quality: i32) -> [u16; 64] {
    let q = quality.clamp(1, 100);
    let scale = if q < 50 { 5000 / q } else { 200 - q * 2 } as i64;
    let mut t = [0u16; 64];
    for i in 0..64 {
        t[i] = ((base[i] as i64 * scale + 50) / 100).clamp(1, 255) as u16;
    }
    t
}

/// compute_reciprocal (16-bit DCTELEM, SIMD build): (recip, corr, shift=r)
fn reciprocal(divisor: u32) -> (u32, u32, u32) {
    if divisor <= 1 {
        return (1, 0, 0);
    }
    let b = 15 - (divisor as u16).leading_zeros() as i32; // flss(divisor) - 1
    let mut r = 16 + b;
    let mut fq = (1u64 << r) / divisor as u64;
    let fr = (1u64 << r) % divisor as u64;
    let mut c = divisor / 2;
    if fr == 0 {
        fq >>= 1;
        r -= 1;
    } else if fr <= (divisor / 2) as u64 {
        c += 1;
    } else {
        fq += 1;
    }
    (fq as u32, c, r as u32)
}

/// jpeg_fdct_islow (input: sample - 128)
fn fdct_islow(d: &mut [i32; 64]) {
    const CB: i32 = 13;
    const P1: i32 = 2;
    let desc = |x: i32, n: i32| (x + (1 << (n - 1))) >> n;
    for row in 0..8 {
        let p = &mut d[row * 8..row * 8 + 8];
        let (t0, t7) = (p[0] + p[7], p[0] - p[7]);
        let (t1, t6) = (p[1] + p[6], p[1] - p[6]);
        let (t2, t5) = (p[2] + p[5], p[2] - p[5]);
        let (t3, t4) = (p[3] + p[4], p[3] - p[4]);
        let (t10, t13, t11, t12) = (t0 + t3, t0 - t3, t1 + t2, t1 - t2);
        p[0] = (t10 + t11) << P1;
        p[4] = (t10 - t11) << P1;
        let z1 = (t12 + t13) * 4433;
        p[2] = desc(z1 + t13 * 6270, CB - P1);
        p[6] = desc(z1 + t12 * -15137, CB - P1);
        let (z1, z2, z3, z4) = (t4 + t7, t5 + t6, t4 + t6, t5 + t7);
        let z5 = (z3 + z4) * 9633;
        let (t4, t5, t6, t7) = (t4 * 2446, t5 * 16819, t6 * 25172, t7 * 12299);
        let (z1, z2) = (z1 * -7373, z2 * -20995);
        let z3 = z3 * -16069 + z5;
        let z4 = z4 * -3196 + z5;
        p[7] = desc(t4 + z1 + z3, CB - P1);
        p[5] = desc(t5 + z2 + z4, CB - P1);
        p[3] = desc(t6 + z2 + z3, CB - P1);
        p[1] = desc(t7 + z1 + z4, CB - P1);
    }
    for col in 0..8 {
        let g = |k: usize| d[k * 8 + col];
        let (t0, t7) = (g(0) + g(7), g(0) - g(7));
        let (t1, t6) = (g(1) + g(6), g(1) - g(6));
        let (t2, t5) = (g(2) + g(5), g(2) - g(5));
        let (t3, t4) = (g(3) + g(4), g(3) - g(4));
        let (t10, t13, t11, t12) = (t0 + t3, t0 - t3, t1 + t2, t1 - t2);
        let mut o = [0i32; 8];
        o[0] = desc(t10 + t11, P1);
        o[4] = desc(t10 - t11, P1);
        let z1 = (t12 + t13) * 4433;
        o[2] = desc(z1 + t13 * 6270, CB + P1);
        o[6] = desc(z1 + t12 * -15137, CB + P1);
        let (z1, z2, z3, z4) = (t4 + t7, t5 + t6, t4 + t6, t5 + t7);
        let z5 = (z3 + z4) * 9633;
        let (t4, t5, t6, t7) = (t4 * 2446, t5 * 16819, t6 * 25172, t7 * 12299);
        let (z1, z2) = (z1 * -7373, z2 * -20995);
        let z3 = z3 * -16069 + z5;
        let z4 = z4 * -3196 + z5;
        o[7] = desc(t4 + z1 + z3, CB + P1);
        o[5] = desc(t5 + z2 + z4, CB + P1);
        o[3] = desc(t6 + z2 + z3, CB + P1);
        o[1] = desc(t7 + z1 + z4, CB + P1);
        for k in 0..8 {
            d[k * 8 + col] = o[k] as i16 as i32;
        }
    }
}

/// Scalar quantization (`quantize`, 16-bit DCTELEM + reciprocal multiply)
fn quantize_scalar(ws: &[i32; 64], divisors: &[(u32, u32, u32); 64], blk: &mut [i16; 64]) {
    for i in 0..64 {
        let (recip, corr, shift) = divisors[i];
        let t = ws[i];
        let q = |a: i32| (((a as u32 + corr) as u64 * recip as u64) >> shift) as i32;
        blk[i] = (if t < 0 { -q(-t) } else { q(t) }) as i16;
    }
}

/// The C path: `jpeg_fdct_islow` + `quantize` (other targets; reference for the SIMD ports)
#[cfg_attr(any(target_arch = "aarch64", target_arch = "x86_64"), allow(dead_code))]
fn fdct_quant_c(data: &[i16; 64], divisors: &[(u32, u32, u32); 64], blk: &mut [i16; 64]) {
    let mut w = data.map(|v| v as i32);
    fdct_islow(&mut w);
    quantize_scalar(&w, divisors, blk);
}

/// FDCT + quantization of one block of `sample - 128` as libjpeg-turbo runs it on this platform
/// (`jpegenc_simd.rs`: Neon / SSE2 ports; other targets: the C code)
#[inline(always)]
fn fdct_quant(data: &[i16; 64], c: &Comp, blk: &mut [i16; 64]) {
    #[cfg(target_arch = "aarch64")]
    // SAFETY: NEON is always present on aarch64
    unsafe {
        simd::neon::fdct_quant(data, &c.dv, blk)
    };
    #[cfg(target_arch = "x86_64")]
    // SAFETY: SSE2 is part of the x86-64 baseline
    unsafe {
        simd::sse2::fdct_quant(data, &c.dv, blk)
    };
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    fdct_quant_c(data, &c.divisors, blk);
}

struct Comp {
    id: u8,
    h: usize,
    v: usize,
    tq: usize,
    wib: usize,
    hib: usize,
    /// padded row width of the component buffer (`wib * 8`)
    pw: usize,
    #[cfg_attr(any(target_arch = "aarch64", target_arch = "x86_64"), allow(dead_code))]
    divisors: [(u32, u32, u32); 64],
    dv: Divisors,
    dc_tbl: usize,
    ac_tbl: usize,
}

struct Huff {
    code: [u32; 256],
    size: [u8; 256],
}

fn make_huff(bits: &[u8; 17], vals: &[u8]) -> Huff {
    let mut sizes = Vec::new();
    for l in 1..=16 {
        for _ in 0..bits[l] {
            sizes.push(l as u8);
        }
    }
    let mut codes = vec![0u32; sizes.len()];
    let mut code = 0u32;
    let mut si = sizes.first().copied().unwrap_or(0);
    let mut k = 0;
    while k < sizes.len() {
        while k < sizes.len() && sizes[k] == si {
            codes[k] = code;
            code += 1;
            k += 1;
        }
        code <<= 1;
        si += 1;
    }
    let mut h = Huff {
        code: [0; 256],
        size: [0; 256],
    };
    for (i, &v) in vals.iter().enumerate() {
        h.code[v as usize] = codes[i];
        h.size[v as usize] = sizes[i];
    }
    h
}

/// Huffman bit sink (`jchuff.c` with a 64-bit `put_buffer`): bits are collected in a 64-bit buffer and written 8
/// bytes at a time; a word without an `FF` byte needs no stuffing and is copied in one go.
struct BitOut {
    out: Vec<u8>,
    /// pending bits, right-aligned (`n` valid)
    acc: u64,
    n: u32,
}

impl BitOut {
    /// Appends the low `size` bits of `code` (`size` <= 32).
    #[inline(always)]
    fn put(&mut self, code: u32, size: u32) {
        let code = code as u64 & ((1u64 << size) - 1);
        if self.n + size <= 64 {
            // (size 0 with n 64 does not occur: a full buffer is written out first)
            self.acc = (self.acc << size) | code;
            self.n += size;
            if self.n == 64 {
                self.emit64(self.acc);
                self.n = 0;
                self.acc = 0;
            }
            return;
        }
        let room = 64 - self.n;
        let rest = size - room;
        let word = if room == 0 {
            self.acc
        } else {
            (self.acc << room) | (code >> rest)
        };
        self.emit64(word);
        self.acc = code & ((1u64 << rest) - 1);
        self.n = rest;
    }
    #[inline(always)]
    fn emit64(&mut self, word: u64) {
        let nw = !word;
        if nw.wrapping_sub(0x0101_0101_0101_0101) & !nw & 0x8080_8080_8080_8080 == 0 {
            self.out.extend_from_slice(&word.to_be_bytes());
            return;
        }
        for b in word.to_be_bytes() {
            self.out.push(b);
            if b == 0xff {
                self.out.push(0);
            }
        }
    }
    fn flush(&mut self) {
        // fill_bits: pad the remaining bits with 1 to a byte boundary, then write the whole bytes (with stuffing)
        let pad = (8 - self.n % 8) % 8;
        if pad > 0 {
            self.acc = (self.acc << pad) | ((1u64 << pad) - 1);
            self.n += pad;
        }
        while self.n >= 8 {
            let b = (self.acc >> (self.n - 8)) as u8;
            self.out.push(b);
            if b == 0xff {
                self.out.push(0);
            }
            self.n -= 8;
        }
    }
}

fn nbits(v: i32) -> u32 {
    32 - (v as u32).leading_zeros()
}

/// Coefficients in zigzag order + bit mask of the nonzero ones (bit `i` = `zz[i] != 0`)
#[inline(always)]
fn zigzag_mask(coef: &[i16; 64]) -> ([i16; 64], u64) {
    #[cfg(target_arch = "aarch64")]
    // SAFETY: NEON is always present on aarch64
    return unsafe { simd::neon::zigzag_mask(coef) };
    #[cfg(not(target_arch = "aarch64"))]
    {
        let zz: [i16; 64] = std::array::from_fn(|i| coef[NATURAL[i]]);
        #[cfg(target_arch = "x86_64")]
        // SAFETY: SSE2 is part of the x86-64 baseline
        let mask = unsafe { simd::sse2::nonzero_mask(&zz) };
        #[cfg(not(target_arch = "x86_64"))]
        let mask = zz
            .iter()
            .enumerate()
            .fold(0u64, |m, (i, &v)| m | ((v != 0) as u64) << i);
        (zz, mask)
    }
}

#[inline(always)]
fn encode_block(bo: &mut BitOut, coef: &[i16; 64], last_dc: &mut i32, dc: &Huff, ac: &Huff) {
    let mut temp = coef[0] as i32 - *last_dc;
    *last_dc = coef[0] as i32;
    let mut temp2 = temp;
    if temp < 0 {
        temp = -temp;
        temp2 -= 1;
    }
    let nb = nbits(temp);
    // code and magnitude bits in one put (<= 16 + 11 bits)
    bo.put(
        (dc.code[nb as usize] << nb) | (temp2 as u32 & ((1u32 << nb) - 1)),
        dc.size[nb as usize] as u32 + nb,
    );
    // zigzag order + nonzero AC bit mask (the libjpeg-turbo SIMD encoder path): only the nonzero
    // coefficients are visited; the run length is the index difference. Output is identical to the coefficient-by-coefficient loop.
    let (zz, mask) = zigzag_mask(coef);
    let mut mask = mask & !1;
    let mut last = 0usize;
    while mask != 0 {
        let k = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        let mut r = k - last - 1;
        last = k;
        let mut t = zz[k] as i32;
        while r > 15 {
            bo.put(ac.code[0xf0], ac.size[0xf0] as u32);
            r -= 16;
        }
        let mut t2 = t;
        if t < 0 {
            t = -t;
            t2 -= 1;
        }
        let nb = nbits(t);
        let sym = (r << 4) + nb as usize;
        bo.put(
            (ac.code[sym] << nb) | (t2 as u32 & ((1u32 << nb) - 1)),
            ac.size[sym] as u32 + nb,
        );
    }
    if last < 63 {
        bo.put(ac.code[0], ac.size[0] as u32);
    }
}

fn be16(o: &mut Vec<u8>, v: usize) {
    o.extend_from_slice(&[(v >> 8) as u8, v as u8]);
}

/// `rgb_ycc_convert` of one row (i32 instead of JLONG: the largest intermediate sum
/// 65536·255 + (128 << 16) + 32767 < 2^25 does not overflow; the result is identical)
#[inline(always)]
fn rgb_ycc_row(px: &[u32], y: &mut [u8], cb: &mut [u8], cr: &mut [u8]) {
    const SB: i32 = 16;
    let fix = |x: f64| (x * 65536.0 + 0.5) as i64 as i32;
    let (yr, yg, yb) = (fix(0.29900), fix(0.58700), fix(0.11400));
    let (br, bg, bb) = (-fix(0.16874), -fix(0.33126), fix(0.5));
    let (rr, rg, rb) = (fix(0.5), -fix(0.41869), -fix(0.08131));
    let half = 1i32 << 15;
    let off = (128i32 << SB) + half - 1;
    for (((&v, yo), cbo), cro) in px
        .iter()
        .zip(y.iter_mut())
        .zip(cb.iter_mut())
        .zip(cr.iter_mut())
    {
        let (r, g, b) = (
            (v >> 24) as i32 & 255,
            (v >> 16) as i32 & 255,
            (v >> 8) as i32 & 255,
        );
        *yo = ((yr * r + yg * g + yb * b + half) >> SB) as u8;
        *cbo = ((br * r + bg * g + bb * b + off) >> SB) as u8;
        *cro = ((rr * r + rg * g + rb * b + off) >> SB) as u8;
    }
}

/// Full-size component row (`w` samples) into a padded buffer row: right edge expanded with the last sample
#[inline(always)]
fn put_row(d: &mut [u8], r: &[u8]) {
    let w = r.len();
    d[..w].copy_from_slice(r);
    let last = r[w - 1];
    d[w..].fill(last);
}

/// `h2v2_downsample` of one output row from two full-size rows (`w` samples each): input expanded to
/// `output_cols * 2` (edge clamping), bias 1,2,1,2... The inner region (`2·ox+1 < w`) uses unchecked u16 sums
/// (vectorizes), the remaining columns clamp at the edge.
#[inline(always)]
fn h2v2_row(r0: &[u8], r1: &[u8], d: &mut [u8]) {
    let w = r0.len();
    let pw = d.len();
    let inner = (w / 2).min(pw);
    for (ox, (o, (a, b))) in d[..inner]
        .iter_mut()
        .zip(r0.chunks_exact(2).zip(r1.chunks_exact(2)))
        .enumerate()
    {
        let s = a[0] as u16 + a[1] as u16 + b[0] as u16 + b[1] as u16;
        *o = ((s + 1 + (ox & 1) as u16) >> 2) as u8;
    }
    for ox in inner..pw {
        let at = |r: &[u8], x: usize| r[x.min(w - 1)] as u32;
        let s = at(r0, 2 * ox) + at(r0, 2 * ox + 1) + at(r1, 2 * ox) + at(r1, 2 * ox + 1);
        d[ox] = ((s + 1 + (ox & 1) as u32) >> 2) as u8;
    }
}

/// Builds the component rows of iMCU row `my` (libjpeg's prep controller: colour conversion, edge expansion to
/// a multiple of `max_v` rows by repeating the last image row, downsampling, then repeating the last produced row
/// down to the full iMCU height). `bufs[c]` holds `v * 8` rows of `pw` samples.
struct Prep {
    /// full-size converted rows (Y, Cb, Cr) of the two source rows of a chroma pair
    yrow: [Vec<u8>; 2],
    cbrow: [Vec<u8>; 2],
    crrow: [Vec<u8>; 2],
    /// the last real downsampled chroma rows (repeated below the image)
    last_c: [Vec<u8>; 2],
}

impl Prep {
    /// The integer loops are compiled a second time with AVX2 enabled (runtime-selected on x86-64; the
    /// arithmetic is the same, only the vector width differs).
    fn fill(&mut self, p: &Image, color: bool, my: usize, comps: &[Comp], bufs: &mut [Vec<u8>]) {
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") {
            #[target_feature(enable = "avx2")]
            unsafe fn fill_avx2(
                s: &mut Prep,
                p: &Image,
                color: bool,
                my: usize,
                comps: &[Comp],
                bufs: &mut [Vec<u8>],
            ) {
                s.fill_impl(p, color, my, comps, bufs)
            }
            // SAFETY: AVX2 verified at runtime
            return unsafe { fill_avx2(self, p, color, my, comps, bufs) };
        }
        self.fill_impl(p, color, my, comps, bufs)
    }

    #[inline(always)]
    fn fill_impl(
        &mut self,
        p: &Image,
        color: bool,
        my: usize,
        comps: &[Comp],
        bufs: &mut [Vec<u8>],
    ) {
        let (w, h) = (p.w, p.h);
        if !color {
            let pw = comps[0].pw;
            for (r, d) in bufs[0].chunks_exact_mut(pw).enumerate() {
                d[..w].copy_from_slice(p.row((my * 8 + r).min(h - 1)));
                let last = d[w - 1];
                d[w..].fill(last);
            }
            return;
        }
        // 4:2:0: chroma rows produced from the image rows 0..ceil(h/2)*2 (row h-1 repeated), later rows repeat
        // the last produced chroma row
        let src = |y: usize| p.word_row(y.min(h - 1));
        let produced = h.div_ceil(2);
        let (pwy, pwc) = (comps[0].pw, comps[1].pw);
        let (yb, rest) = bufs.split_at_mut(1);
        let (cbb, crb) = rest.split_at_mut(1);
        for j in 0..8 {
            for k in 0..2 {
                let y = my * 16 + 2 * j + k;
                rgb_ycc_row(
                    src(y),
                    &mut self.yrow[k],
                    &mut self.cbrow[k],
                    &mut self.crrow[k],
                );
                put_row(
                    &mut yb[0][(2 * j + k) * pwy..(2 * j + k + 1) * pwy],
                    &self.yrow[k],
                );
            }
            let oc = my * 8 + j;
            let (dcb, dcr) = (
                &mut cbb[0][j * pwc..(j + 1) * pwc],
                &mut crb[0][j * pwc..(j + 1) * pwc],
            );
            if oc < produced {
                h2v2_row(&self.cbrow[0], &self.cbrow[1], dcb);
                h2v2_row(&self.crrow[0], &self.crrow[1], dcr);
                if oc == produced - 1 {
                    self.last_c[0].clear();
                    self.last_c[0].extend_from_slice(dcb);
                    self.last_c[1].clear();
                    self.last_c[1].extend_from_slice(dcr);
                }
            } else {
                dcb.copy_from_slice(&self.last_c[0]);
                dcr.copy_from_slice(&self.last_c[1]);
            }
        }
    }
}

/// `pixGenerateJpegData(pix, 0, quality)`: (JPEG bytes, spp). Input is 8 bpp gray or 32 bpp.
///
/// Like libjpeg, the image is processed one iMCU row at a time (colour conversion + downsampling into a
/// row buffer, then FDCT, quantization and Huffman coding of its MCUs).
pub fn encode_pix(p: &Image, quality: i32) -> (Vec<u8>, u32) {
    let (w, h) = (p.w, p.h);
    let color = p.depth == 32;
    let ncomp = if color { 3 } else { 1 };
    let (max_h, max_v) = if color { (2, 2) } else { (1, 1) };
    let total_imcu_rows = h.div_ceil(max_v * 8);
    let mcus_per_row = w.div_ceil(max_h * 8);
    let qt = [
        quant_table(&STD_LUM_Q, quality),
        quant_table(&STD_CHR_Q, quality),
    ];
    let mut comps = Vec::new();
    for c in 0..ncomp {
        let (hs, vs) = if c == 0 && color { (2, 2) } else { (1, 1) };
        let wib = (w * hs).div_ceil(max_h * 8);
        let hib = (h * vs).div_ceil(max_v * 8);
        let tq = if c == 0 { 0 } else { 1 };
        let mut divisors = [(0, 0, 0); 64];
        for i in 0..64 {
            divisors[i] = reciprocal((qt[tq][i] as u32) << 3);
        }
        let dv = Divisors::new(&divisors);
        comps.push(Comp {
            id: c as u8 + 1,
            h: hs,
            v: vs,
            tq,
            wib,
            hib,
            pw: wib * 8,
            divisors,
            dv,
            dc_tbl: tq,
            ac_tbl: tq,
        });
    }
    let huff_dc = [
        make_huff(&BITS_DC_LUM, &VAL_DC),
        make_huff(&BITS_DC_CHR, &VAL_DC),
    ];
    let huff_ac = [
        make_huff(&BITS_AC_LUM, &VAL_AC_LUM),
        make_huff(&BITS_AC_CHR, &VAL_AC_CHR),
    ];

    // markers
    let mut o = vec![0xff, 0xd8];
    o.extend_from_slice(&[0xff, 0xe0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1]);
    if p.xres != 0 && p.yres != 0 {
        o.push(1);
        be16(&mut o, p.xres as usize);
        be16(&mut o, p.yres as usize);
    } else {
        o.extend_from_slice(&[0, 0, 1, 0, 1]);
    }
    o.extend_from_slice(&[0, 0]);
    for t in 0..if color { 2 } else { 1 } {
        o.extend_from_slice(&[0xff, 0xdb, 0, 67, t as u8]);
        for &k in &NATURAL {
            o.push(qt[t][k] as u8);
        }
    }
    o.extend_from_slice(&[0xff, 0xc0]);
    be16(&mut o, 3 * ncomp + 8);
    o.push(8);
    be16(&mut o, h);
    be16(&mut o, w);
    o.push(ncomp as u8);
    for c in &comps {
        o.extend_from_slice(&[c.id, ((c.h << 4) + c.v) as u8, c.tq as u8]);
    }
    let dht = |o: &mut Vec<u8>, class: u8, idx: u8, bits: &[u8; 17], vals: &[u8]| {
        o.extend_from_slice(&[0xff, 0xc4]);
        be16(o, 2 + 1 + 16 + vals.len());
        o.push((class << 4) | idx);
        o.extend_from_slice(&bits[1..]);
        o.extend_from_slice(vals);
    };
    dht(&mut o, 0, 0, &BITS_DC_LUM, &VAL_DC);
    dht(&mut o, 1, 0, &BITS_AC_LUM, &VAL_AC_LUM);
    if color {
        dht(&mut o, 0, 1, &BITS_DC_CHR, &VAL_DC);
        dht(&mut o, 1, 1, &BITS_AC_CHR, &VAL_AC_CHR);
    }
    o.extend_from_slice(&[0xff, 0xda]);
    be16(&mut o, 2 * ncomp + 6);
    o.push(ncomp as u8);
    for c in &comps {
        o.extend_from_slice(&[c.id, ((c.dc_tbl << 4) + c.ac_tbl) as u8]);
    }
    o.extend_from_slice(&[0, 63, 0]);

    // entropy-coded data, one iMCU row at a time
    let mut bo = BitOut {
        out: o,
        acc: 0,
        n: 0,
    };
    bo.out.reserve(w * h / 4);
    let mut last_dc = vec![0i32; ncomp];
    let interleaved = ncomp > 1;
    let mcus_x = if interleaved {
        mcus_per_row
    } else {
        comps[0].wib
    };
    let mut bufs: Vec<Vec<u8>> = comps.iter().map(|c| vec![0u8; c.pw * c.v * 8]).collect();
    let mut prep = Prep {
        yrow: [vec![0; w], vec![0; w]],
        cbrow: [vec![0; w], vec![0; w]],
        crrow: [vec![0; w], vec![0; w]],
        last_c: [Vec::new(), Vec::new()],
    };
    let mut ws = [0i16; 64];
    let mut blk = [0i16; 64];
    for my in 0..total_imcu_rows {
        prep.fill(p, color, my, &comps, &mut bufs);
        for mx in 0..mcus_x {
            for (ci, c) in comps.iter().enumerate() {
                let (mw, mh) = if interleaved { (c.h, c.v) } else { (1, 1) };
                let last_col_width = if c.wib % mw == 0 { mw } else { c.wib % mw };
                let last_row_height = if c.hib % mh == 0 { mh } else { c.hib % mh };
                let blockcnt = if mx < mcus_x - 1 { mw } else { last_col_width };
                let mut prev_dc = 0i16;
                let mut row_last_dc = 0i16;
                for yi in 0..mh {
                    let real_row = my < total_imcu_rows - 1 || yi < last_row_height;
                    for bi in 0..mw {
                        if real_row && bi < blockcnt {
                            let x0 = (mx * mw + bi) * 8;
                            for r in 0..8 {
                                let off = (yi * 8 + r) * c.pw + x0;
                                for (o, &v) in
                                    ws[r * 8..r * 8 + 8].iter_mut().zip(&bufs[ci][off..off + 8])
                                {
                                    *o = v as i16 - 128;
                                }
                            }
                            fdct_quant(&ws, c, &mut blk);
                        } else {
                            blk = [0; 64];
                            blk[0] = if real_row { prev_dc } else { row_last_dc };
                        }
                        prev_dc = blk[0];
                        encode_block(
                            &mut bo,
                            &blk,
                            &mut last_dc[ci],
                            &huff_dc[c.dc_tbl],
                            &huff_ac[c.ac_tbl],
                        );
                    }
                    row_last_dc = prev_dc;
                }
            }
        }
    }
    bo.flush();
    let mut out = bo.out;
    out.extend_from_slice(&[0xff, 0xd9]);
    (out, ncomp as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The platform FDCT + quantization equals the C code (`jpeg_fdct_islow` + `quantize`) for every
    /// 8-bit block tried: random, flat, extremes (all -128 / 127, random ±), checkerboards and the sign patterns
    /// of every DCT basis function (which maximise single coefficients).
    #[test]
    fn fdct_quantization_matches_c() {
        let mut st = 0x1234_5678_9abc_def1u64;
        let mut rnd = move || {
            st ^= st << 13;
            st ^= st >> 7;
            st ^= st << 17;
            st
        };
        let basis = |u: usize, v: usize, i: usize| {
            ((((2 * (i % 8) + 1) * u) as f64 * std::f64::consts::PI / 16.0).cos()
                * (((2 * (i / 8) + 1) * v) as f64 * std::f64::consts::PI / 16.0).cos())
                >= 0.0
        };
        for quality in [1, 5, 25, 50, 75, 90, 100] {
            for chroma in [false, true] {
                let qt = quant_table(if chroma { &STD_CHR_Q } else { &STD_LUM_Q }, quality);
                let divisors: [(u32, u32, u32); 64] =
                    std::array::from_fn(|i| reciprocal((qt[i] as u32) << 3));
                let dv = Divisors::new(&divisors);
                for it in 0..20_000 {
                    let (u, v, neg) = ((it / 6) % 8, (it / 48) % 8, (it / 384) % 2 == 1);
                    let ws: [i16; 64] = std::array::from_fn(|i| match it % 6 {
                        0 => (rnd() % 256) as i16 - 128,
                        1 => ((rnd() % 256) as i16 - 128) / 16 * 16,
                        2 => {
                            if rnd() & 1 == 0 {
                                -128
                            } else {
                                127
                            }
                        }
                        3 => {
                            if (i / 8 + i % 8) % 2 == 0 {
                                -128
                            } else {
                                127
                            }
                        }
                        4 => {
                            if basis(u, v, i) != neg {
                                127
                            } else {
                                -128
                            }
                        }
                        _ => {
                            if basis(u, v, i) != neg {
                                127 - (rnd() % 8) as i16
                            } else {
                                -128 + (rnd() % 8) as i16
                            }
                        }
                    });
                    let mut b = [0i16; 64];
                    fdct_quant_c(&ws, &divisors, &mut b);
                    #[cfg(target_arch = "aarch64")]
                    {
                        let mut a = [0i16; 64];
                        // SAFETY: NEON is always present on aarch64
                        unsafe { simd::neon::fdct_quant(&ws, &dv, &mut a) };
                        assert_eq!(a, b, "neon q={quality} it={it} {ws:?}");
                    }
                    #[cfg(target_arch = "x86_64")]
                    {
                        let mut a = [0i16; 64];
                        // SAFETY: SSE2 is part of the x86-64 baseline
                        unsafe { simd::sse2::fdct_quant(&ws, &dv, &mut a) };
                        assert_eq!(a, b, "sse2 q={quality} it={it} {ws:?}");
                    }
                    let _ = &dv;
                }
            }
        }
    }

    /// `TESSEROXIDE_BENCH_IMG=file cargo test --release --lib jpegenc_speed -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn jpegenc_speed() {
        let Ok(f) = std::env::var("TESSEROXIDE_BENCH_IMG") else {
            return;
        };
        let img = crate::io::read_images(&f)
            .unwrap()
            .remove(0)
            .tesseract_input();
        let mut sum = 0u64;
        for _ in 0..5 {
            let t = std::time::Instant::now();
            let (d, _) = encode_pix(&img, 75);
            sum = d
                .iter()
                .fold(sum, |a, &b| a.wrapping_mul(31).wrapping_add(b as u64));
            eprintln!(
                "{}x{} d={}: {:.2} ms ({} bytes)",
                img.w,
                img.h,
                img.depth,
                t.elapsed().as_secs_f64() * 1e3,
                d.len()
            );
        }
        eprintln!("checksum {sum:016x}");
    }

    #[test]
    fn reciprocal_matches_division() {
        for q in 1..=255u32 {
            let d = q << 3;
            let (recip, corr, shift) = reciprocal(d);
            for t in 0..4096u32 {
                let got = ((t + corr) as u64 * recip as u64) >> shift;
                assert_eq!(got as u32, (t + d / 2) / d, "q={q} t={t}");
            }
        }
    }
}
