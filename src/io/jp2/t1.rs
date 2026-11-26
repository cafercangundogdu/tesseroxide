// Derived from OpenJPEG 2.5.4 (https://github.com/uclouvain/openjpeg),
// BSD-2-Clause: src/lib/openjp2/t1.c, src/lib/openjp2/mqc.c, src/lib/openjp2/mqc_inl.h
//   Copyright (c) 2002-2014, Universite catholique de Louvain (UCL), Belgium
//   Copyright (c) 2002-2014, Professor Benoit Macq
//   Copyright (c) 2001-2003, David Janssens
//   Copyright (c) 2002-2003, Yannick Verschueren
//   Copyright (c) 2003-2007, Francois-Olivier Devaux
//   Copyright (c) 2003-2014, Antonin Descampe
//   Copyright (c) 2005, Herve Drolon, FreeImage Team
//   Copyright (c) 2007, Callum Lerwick <seg@haxxed.com>
//   Copyright (c) 2012, Carl Hetherington
//   Copyright (c) 2017, IntoPIX SA <support@intopix.com>
//   Copyright (c) 2008, Jerome Fimes, Communications & Systemes <jerome.fimes@c-s.fr>
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 6.

//! EBCOT tier 1 decoder: MQ arithmetic decoder + significance / refinement / cleanup passes
//! (bit-exact port of OpenJPEG 2.5.4 `t1.c`, `mqc.c`, `mqc_inl.h`).
//!
//! The flag layout (`T1_SIGMA_*`, `T1_CHI_*`, `T1_MU_*`, `T1_PI_*`) and the 4-line stripe scan are identical to OpenJPEG;
//! coefficients are kept "scaled by 2" (`1.5·2^p` once significant), division/quantization is done by the caller.
//! Like OpenJPEG, an artificial `0xFF 0xFF` marker is appended to the end of every segment.
use super::tables::{LUT_CTXNO_SC, LUT_CTXNO_ZC, LUT_SPB, MQ_STATES};

const SIGMA_0: u32 = 1 << 0;
const SIGMA_1: u32 = 1 << 1;
const SIGMA_2: u32 = 1 << 2;
const SIGMA_3: u32 = 1 << 3;
const SIGMA_4: u32 = 1 << 4;
const SIGMA_5: u32 = 1 << 5;
const SIGMA_7: u32 = 1 << 7;
const SIGMA_15: u32 = 1 << 15;
const SIGMA_16: u32 = 1 << 16;
const SIGMA_17: u32 = 1 << 17;
const CHI_0_I: u32 = 18;
const CHI_1_I: u32 = 19;
const MU_0: u32 = 1 << 20;
const PI_0: u32 = 1 << 21;
const CHI_2_I: u32 = 22;
const PI_1: u32 = 1 << 24;
const PI_2: u32 = 1 << 27;
const PI_3: u32 = 1 << 30;
const CHI_5_I: u32 = 31;
const SIGMA_THIS: u32 = SIGMA_4;
const PI_THIS: u32 = PI_0;
const MU_THIS: u32 = MU_0;
/// NW, N, NE, W, E, SW, S, SE
const SIGMA_NEIGHBOURS: u32 = 0x1EF;
const PI_ALL: u32 = PI_0 | PI_1 | PI_2 | PI_3;

/// `MQ_STATES` padded to 128 entries (index `& 127` needs no bounds check; states are < 94)
static MQ128: [(u32, u32, u8, u8); 128] = {
    let mut t = [(0x5601, 0, 0, 0); 128];
    let mut i = 0;
    while i < 94 {
        t[i] = MQ_STATES[i];
        i += 1;
    }
    t
};

const CTXNO_MAG: usize = 9 + 5;
const CTXNO_AGG: usize = CTXNO_MAG + 3;
const CTXNO_UNI: usize = CTXNO_AGG + 1;
const CTXNO_ZC: usize = 0;

/// Code-block style bits (`J2K_CCP_CBLKSTY_*`)
pub(super) const CBLKSTY_LAZY: u32 = 0x01;
pub(super) const CBLKSTY_RESET: u32 = 0x02;
pub(super) const CBLKSTY_VSC: u32 = 0x08;
pub(super) const CBLKSTY_SEGSYM: u32 = 0x20;

