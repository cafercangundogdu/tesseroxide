// Derived from OpenJPEG 2.5.4 (https://github.com/uclouvain/openjpeg),
// BSD-2-Clause: src/lib/openjp2/ht_dec.c
//   Copyright (c) 2021, Aous Naman
//   Copyright (c) 2021, Kakadu Software Pty Ltd, Australia
//   Copyright (c) 2021, The University of New South Wales, Australia
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 6.

//! HTJ2K (JPEG 2000 Part 15, high throughput) code block decoder: bit-exact port of OpenJPEG 2.5.4 `ht_dec.c`
//! (`opj_t1_ht_decode_cblk`) — MEL, VLC (backward growing), MagSgn / SPP (forward growing) and
//! MRP bit streams, cleanup + significance propagation + magnitude refinement passes.
//!
//! OpenJPEG readers initially read 1–4 bytes one at a time depending on address alignment; since the bit stream
//! (including bit stuffing after 0xFF) is independent of the read fragmentation, it is read byte by byte here.
use super::ht_tables::{VLC_TBL0, VLC_TBL1};

/// MEL decoder (`dec_mel_t`)
struct Mel<'a> {
    d: &'a [u8],
    pos: usize,
    tmp: u64,
    bits: i32,
    size: i32,
    unstuff: bool,
    k: i32,
    num_runs: i32,
    runs: u64,
}

impl<'a> Mel<'a> {
    fn byte(&self, i: usize) -> u32 {
        self.d.get(i).copied().unwrap_or(0) as u32
    }

    /// `mel_init` (4-byte aligned start is assumed)
    fn new(d: &'a [u8], lcup: usize, scup: usize) -> Option<Mel<'a>> {
        let mut m = Mel {
            d,
            pos: lcup - scup,
            tmp: 0,
            bits: 0,
            size: scup as i32 - 1,
            unstuff: false,
            k: 0,
            num_runs: 0,
            runs: 0,
        };
        for _ in 0..4 {
            if m.unstuff && m.byte(m.pos) > 0x8f {
                return None;
            }
            let mut v = if m.size > 0 {
                m.byte(m.pos) as u64
            } else {
                0xff
            };
            if m.size == 1 {
                v |= 0xf;
            }
            if m.size > 0 {
                m.pos += 1;
            }
            m.size -= 1;
            let d_bits = 8 - m.unstuff as i32;
            m.tmp = (m.tmp << d_bits) | v;
            m.bits += d_bits;
            m.unstuff = v & 0xff == 0xff;
        }
        m.tmp <<= 64 - m.bits;
        Some(m)
    }

    /// `mel_read`
    fn read(&mut self) {
        if self.bits > 32 {
            return;
        }
        for _ in 0..4 {
            let v = if self.size > 0 {
                let mut b = self.byte(self.pos);
                if self.size == 1 {
                    b |= 0xf;
                }
                self.pos += 1;
                self.size -= 1;
                b
            } else {
                0xff
            };
            let d_bits = 8 - self.unstuff as i32;
            let sh = 64 - self.bits - d_bits;
            if sh >= 0 {
                self.tmp |= (v as u64) << sh;
            } else {
                self.tmp |= (v as u64) >> (-sh);
            }
            self.bits += d_bits;
            self.unstuff = v & 0xff == 0xff;
        }
    }

    /// `mel_decode`
    fn decode(&mut self) {
        const MEL_EXP: [i32; 13] = [0, 0, 0, 1, 1, 1, 2, 2, 2, 3, 3, 4, 5];
        if self.bits < 6 {
            self.read();
        }
        while self.bits >= 6 && self.num_runs < 8 {
            let eval = MEL_EXP[self.k as usize];
            let run;
            if self.tmp & (1u64 << 63) != 0 {
                let r = (1 << eval) - 1;
                self.k = if self.k + 1 < 12 { self.k + 1 } else { 12 };
                self.tmp <<= 1;
                self.bits -= 1;
                run = r << 1;
            } else {
                let r = ((self.tmp >> (63 - eval)) as i32) & ((1 << eval) - 1);
                self.k = if self.k - 1 > 0 { self.k - 1 } else { 0 };
                self.tmp <<= eval + 1;
                self.bits -= eval + 1;
                run = (r << 1) + 1;
            }
            let e = self.num_runs * 7;
            self.runs &= !(0x3fu64 << e);
            self.runs |= (run as u64) << e;
            self.num_runs += 1;
        }
    }

    /// `mel_get_run`
    fn get_run(&mut self) -> i32 {
        if self.num_runs == 0 {
            self.decode();
        }
        let t = (self.runs & 0x7f) as i32;
        self.runs >>= 7;
        self.num_runs -= 1;
        t
    }
}

/// Backward growing stream (`rev_struct_t`: VLC or MRP). Feeds 0 when exhausted.
struct Rev<'a> {
    d: &'a [u8],
    pos: isize,
    tmp: u64,
    bits: u32,
    size: i32,
    unstuff: bool,
}