/// MQ decoder state (`opj_mqc_t`). `buf` is the segment bytes + 2 artificial 0xFF. Each pass works on a
/// local copy (OpenJPEG `DOWNLOAD_MQC_VARIABLES`) so that `a`, `c`, `ct` stay in registers.
#[derive(Clone, Copy)]
struct Mqc<'a> {
    buf: &'a [u8],
    bp: usize,
    c: u32,
    a: u32,
    ct: u32,
}

/// `opj_mqc_resetstates` (context states, kept apart from the register state; padded to 32)
fn reset_ctxs(ctxs: &mut [u8; 32]) {
    *ctxs = [0; 32];
    ctxs[CTXNO_UNI] = 46 << 1;
    ctxs[CTXNO_AGG] = 3 << 1;
    ctxs[CTXNO_ZC] = 4 << 1;
}

impl<'a> Mqc<'a> {
    #[inline(always)]
    fn byte(&self, i: usize) -> u32 {
        self.buf.get(i).copied().unwrap_or(0xff) as u32
    }

    /// `opj_mqc_init_dec`
    fn init_dec(&mut self, buf: &'a [u8], len: usize) {
        self.buf = buf;
        self.bp = 0;
        self.c = if len == 0 {
            0xff << 16
        } else {
            self.byte(0) << 16
        };
        self.bytein();
        self.c <<= 7;
        self.ct = self.ct.wrapping_sub(7);
        self.a = 0x8000;
    }

    /// `opj_mqc_raw_init_dec`
    fn raw_init_dec(&mut self, buf: &'a [u8]) {
        self.buf = buf;
        self.bp = 0;
        self.c = 0;
        self.ct = 0;
    }

    #[inline(always)]
    fn bytein(&mut self) {
        let l_c = self.byte(self.bp + 1);
        if self.byte(self.bp) == 0xff {
            if l_c > 0x8f {
                self.c = self.c.wrapping_add(0xff00);
                self.ct = 8;
            } else {
                self.bp += 1;
                self.c = self.c.wrapping_add(l_c << 9);
                self.ct = 7;
            }
        } else {
            self.bp += 1;
            self.c = self.c.wrapping_add(l_c << 8);
            self.ct = 8;
        }
    }

    /// `opj_mqc_renormd`: shifts `a` back to >= 0x8000, reading bytes as `ct` runs out. Done in chunks of
    /// `min(shift, ct)` bits instead of one bit per iteration (same state afterwards).
    #[inline(always)]
    fn renormd(&mut self) {
        // `a` < 0x8000 here (0 < `a` <= 0xffff): one iteration of the original loop per leading zero bit
        let mut shift = (self.a as u16).leading_zeros();
        while shift > 0 {
            if self.ct == 0 {
                self.bytein();
            }
            let s = shift.min(self.ct);
            self.a <<= s;
            self.c <<= s;
            self.ct -= s;
            shift -= s;
        }
    }

    /// `opj_mqc_decode_macro`
    #[inline(always)]
    fn decode(&mut self, ctxs: &mut [u8; 32], ctx: usize) -> u32 {
        let ctx = ctx & 31;
        let st = ctxs[ctx] as usize;
        let (qe, mps, nmps, nlps) = MQ128[st & 127];
        self.a = self.a.wrapping_sub(qe);
        if (self.c >> 16) < qe {
            let d;
            if self.a < qe {
                self.a = qe;
                d = mps;
                ctxs[ctx] = nmps;
            } else {
                self.a = qe;
                d = 1 - mps;
                ctxs[ctx] = nlps;
            }
            self.renormd();
            d
        } else {
            self.c = self.c.wrapping_sub(qe << 16);
            if self.a & 0x8000 == 0 {
                let d;
                if self.a < qe {
                    d = 1 - mps;
                    ctxs[ctx] = nlps;
                } else {
                    d = mps;
                    ctxs[ctx] = nmps;
                }
                self.renormd();
                d
            } else {
                mps
            }
        }
    }

    /// `opj_mqc_raw_decode`
    #[inline(always)]
    fn raw_decode(&mut self) -> u32 {
        if self.ct == 0 {
            if self.c == 0xff {
                if self.byte(self.bp) > 0x8f {
                    self.c = 0xff;
                    self.ct = 8;
                } else {
                    self.c = self.byte(self.bp);
                    self.bp += 1;
                    self.ct = 7;
                }
            } else {
                self.c = self.byte(self.bp);
                self.bp += 1;
                self.ct = 8;
            }
        }
        self.ct = self.ct.wrapping_sub(1);
        (self.c >> (self.ct & 31)) & 1
    }
}

/// Code-block decoding input: segments (byte length, pass count).
pub(super) struct CblkInput<'a> {
    pub data: &'a [u8],
    /// (len, real_num_passes)
    pub segs: &'a [(u32, u32)],
    pub numbps: u32,
    pub w: usize,
    pub h: usize,
}

/// Tier 1 working area (`opj_t1_t`); reused between blocks.
#[derive(Default)]
pub(super) struct T1 {
    pub data: Vec<i32>,
    flags: Vec<u32>,
    w: usize,
    h: usize,
    cblkbuf: Vec<u8>,
}

/// `opj_t1_getctxtno_sc_or_spb_index`
#[inline(always)]
fn sc_index(fx: u32, pfx: u32, nfx: u32, ci: u32) -> usize {
    let mut lu = (fx >> (ci * 3)) & (SIGMA_1 | SIGMA_3 | SIGMA_5 | SIGMA_7);
    lu |= (pfx >> (CHI_1_I + ci * 3)) & 1;
    lu |= (nfx >> (CHI_1_I - 2 + ci * 3)) & (1 << 2);
    if ci == 0 {
        lu |= (fx >> (CHI_0_I - 4)) & (1 << 4);
    } else {
        lu |= (fx >> (CHI_1_I - 4 + (ci - 1) * 3)) & (1 << 4);
    }
    lu |= (fx >> (CHI_2_I - 6 + ci * 3)) & (1 << 6);
    lu as usize
}

#[inline(always)]
fn ctxno_mag(f: u32) -> usize {
    let tmp = if f & SIGMA_NEIGHBOURS != 0 {
        CTXNO_MAG + 1
    } else {
        CTXNO_MAG
    };
    if f & MU_0 != 0 { CTXNO_MAG + 2 } else { tmp }
}

/// Runs `$e` for `$ci` = 0, 1, 2, 3 (unrolled: the per-row shifts become constants)
macro_rules! each_ci {
    ($ci:ident => $e:expr) => {{
        {
            let $ci = 0u32;
            $e;
        }
        {
            let $ci = 1u32;
            $e;
        }
        {
            let $ci = 2u32;
            $e;
        }
        {
            let $ci = 3u32;
            $e;
        }
    }};
}

/// The working arrays of one pass: flags (stride `w + 2`, one row per stripe of 4 + borders), coefficients
/// (`w` x `h`). Separate slices so that stores to one need not reload the other.
struct Pass<'f, const N: usize> {
    ctxs: &'f mut [u8; 32],
    flags: &'f mut [u32],
    data: &'f mut [i32],
    w: usize,
    h: usize,
}