impl<'a> Rev<'a> {
    fn next(&mut self) -> u64 {
        if self.size > 0 {
            let b = if self.pos >= 0 {
                self.d.get(self.pos as usize).copied().unwrap_or(0)
            } else {
                0
            };
            self.pos -= 1;
            self.size -= 1;
            b as u64
        } else {
            0
        }
    }
    fn push(&mut self, d: u64) {
        let d_bits = 8 - (self.unstuff && (d & 0x7f) == 0x7f) as u32;
        if self.bits < 64 {
            self.tmp |= d << self.bits;
        }
        self.bits += d_bits;
        self.unstuff = d > 0x8f;
    }
    /// `rev_init` (VLC)
    fn vlc(d: &'a [u8], lcup: usize, scup: usize) -> Rev<'a> {
        let p = lcup as isize - 2;
        let first = d.get(p as usize).copied().unwrap_or(0) as u64;
        let tmp = first >> 4;
        // OpenJPEG `ht_dec.c:490` (`rev_init`): `vlcp->unstuff = (d | 0xF) > 0x8F;` — the expression is
        // carried over bit-exactly. Since the low nibble is already 0xF before the comparison, the result
        // is identical to `first > 0x8f`; that is why clippy::ineffective_bit_mask gives a false positive.
        #[allow(clippy::ineffective_bit_mask)]
        let mut r = Rev {
            d,
            pos: p - 1,
            tmp,
            bits: 4 - ((tmp & 7) == 7) as u32,
            size: scup as i32 - 2,
            unstuff: (first | 0xf) > 0x8f,
        };
        r.fill();
        r
    }
    /// `rev_init_mrp`
    fn mrp(d: &'a [u8], lcup: usize, len2: usize) -> Rev<'a> {
        let mut r = Rev {
            d,
            pos: (lcup + len2) as isize - 1,
            tmp: 0,
            bits: 0,
            size: len2 as i32,
            unstuff: true,
        };
        r.fill();
        r
    }
    fn fill(&mut self) {
        while self.bits < 32 {
            // four bytes at a time (`rev_read`), each pushed exactly as the byte loop does
            if self.size > 3 && self.pos >= 3 && (self.pos as usize) < self.d.len() {
                let p = self.pos as usize;
                let w: [u8; 4] = self.d[p - 3..=p].try_into().expect("4 bytes");
                self.pos -= 4;
                self.size -= 4;
                for &b in w.iter().rev() {
                    self.push(b as u64);
                }
                continue;
            }
            let b = self.next();
            self.push(b);
        }
    }
    /// `rev_fetch` / `rev_fetch_mrp`
    fn fetch(&mut self) -> u32 {
        self.fill();
        self.tmp as u32
    }
    /// `rev_advance`
    fn advance(&mut self, n: u32) -> u32 {
        self.tmp = if n >= 64 { 0 } else { self.tmp >> n };
        self.bits = self.bits.wrapping_sub(n);
        self.tmp as u32
    }
}

/// Forward growing stream (`frwd_struct_t`: MagSgn X=0xFF, SPP X=0).
struct Frwd<'a> {
    d: &'a [u8],
    pos: usize,
    tmp: u64,
    bits: u32,
    unstuff: bool,
    size: i32,
    x: u64,
}

impl<'a> Frwd<'a> {
    fn new(d: &'a [u8], start: usize, size: i32, x: u64) -> Frwd<'a> {
        let mut f = Frwd {
            d,
            pos: start,
            tmp: 0,
            bits: 0,
            unstuff: false,
            size,
            x,
        };
        f.fill();
        f
    }
    fn fill(&mut self) {
        while self.bits < 32 {
            // four bytes at a time (`frwd_read`); `bits` < 32 here, so the 32 new bits fit without the guard
            if self.size > 3 && self.pos + 4 <= self.d.len() {
                let w: [u8; 4] = self.d[self.pos..self.pos + 4].try_into().expect("4 bytes");
                self.pos += 4;
                self.size -= 4;
                for b in w {
                    self.tmp |= (b as u64) << self.bits;
                    self.bits += 8 - self.unstuff as u32;
                    self.unstuff = b == 0xff;
                }
                continue;
            }
            let b = if self.size > 0 {
                let b = self.d.get(self.pos).copied().unwrap_or(0) as u64;
                self.pos += 1;
                b
            } else {
                self.x
            };
            self.size -= 1;
            if self.bits < 64 {
                self.tmp |= b << self.bits;
            }
            self.bits += 8 - self.unstuff as u32;
            self.unstuff = b & 0xff == 0xff;
        }
    }
    fn fetch(&mut self) -> u32 {
        self.fill();
        self.tmp as u32
    }
    fn advance(&mut self, n: u32) {
        self.tmp = if n >= 64 { 0 } else { self.tmp >> n };
        self.bits = self.bits.wrapping_sub(n);
    }
}

const DEC: [u8; 8] = [
    3 | (5 << 2) | (5 << 5),
    1 | (1 << 5),
    2 | (2 << 5),
    1 | (1 << 5),
    3 | (1 << 2) | (3 << 5),
    1 | (1 << 5),
    2 | (2 << 5),
    1 | (1 << 5),
];

#[inline]
fn mask(n: u32) -> u32 {
    1u32.wrapping_shl(n).wrapping_sub(1)
}

/// `decode_init_uvlc`
fn decode_init_uvlc(mut vlc: u32, mode: u32, u: &mut [u32; 2]) -> u32 {
    let mut consumed = 0;
    if mode == 0 {
        u[0] = 1;
        u[1] = 1;
    } else if mode <= 2 {
        let mut d = DEC[(vlc & 7) as usize] as u32;
        vlc >>= d & 3;
        consumed += d & 3;
        let sl = (d >> 2) & 7;
        consumed += sl;
        d = (d >> 5) + (vlc & mask(sl));
        u[0] = if mode == 1 { d + 1 } else { 1 };
        u[1] = if mode == 1 { 1 } else { d + 1 };
    } else if mode == 3 {
        let mut d1 = DEC[(vlc & 7) as usize] as u32;
        vlc >>= d1 & 3;
        consumed += d1 & 3;
        if (d1 & 3) > 2 {
            u[1] = (vlc & 1) + 1 + 1;
            consumed += 1;
            vlc >>= 1;
            let sl = (d1 >> 2) & 7;
            consumed += sl;
            d1 = (d1 >> 5) + (vlc & mask(sl));
            u[0] = d1 + 1;
        } else {
            let mut d2 = DEC[(vlc & 7) as usize] as u32;
            vlc >>= d2 & 3;
            consumed += d2 & 3;
            let sl = (d1 >> 2) & 7;
            consumed += sl;
            d1 = (d1 >> 5) + (vlc & mask(sl));
            u[0] = d1 + 1;
            vlc = vlc.wrapping_shr(sl);
            let sl = (d2 >> 2) & 7;
            consumed += sl;
            d2 = (d2 >> 5) + (vlc & mask(sl));
            u[1] = d2 + 1;
        }
    } else if mode == 4 {
        let mut d1 = DEC[(vlc & 7) as usize] as u32;
        vlc >>= d1 & 3;
        consumed += d1 & 3;
        let mut d2 = DEC[(vlc & 7) as usize] as u32;
        vlc >>= d2 & 3;
        consumed += d2 & 3;
        let sl = (d1 >> 2) & 7;
        consumed += sl;
        d1 = (d1 >> 5) + (vlc & mask(sl));
        u[0] = d1 + 3;
        vlc = vlc.wrapping_shr(sl);
        let sl = (d2 >> 2) & 7;
        consumed += sl;
        d2 = (d2 >> 5) + (vlc & mask(sl));
        u[1] = d2 + 3;
    }
    consumed
}

/// `decode_noninit_uvlc`
fn decode_noninit_uvlc(mut vlc: u32, mode: u32, u: &mut [u32; 2]) -> u32 {
    let mut consumed = 0;
    if mode == 0 {
        u[0] = 1;
        u[1] = 1;
    } else if mode <= 2 {
        let mut d = DEC[(vlc & 7) as usize] as u32;
        vlc >>= d & 3;
        consumed += d & 3;
        let sl = (d >> 2) & 7;
        consumed += sl;
        d = (d >> 5) + (vlc & mask(sl));
        u[0] = if mode == 1 { d + 1 } else { 1 };
        u[1] = if mode == 1 { 1 } else { d + 1 };
    } else if mode == 3 {
        let mut d1 = DEC[(vlc & 7) as usize] as u32;
        vlc >>= d1 & 3;
        consumed += d1 & 3;
        let mut d2 = DEC[(vlc & 7) as usize] as u32;
        vlc >>= d2 & 3;
        consumed += d2 & 3;
        let sl = (d1 >> 2) & 7;
        consumed += sl;
        d1 = (d1 >> 5) + (vlc & mask(sl));
        u[0] = d1 + 1;
        vlc = vlc.wrapping_shr(sl);
        let sl = (d2 >> 2) & 7;
        consumed += sl;
        d2 = (d2 >> 5) + (vlc & mask(sl));
        u[1] = d2 + 1;
    }
    consumed
}

/// HT code block input
pub(super) struct HtInput<'a> {
    /// concatenated chunks
    pub data: &'a [u8],
    /// are there chunks (`numchunks > 0`)
    pub has_chunks: bool,
    /// (len, real_num_passes) first two segments (up to `numsegs`)
    pub segs: &'a [(u32, u32)],
    pub mb: u32,
    pub numbps: u32,
    pub w: usize,
    pub h: usize,
    pub cblksty: u32,
}

const VSC: u32 = 0x08;

/// MagSgn value of a significant sample (`sp[..] = val | ((v_n + 2) << (p - 1))`) and the current `v_n`.
#[inline(always)]
fn magsgn(ms: &mut Frwd, u_q: u32, qinf: u32, e_bit: u32, emb_bit: u32, p: u32) -> (u32, u32) {
    let ms_val = ms.fetch();
    let m_n = u_q.wrapping_sub((qinf >> e_bit) & 1);
    ms.advance(m_n);
    let val = ms_val << 31;
    let mut v_n = ms_val & mask(m_n);
    v_n |= ((qinf & (1 << emb_bit)) >> emb_bit).wrapping_shl(m_n);
    v_n |= 1;
    (
        val | v_n.wrapping_add(2).wrapping_shl(p.wrapping_sub(1)),
        v_n,
    )
}

/// `opj_t1_ht_decode_cblk`: `out` holds signed coefficients, block-sized (w*h, row stride w).
/// Error: `Err` (OpenJPEG returns `OPJ_FALSE`, the tile cannot be decoded).
pub(super) fn decode_cblk(inp: &HtInput, roishift: u32, out: &mut Vec<i32>) -> Result<(), String> {
    if roishift != 0 {
        return Err("HT: ROI not supported in code blocks".into());
    }
    let (width, height) = (inp.w as i32, inp.h as i32);
    out.clear();
    out.resize(inp.w * inp.h, 0);
    if inp.mb == 0 {
        return Ok(());
    }
    let zero_bplanes = (inp.mb + 1).wrapping_sub(inp.numbps);
    if !inp.has_chunks {
        return Ok(());
    }
    let cblk_len = inp.data.len() as u32;
    let coded = inp.data;
    let stride = width;
    let mut num_passes = inp.segs.first().map_or(0, |s| s.1);
    num_passes += inp.segs.get(1).map_or(0, |s| s.1);
    let lengths1 = if num_passes > 0 {
        inp.segs.first().map_or(0, |s| s.0)
    } else {
        0
    };
    let lengths2 = if num_passes > 1 {
        inp.segs.get(1).map_or(0, |s| s.0)
    } else {
        0
    };
    let mut sigma1 = [0u32; 132];
    let mut sigma2 = [0u32; 132];
    let mut mbr1 = [0u32; 132];
    let mut mbr2 = [0u32; 132];
    let mut line_state = [0u8; 528];
    if num_passes > 1 && lengths2 == 0 {
        num_passes = 1;
    }
    if num_passes > 3 {
        return Err("HT: more than 3 passes".into());
    }
    if inp.mb > 30 {
        return Err("HT: Mb > 30".into());
    }
    if zero_bplanes > inp.mb {
        return Err("HT: invalid zero bit-plane count".into());
    } else if zero_bplanes == inp.mb && num_passes > 1 {
        num_passes = 1;
    }
    let p = inp.numbps;
    let zero_bplanes_p1 = zero_bplanes + 1;
    if lengths1 < 2 || lengths1 > cblk_len || lengths1.wrapping_add(lengths2) > cblk_len {
        return Err("HT: invalid code block lengths".into());
    }
    let lcup = lengths1 as usize;
    let scup = ((coded[lcup - 1] as usize) << 4) + (coded[lcup - 2] as usize & 0xf);
    if scup < 2 || scup > lcup || scup > 4079 {
        return Err("HT: invalid Scup".into());
    }
    let mut mel = Mel::new(coded, lcup, scup).ok_or("HT: invalid MEL")?;
    let mut vlc = Rev::vlc(coded, lcup, scup);
    let mut magsgn_s = Frwd::new(coded, 0, (lcup - scup) as i32, 0xff);
    let mut sigprop = if num_passes > 1 {
        Some(Frwd::new(coded, lengths1 as usize, lengths2 as i32, 0))
    } else {
        None
    };
    let mut magref = if num_passes > 2 {
        Some(Rev::mrp(coded, lengths1 as usize, lengths2 as usize))
    } else {
        None
    };
    let stripe_causal = inp.cblksty & VSC != 0;

    // output: u32 sign-magnitude
    let dd: &mut [i32] = out;
    let n_total = dd.len() as i64;
    macro_rules! put {
        ($i:expr, $v:expr) => {{
            let i = $i as i64;
            if i >= 0 && i < n_total {
                dd[i as usize] = $v as i32;
            }
        }};
    }
    macro_rules! get {
        ($i:expr) => {{
            let i = $i as i64;
            if i >= 0 && i < n_total {
                dd[i as usize] as u32
            } else {
                0
            }
        }};
    }

    // ---- first two lines
    let mut lsp = 0usize;
    line_state[0] = 0;
    let mut run = mel.get_run();
    let mut qinf = [0u32; 2];
    let mut c_q: u32 = 0;
    let mut sp: i64 = 0;
    let sip_is1 = true;
    let mut sip_idx = 0usize;
    let mut sip_shift: u32 = 0;
    let mut x = 0i32;
    while x < width {
        let mut u_q = [0u32; 2];
        let mut vlc_val = vlc.fetch();
        qinf[0] = VLC_TBL0[((c_q << 7) | (vlc_val & 0x7f)) as usize] as u32;
        if c_q == 0 {
            run -= 2;
            qinf[0] = if run == -1 { qinf[0] } else { 0 };
            if run < 0 {
                run = mel.get_run();
            }
        }
        c_q = ((qinf[0] & 0x10) >> 4) | ((qinf[0] & 0xe0) >> 5);
        vlc_val = vlc.advance(qinf[0] & 7);
        let sig = if sip_is1 { &mut sigma1 } else { &mut sigma2 };
        sig[sip_idx] |= (((qinf[0] & 0x30) >> 4) | ((qinf[0] & 0xc0) >> 2)) << sip_shift;
        qinf[1] = 0;
        if x + 2 < width {
            qinf[1] = VLC_TBL0[((c_q << 7) | (vlc_val & 0x7f)) as usize] as u32;
            if c_q == 0 {
                run -= 2;
                qinf[1] = if run == -1 { qinf[1] } else { 0 };
                if run < 0 {
                    run = mel.get_run();
                }
            }
            c_q = ((qinf[1] & 0x10) >> 4) | ((qinf[1] & 0xe0) >> 5);
            vlc_val = vlc.advance(qinf[1] & 7);
        }
        let sig = if sip_is1 { &mut sigma1 } else { &mut sigma2 };
        sig[sip_idx] |= ((qinf[1] & 0x30) | ((qinf[1] & 0xc0) << 2)) << (4 + sip_shift);
        sip_idx += if x & 7 != 0 { 1 } else { 0 };
        sip_shift ^= 0x10;
        let mut uvlc_mode = ((qinf[0] & 0x8) >> 3) | ((qinf[1] & 0x8) >> 2);
        if uvlc_mode == 3 {
            run -= 2;
            uvlc_mode += if run == -1 { 1 } else { 0 };
            if run < 0 {
                run = mel.get_run();
            }
        }
        let consumed = decode_init_uvlc(vlc_val, uvlc_mode, &mut u_q);
        if u_q[0] > zero_bplanes_p1 || u_q[1] > zero_bplanes_p1 {
            return Err("HT: U_q greater than zero planes + 1".into());
        }
        vlc.advance(consumed);
        let mut locs: u32 = 0xff;
        if x + 4 > width {
            locs >>= ((x + 4 - width) << 1) as u32;
        }
        locs = if height > 1 { locs } else { locs & 0x55 };
        if (((qinf[0] & 0xf0) >> 4) | (qinf[1] & 0xf0)) & !locs != 0 {
            return Err("HT: significant sample outside block".into());
        }
        // first quartet
        if qinf[0] & 0x10 != 0 {
            let (v, _) = magsgn(&mut magsgn_s, u_q[0], qinf[0], 12, 8, p);
            put!(sp, v);
        } else if locs & 0x1 != 0 {
            put!(sp, 0);
        }
        if qinf[0] & 0x20 != 0 {
            let (v, v_n) = magsgn(&mut magsgn_s, u_q[0], qinf[0], 13, 9, p);
            put!(sp + stride as i64, v);
            let t = (line_state[lsp] & 0x7f) as u32;
            let vn = 32 - v_n.leading_zeros();
            line_state[lsp] = (0x80 | t.max(vn)) as u8;
        } else if locs & 0x2 != 0 {
            put!(sp + stride as i64, 0);
        }
        lsp += 1;
        sp += 1;
        if qinf[0] & 0x40 != 0 {
            let (v, _) = magsgn(&mut magsgn_s, u_q[0], qinf[0], 14, 10, p);
            put!(sp, v);
        } else if locs & 0x4 != 0 {
            put!(sp, 0);
        }
        line_state[lsp] = 0;
        if qinf[0] & 0x80 != 0 {
            let (v, v_n) = magsgn(&mut magsgn_s, u_q[0], qinf[0], 15, 11, p);
            put!(sp + stride as i64, v);
            line_state[lsp] = (0x80 | (32 - v_n.leading_zeros())) as u8;
        } else if locs & 0x8 != 0 {
            put!(sp + stride as i64, 0);
        }
        sp += 1;
        // second quartet
        if qinf[1] & 0x10 != 0 {
            let (v, _) = magsgn(&mut magsgn_s, u_q[1], qinf[1], 12, 8, p);
            put!(sp, v);
        } else if locs & 0x10 != 0 {
            put!(sp, 0);
        }
        if qinf[1] & 0x20 != 0 {
            let (v, v_n) = magsgn(&mut magsgn_s, u_q[1], qinf[1], 13, 9, p);
            put!(sp + stride as i64, v);
            let t = (line_state[lsp] & 0x7f) as u32;
            let vn = 32 - v_n.leading_zeros();
            line_state[lsp] = (0x80 | t.max(vn)) as u8;
        } else if locs & 0x20 != 0 {
            put!(sp + stride as i64, 0);
        }
        lsp += 1;
        sp += 1;
        if qinf[1] & 0x40 != 0 {
            let (v, _) = magsgn(&mut magsgn_s, u_q[1], qinf[1], 14, 10, p);
            put!(sp, v);
        } else if locs & 0x40 != 0 {
            put!(sp, 0);
        }
        line_state[lsp] = 0;
        if qinf[1] & 0x80 != 0 {
            let (v, v_n) = magsgn(&mut magsgn_s, u_q[1], qinf[1], 15, 11, p);
            put!(sp + stride as i64, v);
            line_state[lsp] = (0x80 | (32 - v_n.leading_zeros())) as u8;
        } else if locs & 0x80 != 0 {
            put!(sp + stride as i64, 0);
        }
        sp += 1;
        x += 4;
    }

    // ---- remaining lines
    let mut y = 2i32;
    while y < height {
        sip_shift ^= 0x2;
        sip_shift &= 0xFFFF_FFEF;
        let sip_is1 = y & 4 == 0;
        let mut sip_idx = 0usize;
        let mut lsp = 0usize;
        let mut ls0 = line_state[0];
        line_state[0] = 0;
        let mut sp = (y * stride) as i64;
        let mut c_q: u32 = 0;
        let mut x = 0i32;
        while x < width {
            let mut u_q = [0u32; 2];
            c_q |= (ls0 >> 7) as u32;
            c_q |= ((line_state[lsp + 1] >> 5) & 0x4) as u32;
            let mut vlc_val = vlc.fetch();
            qinf[0] = VLC_TBL1[((c_q << 7) | (vlc_val & 0x7f)) as usize] as u32;
            if c_q == 0 {
                run -= 2;
                qinf[0] = if run == -1 { qinf[0] } else { 0 };
                if run < 0 {
                    run = mel.get_run();
                }
            }
            c_q = ((qinf[0] & 0x40) >> 5) | ((qinf[0] & 0x80) >> 6);
            vlc_val = vlc.advance(qinf[0] & 7);
            let sig = if sip_is1 { &mut sigma1 } else { &mut sigma2 };
            sig[sip_idx] |= (((qinf[0] & 0x30) >> 4) | ((qinf[0] & 0xc0) >> 2)) << sip_shift;
            qinf[1] = 0;
            if x + 2 < width {
                c_q |= (line_state[lsp + 1] >> 7) as u32;
                c_q |= ((line_state[lsp + 2] >> 5) & 0x4) as u32;
                qinf[1] = VLC_TBL1[((c_q << 7) | (vlc_val & 0x7f)) as usize] as u32;
                if c_q == 0 {
                    run -= 2;
                    qinf[1] = if run == -1 { qinf[1] } else { 0 };
                    if run < 0 {
                        run = mel.get_run();
                    }
                }
                c_q = ((qinf[1] & 0x40) >> 5) | ((qinf[1] & 0x80) >> 6);
                vlc_val = vlc.advance(qinf[1] & 7);
            }
            let sig = if sip_is1 { &mut sigma1 } else { &mut sigma2 };
            sig[sip_idx] |= ((qinf[1] & 0x30) | ((qinf[1] & 0xc0) << 2)) << (4 + sip_shift);
            sip_idx += if x & 7 != 0 { 1 } else { 0 };
            sip_shift ^= 0x10;
            let uvlc_mode = ((qinf[0] & 0x8) >> 3) | ((qinf[1] & 0x8) >> 2);
            let consumed = decode_noninit_uvlc(vlc_val, uvlc_mode, &mut u_q);
            vlc.advance(consumed);
            if (qinf[0] & 0xf0) & (qinf[0] & 0xf0).wrapping_sub(1) != 0 {
                let e = ((ls0 & 0x7f) as u32).max((line_state[lsp + 1] & 0x7f) as u32);
                u_q[0] += if e > 2 { e - 2 } else { 0 };
            }
            if (qinf[1] & 0xf0) & (qinf[1] & 0xf0).wrapping_sub(1) != 0 {
                let e =
                    ((line_state[lsp + 1] & 0x7f) as u32).max((line_state[lsp + 2] & 0x7f) as u32);
                u_q[1] += if e > 2 { e - 2 } else { 0 };
            }
            if u_q[0] > zero_bplanes_p1 || u_q[1] > zero_bplanes_p1 {
                return Err("HT: U_q greater than zero planes + 1".into());
            }
            ls0 = line_state[lsp + 2];
            line_state[lsp + 1] = 0;
            line_state[lsp + 2] = 0;
            let mut locs: u32 = 0xff;
            if x + 4 > width {
                locs >>= ((x + 4 - width) << 1) as u32;
            }
            locs = if y + 2 <= height { locs } else { locs & 0x55 };
            if (((qinf[0] & 0xf0) >> 4) | (qinf[1] & 0xf0)) & !locs != 0 {
                return Err("HT: significant sample outside block".into());
            }
            if qinf[0] & 0x10 != 0 {
                let (v, _) = magsgn(&mut magsgn_s, u_q[0], qinf[0], 12, 8, p);
                put!(sp, v);
            } else if locs & 0x1 != 0 {
                put!(sp, 0);
            }
            if qinf[0] & 0x20 != 0 {
                let (v, v_n) = magsgn(&mut magsgn_s, u_q[0], qinf[0], 13, 9, p);
                put!(sp + stride as i64, v);
                let t = (line_state[lsp] & 0x7f) as u32;
                let vn = 32 - v_n.leading_zeros();
                line_state[lsp] = (0x80 | t.max(vn)) as u8;
            } else if locs & 0x2 != 0 {
                put!(sp + stride as i64, 0);
            }
            lsp += 1;
            sp += 1;
            if qinf[0] & 0x40 != 0 {
                let (v, _) = magsgn(&mut magsgn_s, u_q[0], qinf[0], 14, 10, p);
                put!(sp, v);
            } else if locs & 0x4 != 0 {
                put!(sp, 0);
            }
            if qinf[0] & 0x80 != 0 {
                let (v, v_n) = magsgn(&mut magsgn_s, u_q[0], qinf[0], 15, 11, p);
                put!(sp + stride as i64, v);
                line_state[lsp] = (0x80 | (32 - v_n.leading_zeros())) as u8;
            } else if locs & 0x8 != 0 {
                put!(sp + stride as i64, 0);
            }
            sp += 1;
            if qinf[1] & 0x10 != 0 {
                let (v, _) = magsgn(&mut magsgn_s, u_q[1], qinf[1], 12, 8, p);
                put!(sp, v);
            } else if locs & 0x10 != 0 {
                put!(sp, 0);
            }
            if qinf[1] & 0x20 != 0 {
                let (v, v_n) = magsgn(&mut magsgn_s, u_q[1], qinf[1], 13, 9, p);
                put!(sp + stride as i64, v);
                let t = (line_state[lsp] & 0x7f) as u32;
                let vn = 32 - v_n.leading_zeros();
                line_state[lsp] = (0x80 | t.max(vn)) as u8;
            } else if locs & 0x20 != 0 {
                put!(sp + stride as i64, 0);
            }
            lsp += 1;
            sp += 1;
            if qinf[1] & 0x40 != 0 {
                let (v, _) = magsgn(&mut magsgn_s, u_q[1], qinf[1], 14, 10, p);
                put!(sp, v);
            } else if locs & 0x40 != 0 {
                put!(sp, 0);
            }
            if qinf[1] & 0x80 != 0 {
                let (v, v_n) = magsgn(&mut magsgn_s, u_q[1], qinf[1], 15, 11, p);
                put!(sp + stride as i64, v);
                line_state[lsp] = (0x80 | (32 - v_n.leading_zeros())) as u8;
            } else if locs & 0x80 != 0 {
                put!(sp + stride as i64, 0);
            }
            sp += 1;
            x += 4;
        }

        y += 2;
        if num_passes > 1 && (y & 3) == 0 {
            if num_passes > 2 {
                // MRP
                let cur_sig: &[u32; 132] = if y & 4 != 0 { &sigma1 } else { &sigma2 };
                let dpp = ((y - 4) * stride) as i64;
                let half = 1u32.wrapping_shl(p.wrapping_sub(2));
                let mr = magref.as_mut().unwrap();
                let mut i = 0i32;
                let mut ci = 0usize;
                while i < width {
                    let mut cwd = mr.fetch();
                    let sig = cur_sig[ci];
                    ci += 1;
                    let mut col_mask = 0xfu32;
                    let mut dp = dpp + i as i64;
                    if sig != 0 {
                        for _ in 0..8 {
                            if sig & col_mask != 0 {
                                let mut sample_mask = 0x1111_1111u32 & col_mask;
                                for r in 0..4i64 {
                                    if sig & sample_mask != 0 {
                                        let sym = cwd & 1;
                                        let idx = dp + r * stride as i64;
                                        let v = (get!(idx)
                                            ^ (1 - sym).wrapping_shl(p.wrapping_sub(1)))
                                            | half;
                                        put!(idx, v);
                                        cwd >>= 1;
                                    }
                                    sample_mask = sample_mask.wrapping_add(sample_mask);
                                }
                            }
                            col_mask = col_mask.wrapping_shl(4);
                            dp += 1;
                        }
                    }
                    mr.advance(sig.count_ones());
                    i += 8;
                }
            }
            if y >= 4 {
                let (sig, mbr): (&[u32; 132], &mut [u32; 132]) = if y & 4 != 0 {
                    (&sigma1, &mut mbr1)
                } else {
                    (&sigma2, &mut mbr2)
                };
                integrate_mbr(sig, mbr, width);
            }
            if y >= 8 {
                spp_stripe(
                    &mut sigma1,
                    &mut sigma2,
                    &mut mbr1,
                    &mut mbr2,
                    y & 4 != 0,
                    width,
                    stride,
                    ((y - 8) * stride) as i64,
                    0xFFFF_FFFF,
                    true,
                    stripe_causal,
                    p,
                    sigprop.as_mut().unwrap(),
                    dd,
                );
                // the current sigma is cleared
                let cur_sig = if y & 4 != 0 { &mut sigma2 } else { &mut sigma1 };
                let n = ((width as usize + 7) >> 3) + 1;
                cur_sig[..n.min(132)].iter_mut().for_each(|v| *v = 0);
            }
        }
    }

    // ---- termination
    if num_passes > 1 {
        if num_passes > 2 && ((height & 3) == 1 || (height & 3) == 2) {
            let cur_sig: &[u32; 132] = if height & 4 != 0 { &sigma2 } else { &sigma1 };
            let dpp = ((height & 0xFFFFFC) * stride) as i64;
            let half = 1u32.wrapping_shl(p.wrapping_sub(2));
            let mr = magref.as_mut().unwrap();
            let mut i = 0i32;
            let mut ci = 0usize;
            while i < width {
                let mut cwd = mr.fetch();
                let sig = cur_sig[ci];
                ci += 1;
                let mut col_mask = 0xfu32;
                let mut dp = dpp + i as i64;
                if sig != 0 {
                    for _ in 0..8 {
                        if sig & col_mask != 0 {
                            let mut sample_mask = 0x1111_1111u32 & col_mask;
                            for r in 0..4i64 {
                                if sig & sample_mask != 0 {
                                    let sym = cwd & 1;
                                    let idx = dp + r * stride as i64;
                                    let v = (get!(idx) ^ (1 - sym).wrapping_shl(p.wrapping_sub(1)))
                                        | half;
                                    put!(idx, v);
                                    cwd >>= 1;
                                }
                                sample_mask = sample_mask.wrapping_add(sample_mask);
                            }
                        }
                        col_mask = col_mask.wrapping_shl(4);
                        dp += 1;
                    }
                }
                mr.advance(sig.count_ones());
                i += 8;
            }
        }
        if (height & 3) == 1 || (height & 3) == 2 {
            let (sig, mbr): (&[u32; 132], &mut [u32; 132]) = if height & 4 != 0 {
                (&sigma2, &mut mbr2)
            } else {
                (&sigma1, &mut mbr1)
            };
            integrate_mbr(sig, mbr, width);
        }
        let mut st = height;
        st -= if height > 6 {
            ((height + 1) & 3) + 3
        } else {
            height
        };
        let mut y = st;
        while y < height {
            let pattern = match height - y {
                3 => 0x7777_7777u32,
                2 => 0x3333_3333,
                1 => 0x1111_1111,
                _ => 0xFFFF_FFFF,
            };
            spp_stripe(
                &mut sigma1,
                &mut sigma2,
                &mut mbr1,
                &mut mbr2,
                y & 4 != 0,
                width,
                stride,
                (y * stride) as i64,
                pattern,
                height - y > 4,
                stripe_causal,
                p,
                sigprop.as_mut().unwrap(),
                dd,
            );
            y += 4;
        }
    }

    // sign-magnitude -> two's complement
    for v in dd.iter_mut() {
        let val = *v & 0x7FFF_FFFF;
        *v = if (*v as u32) & 0x8000_0000 != 0 {
            -val
        } else {
            val
        };
    }
    Ok(())
}

/// mbr of one stripe (horizontal + vertical integration).
fn integrate_mbr(sig: &[u32; 132], mbr: &mut [u32; 132], width: i32) {
    let mut prev = 0u32;
    let mut i = 0i32;
    let mut k = 0usize;
    while i < width {
        let mut m = sig[k];
        m |= prev >> 28;
        m |= sig[k] << 4;
        m |= sig[k] >> 4;
        m |= sig[k + 1] << 28;
        prev = sig[k];
        let t = m;
        let mut z = m;
        z |= (t & 0x7777_7777) << 1;
        z |= (t & 0xEEEE_EEEE) >> 1;
        mbr[k] = z & !sig[k];
        i += 8;
        k += 1;
    }
}

/// SPP decoding: new significant samples and their signs for one stripe (4 lines).
/// `add_next`: is the next stripe's membership added (always on the `y >= 8` path; at termination `height - y > 4`).
#[allow(clippy::too_many_arguments)]
fn spp_stripe(
    sigma1: &mut [u32; 132],
    sigma2: &mut [u32; 132],
    mbr1: &mut [u32; 132],
    mbr2: &mut [u32; 132],
    y4: bool,
    width: i32,
    stride: i32,
    row0: i64,
    pattern: u32,
    add_next: bool,
    stripe_causal: bool,
    p: u32,
    sigprop: &mut Frwd,
    dd: &mut [i32],
) {
    // y & 4 ? (sigma2, mbr2 | sigma1, mbr1) : (sigma1, mbr1 | sigma2, mbr2)
    let (cur_sig, nxt_sig, cur_mbr, nxt_mbr): (
        &mut [u32; 132],
        &mut [u32; 132],
        &mut [u32; 132],
        &mut [u32; 132],
    ) = if y4 {
        (sigma2, sigma1, mbr2, mbr1)
    } else {
        (sigma1, sigma2, mbr1, mbr2)
    };
    let n_total = dd.len() as i64;
    if add_next {
        let mut prev = 0u32;
        let mut i = 0i32;
        let mut k = 0usize;
        while i < width {
            let mut t = nxt_sig[k];
            t |= prev >> 28;
            t |= nxt_sig[k] << 4;
            t |= nxt_sig[k] >> 4;
            t |= nxt_sig[k + 1] << 28;
            prev = nxt_sig[k];
            if !stripe_causal {
                cur_mbr[k] |= (t & 0x1111_1111) << 3;
            }
            cur_mbr[k] &= !cur_sig[k];
            i += 8;
            k += 1;
        }
    }
    let val = 3u32.wrapping_shl(p.wrapping_sub(2));
    let mut i = 0i32;
    let mut k = 0usize;
    while i < width {
        let mut mbr = cur_mbr[k] & pattern;
        let mut new_sig = 0u32;
        if mbr != 0 {
            let mut n = 0i32;
            while n < 8 {
                let mut cwd = sigprop.fetch();
                let mut cnt = 0u32;
                let base = row0 + (i + n) as i64;
                let mut col_mask = 0xfu32 << (4 * n);
                let inv_sig = !cur_sig[k] & pattern;
                let end = if n + 4 + i < width { n + 4 } else { width - i };
                let mut dp = base;
                let mut j = n;
                while j < end {
                    if col_mask & mbr != 0 {
                        let mut sample_mask = 0x1111_1111u32 & col_mask;
                        const PROP: [u32; 4] = [0x32, 0x74, 0xE8, 0xC0];
                        for pr in PROP {
                            if mbr & sample_mask != 0 {
                                if cwd & 1 != 0 {
                                    new_sig |= sample_mask;
                                    let t = pr.wrapping_shl((j * 4) as u32);
                                    mbr |= t & inv_sig;
                                }
                                cwd >>= 1;
                                cnt += 1;
                            }
                            sample_mask = sample_mask.wrapping_add(sample_mask);
                        }
                    }
                    j += 1;
                    dp += 1;
                    col_mask = col_mask.wrapping_shl(4);
                }
                let _ = dp;
                if new_sig & (0xFFFFu32 << (4 * n)) != 0 {
                    let mut col_mask = 0xfu32 << (4 * n);
                    let mut dp = base;
                    let mut j = n;
                    while j < end {
                        if col_mask & new_sig != 0 {
                            let mut sample_mask = 0x1111_1111u32 & col_mask;
                            for r in 0..4i64 {
                                if new_sig & sample_mask != 0 {
                                    let idx = dp + r * stride as i64;
                                    if idx >= 0 && idx < n_total {
                                        dd[idx as usize] |= (((cwd & 1) << 31) | val) as i32;
                                    }
                                    cwd >>= 1;
                                    cnt += 1;
                                }
                                sample_mask = sample_mask.wrapping_add(sample_mask);
                            }
                        }
                        j += 1;
                        dp += 1;
                        col_mask = col_mask.wrapping_shl(4);
                    }
                }
                sigprop.advance(cnt);
                if n == 4 {
                    let mut t = new_sig >> 28;
                    t |= ((t & 0xE) >> 1) | ((t & 7) << 1);
                    cur_mbr[k + 1] |= t & !cur_sig[k + 1];
                }
                n += 4;
            }
        }
        new_sig |= cur_sig[k];
        let ux = (new_sig & 0x8888_8888) >> 3;
        let tx = ux | (ux << 4) | (ux >> 4);
        if i > 0 {
            nxt_mbr[k - 1] |= (ux << 28) & !nxt_sig[k - 1];
        }
        nxt_mbr[k] |= tx & !nxt_sig[k];
        nxt_mbr[k + 1] |= (ux >> 28) & !nxt_sig[k + 1];
        i += 8;
        k += 1;
    }
}