impl<const N: usize> Pass<'_, N> {
    /// Block width / height: the constant `N` for the common square blocks (OpenJPEG's 64x64 specialisations),
    /// else the runtime size
    #[inline(always)]
    fn wh(&self) -> (usize, usize) {
        if N != 0 { (N, N) } else { (self.w, self.h) }
    }

    #[inline(always)]
    fn update_flags(&mut self, fi: usize, ci: u32, s: u32, vsc: bool) {
        let stride = self.wh().0 + 2;
        let f = &mut *self.flags;
        f[fi - 1] |= SIGMA_5 << (3 * ci);
        f[fi] |= ((s << CHI_1_I) | SIGMA_4) << (3 * ci);
        f[fi + 1] |= SIGMA_3 << (3 * ci);
        if ci == 0 && !vsc {
            let n = fi - stride;
            f[n] |= (s << CHI_5_I) | SIGMA_16;
            f[n - 1] |= SIGMA_17;
            f[n + 1] |= SIGMA_15;
        }
        if ci == 3 {
            let s_ = fi + stride;
            f[s_] |= (s << CHI_0_I) | SIGMA_1;
            f[s_ - 1] |= SIGMA_2;
            f[s_ + 1] |= SIGMA_0;
        }
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn sig_step_mqc(
        &mut self,
        mqc: &mut Mqc,
        zc: &[u8; 512],
        fi: usize,
        di: usize,
        oph: i32,
        ci: u32,
        vsc: bool,
    ) {
        let flags = self.flags[fi];
        if flags & ((SIGMA_THIS | PI_THIS) << (ci * 3)) == 0
            && flags & (SIGMA_NEIGHBOURS << (ci * 3)) != 0
        {
            let ctxt1 = zc[((flags >> (ci * 3)) & SIGMA_NEIGHBOURS) as usize] as usize;
            if mqc.decode(self.ctxs, ctxt1) != 0 {
                let lu = sc_index(flags, self.flags[fi - 1], self.flags[fi + 1], ci);
                let v = mqc.decode(self.ctxs, LUT_CTXNO_SC[lu] as usize) ^ LUT_SPB[lu] as u32;
                self.data[di] = if v != 0 { -oph } else { oph };
                self.update_flags(fi, ci, v, vsc);
            }
            self.flags[fi] |= PI_THIS << (ci * 3);
        }
    }

    #[inline(always)]
    fn sig_step_raw(&mut self, mqc: &mut Mqc, fi: usize, di: usize, oph: i32, vsc: bool, ci: u32) {
        let flags = self.flags[fi];
        if flags & ((SIGMA_THIS | PI_THIS) << (ci * 3)) == 0
            && flags & (SIGMA_NEIGHBOURS << (ci * 3)) != 0
        {
            if mqc.raw_decode() != 0 {
                let v = mqc.raw_decode();
                self.data[di] = if v != 0 { -oph } else { oph };
                self.update_flags(fi, ci, v, vsc);
            }
            self.flags[fi] |= PI_THIS << (ci * 3);
        }
    }

    fn sigpass<const RAW: bool>(
        &mut self,
        mqc0: &mut Mqc,
        zc: &[u8; 512],
        bpno: i32,
        cblksty: u32,
    ) {
        let raw = RAW;
        let mut m = *mqc0;
        let mqc = &mut m;
        let one = 1i32 << bpno;
        let half = one >> 1;
        let oph = one | half;
        let (w, h) = self.wh();
        let stride = w + 2;
        let vsc = cblksty & CBLKSTY_VSC != 0;
        let mut fi = stride + 1;
        let mut di = 0;
        let mut k = 0;
        while k < (h & !3) {
            for _ in 0..w {
                if self.flags[fi] != 0 {
                    each_ci!(ci => {
                        let v = vsc && ci == 0;
                        if raw {
                            self.sig_step_raw(mqc, fi, di + ci as usize * w, oph, v, ci);
                        } else {
                            self.sig_step_mqc(mqc, zc, fi, di + ci as usize * w, oph, ci, v);
                        }
                    });
                }
                fi += 1;
                di += 1;
            }
            k += 4;
            fi += 2;
            di += 3 * w;
        }
        if k < h {
            for _ in 0..w {
                for j in 0..(h - k) {
                    if raw {
                        self.sig_step_raw(mqc, fi, di + j * w, oph, vsc, j as u32);
                    } else {
                        self.sig_step_mqc(mqc, zc, fi, di + j * w, oph, j as u32, vsc);
                    }
                }
                fi += 1;
                di += 1;
            }
        }
        *mqc0 = m;
    }

    #[inline(always)]
    fn ref_step(&mut self, mqc: &mut Mqc, fi: usize, di: usize, poshalf: i32, ci: u32, raw: bool) {
        let flags = self.flags[fi];
        if flags & ((SIGMA_THIS | PI_THIS) << (ci * 3)) == SIGMA_THIS << (ci * 3) {
            let v = if raw {
                mqc.raw_decode()
            } else {
                mqc.decode(self.ctxs, ctxno_mag(flags >> (ci * 3)))
            };
            let d = self.data[di];
            self.data[di] = if (v ^ (d < 0) as u32) != 0 {
                d.wrapping_add(poshalf)
            } else {
                d.wrapping_sub(poshalf)
            };
            self.flags[fi] |= MU_THIS << (ci * 3);
        }
    }

    fn refpass<const RAW: bool>(&mut self, mqc0: &mut Mqc, bpno: i32) {
        let raw = RAW;
        let mut m = *mqc0;
        let mqc = &mut m;
        let one = 1i32 << bpno;
        let poshalf = one >> 1;
        let (w, h) = self.wh();
        let stride = w + 2;
        let mut fi = stride + 1;
        let mut di = 0;
        let mut k = 0;
        while k < (h & !3) {
            for _ in 0..w {
                if self.flags[fi] != 0 {
                    each_ci!(ci => self.ref_step(mqc, fi, di + ci as usize * w, poshalf, ci, raw));
                }
                fi += 1;
                di += 1;
            }
            k += 4;
            fi += 2;
            di += 3 * w;
        }
        if k < h {
            for _ in 0..w {
                for j in 0..(h - k) {
                    self.ref_step(mqc, fi, di + j * w, poshalf, j as u32, raw);
                }
                fi += 1;
                di += 1;
            }
        }
        *mqc0 = m;
    }

    #[inline(always)]
    fn run(
        &mut self,
        passtype: u32,
        raw: bool,
        m: &mut Mqc,
        zc: &[u8; 512],
        bpno: i32,
        cblksty: u32,
    ) {
        match (passtype, raw) {
            (0, false) => self.sigpass::<false>(m, zc, bpno, cblksty),
            (0, true) => self.sigpass::<true>(m, zc, bpno, cblksty),
            (1, false) => self.refpass::<false>(m, bpno),
            (1, true) => self.refpass::<true>(m, bpno),
            _ => self.clnpass(m, zc, bpno, cblksty),
        }
    }

    /// `opj_t1_dec_clnpass_step_macro`
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn cln_step(
        &mut self,
        mqc: &mut Mqc,
        zc: &[u8; 512],
        check: bool,
        partial: bool,
        fi: usize,
        di: usize,
        oph: i32,
        ci: u32,
        vsc: bool,
    ) {
        let flags = self.flags[fi];
        if !check || flags & ((SIGMA_THIS | PI_THIS) << (ci * 3)) == 0 {
            if !partial {
                let ctxt1 = zc[((flags >> (ci * 3)) & SIGMA_NEIGHBOURS) as usize] as usize;
                if mqc.decode(self.ctxs, ctxt1) == 0 {
                    return;
                }
            }
            let lu = sc_index(flags, self.flags[fi - 1], self.flags[fi + 1], ci);
            let v = mqc.decode(self.ctxs, LUT_CTXNO_SC[lu] as usize) ^ LUT_SPB[lu] as u32;
            self.data[di] = if v != 0 { -oph } else { oph };
            self.update_flags(fi, ci, v, vsc);
        }
    }

    fn clnpass(&mut self, mqc0: &mut Mqc, zc: &[u8; 512], bpno: i32, cblksty: u32) {
        let mut m = *mqc0;
        let mqc = &mut m;
        let one = 1i32 << bpno;
        let half = one >> 1;
        let oph = one | half;
        let (w, h) = self.wh();
        let stride = w + 2;
        let vsc = cblksty & CBLKSTY_VSC != 0;
        let mut fi = stride + 1;
        let mut di = 0;
        let mut k = 0;
        while k < (h & !3) {
            for _ in 0..w {
                if self.flags[fi] == 0 {
                    if mqc.decode(self.ctxs, CTXNO_AGG) != 0 {
                        let r0 = mqc.decode(self.ctxs, CTXNO_UNI);
                        let v = mqc.decode(self.ctxs, CTXNO_UNI);
                        let runlen = (r0 << 1) | v;
                        let mut partial = true;
                        for ci in runlen..4 {
                            self.cln_step(
                                mqc,
                                zc,
                                false,
                                partial,
                                fi,
                                di + ci as usize * w,
                                oph,
                                ci,
                                vsc && ci == 0,
                            );
                            partial = false;
                        }
                        self.flags[fi] &= !PI_ALL;
                    }
                } else {
                    each_ci!(ci => self.cln_step(mqc, zc, true, false, fi, di + ci as usize * w, oph, ci, vsc && ci == 0));
                    self.flags[fi] &= !PI_ALL;
                }
                fi += 1;
                di += 1;
            }
            k += 4;
            fi += 2;
            di += 3 * w;
        }
        if k < h {
            for _ in 0..w {
                for j in 0..(h - k) {
                    self.cln_step(mqc, zc, true, false, fi, di + j * w, oph, j as u32, vsc);
                }
                self.flags[fi] &= !PI_ALL;
                fi += 1;
                di += 1;
            }
        }
        if cblksty & CBLKSTY_SEGSYM != 0 {
            for _ in 0..4 {
                mqc.decode(self.ctxs, CTXNO_UNI);
            }
        }
        *mqc0 = m;
    }
}

impl T1 {
    /// `opj_t1_allocate_buffers`
    fn allocate(&mut self, w: usize, h: usize) {
        self.data.clear();
        self.data.resize(w * h, 0);
        let stride = w + 2;
        let fh = h.div_ceil(4);
        let size = (fh + 2) * stride;
        self.flags.clear();
        self.flags.resize(size, 0);
        for x in 0..stride {
            self.flags[x] = PI_ALL;
            self.flags[(fh + 1) * stride + x] = PI_ALL;
        }
        if !h.is_multiple_of(4) {
            let v = match h % 4 {
                1 => PI_1 | PI_2 | PI_3,
                2 => PI_2 | PI_3,
                _ => PI_3,
            };
            for x in 0..stride {
                self.flags[fh * stride + x] = v;
            }
        }
        self.w = w;
        self.h = h;
    }

    /// `opj_t1_decode_cblk`: `self.data` holds the result at block size (w*h). Error: `bpno_plus_one >= 31`.
    /// If there is no segment or the block is corrupt the caller passes `segs` empty (OpenJPEG returns early, data zero).
    pub fn decode_cblk(
        &mut self,
        inp: &CblkInput,
        orient: u32,
        roishift: u32,
        cblksty: u32,
    ) -> bool {
        self.allocate(inp.w, inp.h);
        let zc: &[u8; 512] = LUT_CTXNO_ZC[((orient as usize) & 3) << 9..][..512]
            .try_into()
            .expect("512 entries");
        let mut bpno_plus_one = roishift.wrapping_add(inp.numbps) as i32;
        if bpno_plus_one >= 31 {
            return false;
        }
        let mut passtype = 2u32;
        // artificial 0xFF 0xFF per segment (OpenJPEG writes it temporarily and restores it)
        let mut buf = std::mem::take(&mut self.cblkbuf);
        let mut mqc = Mqc {
            buf: &[],
            bp: 0,
            c: 0,
            a: 0,
            ct: 0,
        };
        let mut ctxs = [0u8; 32];
        reset_ctxs(&mut ctxs);
        let mut idx = 0usize;
        for &(len, npasses) in inp.segs {
            let len = len as usize;
            let raw = bpno_plus_one <= (inp.numbps as i32).wrapping_sub(4)
                && passtype < 2
                && cblksty & CBLKSTY_LAZY != 0;
            buf.clear();
            let end = (idx + len).min(inp.data.len());
            buf.extend_from_slice(&inp.data[idx.min(end)..end]);
            buf.resize(len, 0);
            buf.extend_from_slice(&[0xff, 0xff]);
            // OpenJPEG: the bytes behind the segment (the next segment's) are masked by the artificial marker;
            // the read never goes past end+1.
            let mut m = Mqc {
                buf: &buf,
                bp: 0,
                c: mqc.c,
                a: mqc.a,
                ct: mqc.ct,
            };
            if raw {
                m.raw_init_dec(&buf);
            } else {
                m.init_dec(&buf, len);
            }
            idx += len;
            let mut passno = 0;
            let square64 = self.w == 64 && self.h == 64;
            while passno < npasses && bpno_plus_one >= 1 {
                if square64 {
                    let mut pass = Pass::<64> {
                        ctxs: &mut ctxs,
                        flags: &mut self.flags,
                        data: &mut self.data,
                        w: 64,
                        h: 64,
                    };
                    pass.run(passtype, raw, &mut m, zc, bpno_plus_one, cblksty);
                } else {
                    let mut pass = Pass::<0> {
                        ctxs: &mut ctxs,
                        flags: &mut self.flags,
                        data: &mut self.data,
                        w: self.w,
                        h: self.h,
                    };
                    pass.run(passtype, raw, &mut m, zc, bpno_plus_one, cblksty);
                }
                if cblksty & CBLKSTY_RESET != 0 && !raw {
                    reset_ctxs(&mut ctxs);
                }
                passtype += 1;
                if passtype == 3 {
                    passtype = 0;
                    bpno_plus_one -= 1;
                }
                passno += 1;
            }
            mqc.c = m.c;
            mqc.a = m.a;
            mqc.ct = m.ct;
        }
        self.cblkbuf = buf;
        true
    }
}
