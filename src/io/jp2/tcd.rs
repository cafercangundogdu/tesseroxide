// Derived from OpenJPEG 2.5.4 (https://github.com/uclouvain/openjpeg),
// BSD-2-Clause: src/lib/openjp2/tcd.c, src/lib/openjp2/t2.c, src/lib/openjp2/pi.c,
// src/lib/openjp2/bio.c, src/lib/openjp2/tgt.c
//   Copyright (c) 2002-2014, Universite catholique de Louvain (UCL), Belgium
//   Copyright (c) 2002-2014, Professor Benoit Macq
//   Copyright (c) 2001-2003, David Janssens
//   Copyright (c) 2002-2003, Yannick Verschueren
//   Copyright (c) 2003-2007, Francois-Olivier Devaux
//   Copyright (c) 2003-2014, Antonin Descampe
//   Copyright (c) 2005, Herve Drolon, FreeImage Team
//   Copyright (c) 2006-2007, Parvatha Elangovan
//   Copyright (c) 2008, 2011-2012, Centre National d'Etudes Spatiales (CNES), FR
//   Copyright (c) 2012, CS Systemes d'Information, France
//   Copyright (c) 2017, IntoPIX SA <support@intopix.com>
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 6.

//! Tile decoder (OpenJPEG 2.5.4 `tcd.c` whole-tile path + `t2.c` packet decoding + `pi.c` packet iterator +
//! `bio.c` / `tgt.c`): setting up the tile structure (resolution / subband / precinct / code block geometry,
//! step sizes), packet headers, tier 1, inverse wavelet, component transform and DC shift.
use super::dwt;
use super::ht::{self, HtInput};
use super::t1::{CblkInput, T1};

/// `J2K_CCP_CBLKSTY_*` (for segment boundaries)
const CBLKSTY_LAZY: u32 = 0x01;
const CBLKSTY_TERMALL: u32 = 0x04;
pub(super) const CBLKSTY_HT: u32 = 0x40;
const CP_CSTY_SOP: u32 = 0x02;
const CP_CSTY_EPH: u32 = 0x04;

/// Upper bound (bits) for the packet counter array: OpenJPEG allocates the `include` array without limit; for absurdly large
/// values (corrupt file) an error is returned here.
const MAX_INCLUDE_BITS: u64 = 1 << 28;
/// Upper bound on the number of packets in a tile (against corrupt files)
const MAX_PACKETS: usize = 1 << 22;

#[derive(Clone, Copy, Default, Debug)]
pub(super) struct StepSize {
    pub expn: i32,
    pub mant: i32,
}

/// Tile-component coding parameters (`opj_tccp_t`).
#[derive(Clone, Debug)]
pub(super) struct Tccp {
    pub csty: u32,
    pub numresolutions: u32,
    pub cblkw: u32,
    pub cblkh: u32,
    pub cblksty: u32,
    pub qmfbid: u32,
    pub qntsty: u32,
    pub stepsizes: [StepSize; 97],
    pub numgbits: u32,
    pub roishift: i32,
    pub prcw: [u32; 33],
    pub prch: [u32; 33],
    pub dc_level_shift: i32,
}

impl Default for Tccp {
    fn default() -> Self {
        Tccp {
            csty: 0,
            numresolutions: 0,
            cblkw: 0,
            cblkh: 0,
            cblksty: 0,
            qmfbid: 0,
            qntsty: 0,
            stepsizes: [StepSize::default(); 97],
            numgbits: 0,
            roishift: 0,
            prcw: [0; 33],
            prch: [0; 33],
            dc_level_shift: 0,
        }
    }
}

/// Progression order change (`opj_poc_t`, only the fields the decoder uses).
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Poc {
    pub resno0: u32,
    pub compno0: u32,
    pub layno1: u32,
    pub resno1: u32,
    pub compno1: u32,
    /// 0..4 = LRCP..CPRL; other values produce no packets; -1 = unknown (invalid in COD)
    pub prg: i32,
}

/// Tile coding parameters (`opj_tcp_t`).
#[derive(Clone, Default, Debug)]
pub(super) struct Tcp {
    pub csty: u32,
    pub prg: i32,
    pub numlayers: u32,
    pub num_layers_to_decode: u32,
    pub mct: u32,
    pub pocs: Vec<Poc>,
    pub numpocs: u32,
    pub poc: bool,
    pub tccps: Vec<Tccp>,
    pub cod: bool,
    /// concatenated data of the tile-parts (`m_data`)
    pub data: Option<Vec<u8>>,
    pub current_tile_part_number: i32,
    pub nb_tile_parts: u32,
    pub ppt: bool,
    pub ppt_markers: Vec<Option<Vec<u8>>>,
    pub ppt_data: Option<Vec<u8>>,
    pub ppt_pos: usize,
    pub ppt_len: u32,
}

/// Image component header (`opj_image_comp_t`).
#[derive(Clone, Debug, Default)]
pub(in crate::io) struct ImageComp {
    pub dx: u32,
    pub dy: u32,
    pub w: u32,
    pub h: u32,
    pub x0: u32,
    pub y0: u32,
    pub prec: u32,
    pub sgnd: u32,
    pub resno_decoded: u32,
    pub data: Option<Vec<i32>>,
}

/// Coding parameters (`opj_cp_t`, decoder part).
#[derive(Default, Debug)]
pub(super) struct Cp {
    pub tx0: u32,
    pub ty0: u32,
    pub tdx: u32,
    pub tdy: u32,
    pub tw: u32,
    pub th: u32,
    pub tcps: Vec<Tcp>,
    pub ppm: bool,
    pub ppm_markers: Vec<Option<Vec<u8>>>,
    pub ppm_data: Option<Vec<u8>>,
    pub ppm_pos: usize,
    pub ppm_len: u32,
}

/// Image area (x0, y0, x1, y1) + components.
#[derive(Debug, Default)]
pub(super) struct ImageHdr {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
    pub comps: Vec<ImageComp>,
}

// ------------------------------------------------------------------------------------------------ structure

#[derive(Clone, Copy, Default)]
struct Seg {
    len: u32,
    numpasses: u32,
    real_num_passes: u32,
    maxpasses: u32,
    numnewpasses: u32,
    newlen: u32,
}

#[derive(Default)]
struct Cblk {
    /// `Mb` (band bit-plane count for the HT decoder)
    mb: u32,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    numbps: u32,
    numlenbits: u32,
    numnewpasses: u32,
    numsegs: u32,
    real_num_segs: u32,
    segs: Vec<Seg>,
    /// in the tile data (start, length)
    chunks: Vec<(usize, u32)>,
    corrupted: bool,
}

/// Tag tree (`opj_tgt_tree_t`)
struct TagTree {
    parent: Vec<u32>,
    value: Vec<i32>,
    low: Vec<i32>,
}

const NO_PARENT: u32 = u32::MAX;

impl TagTree {
    fn new(w: u32, h: u32) -> Option<TagTree> {
        let mut nplh = [0i64; 33];
        let mut nplv = [0i64; 33];
        nplh[0] = w as i64;
        nplv[0] = h as i64;
        let mut numnodes: u64 = 0;
        let mut numlvls = 0usize;
        loop {
            let n = (nplh[numlvls] * nplv[numlvls]) as u64;
            nplh[numlvls + 1] = (nplh[numlvls] + 1) / 2;
            nplv[numlvls + 1] = (nplv[numlvls] + 1) / 2;
            numnodes += n;
            numlvls += 1;
            if n <= 1 || numlvls >= 32 {
                break;
            }
        }
        if numnodes == 0 {
            return None;
        }
        let nn = numnodes as usize;
        let mut parent = vec![NO_PARENT; nn];
        let mut node = 0usize;
        let mut pnode = (w as usize) * (h as usize);
        let mut pnode0 = pnode;
        for i in 0..numlvls - 1 {
            for j in 0..nplv[i] {
                let mut k = nplh[i];
                loop {
                    k -= 1;
                    if k < 0 {
                        break;
                    }
                    parent[node] = pnode as u32;
                    node += 1;
                    k -= 1;
                    if k >= 0 {
                        parent[node] = pnode as u32;
                        node += 1;
                    }
                    pnode += 1;
                }
                if (j & 1) != 0 || j == nplv[i] - 1 {
                    pnode0 = pnode;
                } else {
                    pnode = pnode0;
                    pnode0 += nplh[i] as usize;
                }
            }
        }
        if node < nn {
            parent[node] = NO_PARENT;
        }
        Some(TagTree {
            parent,
            value: vec![999; nn],
            low: vec![0; nn],
        })
    }
    fn reset(&mut self) {
        self.value.iter_mut().for_each(|v| *v = 999);
        self.low.iter_mut().for_each(|v| *v = 0);
    }
    /// `opj_tgt_decode`
    fn decode(&mut self, bio: &mut Bio, leafno: u32, threshold: i32) -> u32 {
        let mut stk = [0u32; 31];
        let mut sp = 0usize;
        let mut node = leafno as usize;
        if node >= self.parent.len() {
            return 0;
        }
        while self.parent[node] != NO_PARENT {
            if sp >= stk.len() {
                return 0;
            }
            stk[sp] = node as u32;
            sp += 1;
            node = self.parent[node] as usize;
        }
        let mut low = 0i32;
        loop {
            if low > self.low[node] {
                self.low[node] = low;
            } else {
                low = self.low[node];
            }
            while low < threshold && low < self.value[node] {
                if bio.read(1) != 0 {
                    self.value[node] = low;
                } else {
                    low += 1;
                }
            }
            self.low[node] = low;
            if sp == 0 {
                break;
            }
            sp -= 1;
            node = stk[sp] as usize;
        }
        (self.value[node] < threshold) as u32
    }
}

/// Packet header bit reader (`opj_bio_t`, bit stuffing after 0xFF).
struct Bio<'a> {
    d: &'a [u8],
    bp: usize,
    buf: u32,
    ct: u32,
}

impl<'a> Bio<'a> {
    fn new(d: &'a [u8]) -> Bio<'a> {
        Bio {
            d,
            bp: 0,
            buf: 0,
            ct: 0,
        }
    }
    fn bytein(&mut self) -> bool {
        self.buf = (self.buf << 8) & 0xffff;
        self.ct = if self.buf == 0xff00 { 7 } else { 8 };
        if self.bp >= self.d.len() {
            return false;
        }
        self.buf |= self.d[self.bp] as u32;
        self.bp += 1;
        true
    }
    fn getbit(&mut self) -> u32 {
        if self.ct == 0 {
            self.bytein();
        }
        self.ct -= 1;
        (self.buf >> self.ct) & 1
    }
    fn read(&mut self, n: u32) -> u32 {
        let mut v = 0u32;
        for i in (0..n).rev() {
            v |= self.getbit().wrapping_shl(i);
        }
        v
    }
    fn inalign(&mut self) -> bool {
        if self.buf & 0xff == 0xff && !self.bytein() {
            return false;
        }
        self.ct = 0;
        true
    }
}

struct Precinct {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    cblks: Vec<Cblk>,
    incltree: Option<TagTree>,
    imsbtree: Option<TagTree>,
}

struct Band {
    bandno: u32,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    numbps: i32,
    stepsize: f32,
    precincts: Vec<Precinct>,
}

impl Band {
    fn is_empty(&self) -> bool {
        self.x1 - self.x0 == 0 || self.y1 - self.y0 == 0
    }
}

struct Resolution {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    bands: Vec<Band>,
}

struct TileComp {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    numresolutions: u32,
    minimum_num_resolutions: u32,
    resolutions: Vec<Resolution>,
    data: Vec<i32>,
}

/// Decoded tile: the data and geometry of each component.
pub(super) struct Tile {
    comps: Vec<TileComp>,
}

/// Total memory/work limits (against corrupt input; real files stay far below them).
const MAX_TILE_SAMPLES: u64 = 1 << 27;
const MAX_CBLKS: u64 = 1 << 22;

#[inline]
fn ceildivpow2_i(a: i32, b: u32) -> i32 {
    ((a as i64 + (1i64 << b) - 1) >> b) as i32
}
#[inline]
fn ceildivpow2_i64(a: i64, b: u32) -> i32 {
    ((a + (1i64 << b) - 1) >> b) as i32
}
#[inline]
fn ceildiv_u(a: u32, b: u32) -> u32 {
    (a as u64).div_ceil(b as u64) as u32
}
#[inline]
fn ceildiv_i(a: i32, b: i32) -> i32 {
    ((a as i64 + b as i64 - 1) / b as i64) as i32
}
#[inline]
fn ceildivpow2_u(a: u32, b: u32) -> u32 {
    ((a as u64 + (1u64 << b) - 1) >> b) as u32
}

/// `opj_tcd_init_tile` (decoder): sets up the tile structure.
pub(super) fn init_tile(cp: &Cp, image: &mut ImageHdr, tileno: u32) -> Result<Tile, String> {
    let tcp = &cp.tcps[tileno as usize];
    let p = tileno % cp.tw;
    let q = tileno / cp.tw;
    let tx0 = cp.tx0.wrapping_add(p.wrapping_mul(cp.tdx));
    let tile_x0 = tx0.max(image.x0) as i32;
    let tile_x1 = tx0.saturating_add(cp.tdx).min(image.x1) as i32;
    if tile_x0 < 0 || tile_x1 <= tile_x0 {
        return Err("tile X coordinates not supported".into());
    }
    let ty0 = cp.ty0.wrapping_add(q.wrapping_mul(cp.tdy));
    let tile_y0 = ty0.max(image.y0) as i32;
    let tile_y1 = ty0.saturating_add(cp.tdy).min(image.y1) as i32;
    if tile_y0 < 0 || tile_y1 <= tile_y0 {
        return Err("tile Y coordinates not supported".into());
    }
    if tcp.tccps.first().is_none_or(|t| t.numresolutions == 0) {
        return Err("tile requires at least one resolution".into());
    }
    let mut comps = Vec::with_capacity(image.comps.len());
    let mut samples: u64 = 0;
    let mut ncblks: u64 = 0;
    for (compno, ic) in image.comps.iter_mut().enumerate() {
        let tccp = &tcp.tccps[compno];
        ic.resno_decoded = 0;
        let tc_x0 = ceildiv_i(tile_x0, ic.dx as i32);
        let tc_y0 = ceildiv_i(tile_y0, ic.dy as i32);
        let tc_x1 = ceildiv_i(tile_x1, ic.dx as i32);
        let tc_y1 = ceildiv_i(tile_y1, ic.dy as i32);
        let numres = tccp.numresolutions;
        let min_numres = numres.max(1);
        samples += (tc_x1 - tc_x0).max(0) as u64 * (tc_y1 - tc_y0).max(0) as u64;
        if samples > MAX_TILE_SAMPLES {
            return Err("tile too large".into());
        }
        let mut resolutions = Vec::with_capacity(numres as usize);
        let mut level_no = numres;
        let mut step = 0usize;
        for resno in 0..numres {
            level_no -= 1;
            let rx0 = ceildivpow2_i(tc_x0, level_no);
            let ry0 = ceildivpow2_i(tc_y0, level_no);
            let rx1 = ceildivpow2_i(tc_x1, level_no);
            let ry1 = ceildivpow2_i(tc_y1, level_no);
            let pdx = tccp.prcw[resno as usize];
            let pdy = tccp.prch[resno as usize];
            let tl_prc_x_start = (rx0 >> pdx) << pdx;
            let tl_prc_y_start = (ry0 >> pdy) << pdy;
            let br_x = (ceildivpow2_i(rx1, pdx) as u32).wrapping_shl(pdx);
            if br_x > i32::MAX as u32 {
                return Err("integer overflow".into());
            }
            let br_y = (ceildivpow2_i(ry1, pdy) as u32).wrapping_shl(pdy);
            if br_y > i32::MAX as u32 {
                return Err("integer overflow".into());
            }
            let pw = if rx0 == rx1 {
                0
            } else {
                ((br_x as i32 - tl_prc_x_start) >> pdx) as u32
            };
            let ph = if ry0 == ry1 {
                0
            } else {
                ((br_y as i32 - tl_prc_y_start) >> pdy) as u32
            };
            let nprec = pw as u64 * ph as u64;
            if nprec > MAX_CBLKS {
                return Err("too many precincts".into());
            }
            let (tlcbgxstart, tlcbgystart, cbgw, cbgh, numbands) = if resno == 0 {
                (tl_prc_x_start, tl_prc_y_start, pdx, pdy, 1)
            } else {
                (
                    ceildivpow2_i(tl_prc_x_start, 1),
                    ceildivpow2_i(tl_prc_y_start, 1),
                    pdx.wrapping_sub(1),
                    pdy.wrapping_sub(1),
                    3,
                )
            };
            let cblkwexpn = tccp.cblkw.min(cbgw);
            let cblkhexpn = tccp.cblkh.min(cbgh);
            let mut bands = Vec::with_capacity(numbands);
            for bandno in 0..numbands {
                let ss = tccp.stepsizes.get(step).copied().unwrap_or_default();
                step += 1;
                let (bno, bx0, by0, bx1, by1) = if resno == 0 {
                    (
                        0u32,
                        ceildivpow2_i(tc_x0, level_no),
                        ceildivpow2_i(tc_y0, level_no),
                        ceildivpow2_i(tc_x1, level_no),
                        ceildivpow2_i(tc_y1, level_no),
                    )
                } else {
                    let bno = bandno as u32 + 1;
                    let x0b = (bno & 1) as i64;
                    let y0b = (bno >> 1) as i64;
                    (
                        bno,
                        ceildivpow2_i64(tc_x0 as i64 - (x0b << level_no), level_no + 1),
                        ceildivpow2_i64(tc_y0 as i64 - (y0b << level_no), level_no + 1),
                        ceildivpow2_i64(tc_x1 as i64 - (x0b << level_no), level_no + 1),
                        ceildivpow2_i64(tc_y1 as i64 - (y0b << level_no), level_no + 1),
                    )
                };
                // Table E-1 (decoder, BUG_WEIRD_TWO_INVK: gain 0 for 9/7)
                let log2_gain = if tccp.qmfbid == 0 {
                    0
                } else if bno == 0 {
                    0
                } else if bno == 3 {
                    2
                } else {
                    1
                };
                let rb = ic.prec as i32 + log2_gain;
                let stepsize =
                    ((1.0 + ss.mant as f64 / 2048.0) * 2f64.powf((rb - ss.expn) as f64)) as f32;
                let numbps = ss.expn + tccp.numgbits as i32 - 1;
                let mut precincts = Vec::with_capacity(nprec as usize);
                for precno in 0..nprec as u32 {
                    let cbgxstart = tlcbgxstart
                        .wrapping_add(((precno % pw) as i32).wrapping_mul(1i32.wrapping_shl(cbgw)));
                    let cbgystart = tlcbgystart
                        .wrapping_add(((precno / pw) as i32).wrapping_mul(1i32.wrapping_shl(cbgh)));
                    let cbgxend = cbgxstart.wrapping_add(1i32.wrapping_shl(cbgw));
                    let cbgyend = cbgystart.wrapping_add(1i32.wrapping_shl(cbgh));
                    let px0 = cbgxstart.max(bx0);
                    let py0 = cbgystart.max(by0);
                    let px1 = cbgxend.min(bx1);
                    let py1 = cbgyend.min(by1);
                    let tlcblkxstart = (px0 >> cblkwexpn) << cblkwexpn;
                    let tlcblkystart = (py0 >> cblkhexpn) << cblkhexpn;
                    let brcblkxend = ceildivpow2_i(px1, cblkwexpn) << cblkwexpn;
                    let brcblkyend = ceildivpow2_i(py1, cblkhexpn) << cblkhexpn;
                    let cw = (brcblkxend.wrapping_sub(tlcblkxstart) >> cblkwexpn) as u32;
                    let ch = (brcblkyend.wrapping_sub(tlcblkystart) >> cblkhexpn) as u32;
                    let n = cw as u64 * ch as u64;
                    ncblks += n.max(1);
                    if ncblks > MAX_CBLKS {
                        return Err("too many code blocks".into());
                    }
                    let mut cblks = Vec::with_capacity(n as usize);
                    for cblkno in 0..n as u32 {
                        let cx = tlcblkxstart + ((cblkno % cw) as i32) * (1 << cblkwexpn);
                        let cy = tlcblkystart + ((cblkno / cw) as i32) * (1 << cblkhexpn);
                        cblks.push(Cblk {
                            x0: cx.max(px0),
                            y0: cy.max(py0),
                            x1: (cx + (1 << cblkwexpn)).min(px1),
                            y1: (cy + (1 << cblkhexpn)).min(py1),
                            ..Default::default()
                        });
                    }
                    precincts.push(Precinct {
                        x0: px0,
                        y0: py0,
                        x1: px1,
                        y1: py1,
                        cblks,
                        incltree: TagTree::new(cw, ch),
                        imsbtree: TagTree::new(cw, ch),
                    });
                }
                bands.push(Band {
                    bandno: bno,
                    x0: bx0,
                    y0: by0,
                    x1: bx1,
                    y1: by1,
                    numbps,
                    stepsize,
                    precincts,
                });
            }
            resolutions.push(Resolution {
                x0: rx0,
                y0: ry0,
                x1: rx1,
                y1: ry1,
                bands,
            });
        }
        comps.push(TileComp {
            x0: tc_x0,
            y0: tc_y0,
            x1: tc_x1,
            y1: tc_y1,
            numresolutions: numres,
            minimum_num_resolutions: min_numres.min(numres),
            resolutions,
            data: Vec::new(),
        });
    }
    Ok(Tile { comps })
}

// ------------------------------------------------------------------------------------------------ pi

struct PiRes {
    pdx: u32,
    pdy: u32,
    pw: u32,
    ph: u32,
}

struct PiComp {
    dx: u32,
    dy: u32,
    res: Vec<PiRes>,
}

/// (compno, resno, precno, layno)
type Packet = (u32, u32, u32, u32);

struct Include {
    bits: Vec<u64>,
    size: u32,
}

impl Include {
    /// true: seen for the first time (marked). None: index out of bounds (the iterator stops).
    fn take(&mut self, index: u32) -> Option<bool> {
        if index >= self.size {
            return None;
        }
        let (w, b) = ((index / 64) as usize, index % 64);
        if self.bits[w] >> b & 1 != 0 {
            Some(false)
        } else {
            self.bits[w] |= 1 << b;
            Some(true)
        }
    }
}

/// `opj_pi_create_decode` + `opj_pi_next_*`: ordered packet list for each POC.
fn packet_lists(cp: &Cp, image: &ImageHdr, tileno: u32) -> Result<Vec<Vec<Packet>>, String> {
    let tcp = &cp.tcps[tileno as usize];
    let numcomps = image.comps.len() as u32;
    let p = tileno % cp.tw;
    let q = tileno / cp.tw;
    let l_tx0 = cp.tx0.wrapping_add(p.wrapping_mul(cp.tdx));
    let tx0 = l_tx0.max(image.x0);
    let tx1 = l_tx0.saturating_add(cp.tdx).min(image.x1);
    let l_ty0 = cp.ty0.wrapping_add(q.wrapping_mul(cp.tdy));
    let ty0 = l_ty0.max(image.y0);
    let ty1 = l_ty0.saturating_add(cp.tdy).min(image.y1);
    let mut max_prec = 0u32;
    let mut max_res = 0u32;
    let mut comps = Vec::with_capacity(numcomps as usize);
    for (compno, ic) in image.comps.iter().enumerate() {
        let tccp = &tcp.tccps[compno];
        let tcx0 = ceildiv_u(tx0, ic.dx);
        let tcy0 = ceildiv_u(ty0, ic.dy);
        let tcx1 = ceildiv_u(tx1, ic.dx);
        let tcy1 = ceildiv_u(ty1, ic.dy);
        max_res = max_res.max(tccp.numresolutions);
        let mut level_no = tccp.numresolutions;
        let mut res = Vec::new();
        for resno in 0..tccp.numresolutions {
            level_no -= 1;
            let pdx = tccp.prcw[resno as usize];
            let pdy = tccp.prch[resno as usize];
            let rx0 = ceildivpow2_u(tcx0, level_no);
            let ry0 = ceildivpow2_u(tcy0, level_no);
            let rx1 = ceildivpow2_u(tcx1, level_no);
            let ry1 = ceildivpow2_u(tcy1, level_no);
            let px0 = (rx0 >> pdx) << pdx;
            let py0 = (ry0 >> pdy) << pdy;
            let px1 = ceildivpow2_u(rx1, pdx).wrapping_shl(pdx);
            let py1 = ceildivpow2_u(ry1, pdy).wrapping_shl(pdy);
            let pw = if rx0 == rx1 {
                0
            } else {
                px1.wrapping_sub(px0) >> pdx
            };
            let ph = if ry0 == ry1 {
                0
            } else {
                py1.wrapping_sub(py0) >> pdy
            };
            max_prec = max_prec.max(pw.wrapping_mul(ph));
            res.push(PiRes { pdx, pdy, pw, ph });
        }
        comps.push(PiComp {
            dx: ic.dx,
            dy: ic.dy,
            res,
        });
    }
    let step_p = 1u32;
    let step_c = max_prec.wrapping_mul(step_p);
    let step_r = numcomps.wrapping_mul(step_c);
    let step_l = max_res.wrapping_mul(step_r);
    if step_l > u32::MAX / (tcp.numlayers + 1) {
        return Err("packet iterator could not be allocated".into());
    }
    let include_size = (tcp.numlayers + 1) * step_l;
    if include_size as u64 > MAX_INCLUDE_BITS {
        return Err("packet count too large".into());
    }
    let mut include = Include {
        bits: vec![0; (include_size as usize).div_ceil(64)],
        size: include_size,
    };

    let mut lists = Vec::new();
    let mut total = 0;
    for pino in 0..=tcp.numpocs {
        let (prg, resno0, compno0, resno1, compno1, layno1) = if tcp.poc {
            let pc = tcp.pocs[pino as usize];
            (
                pc.prg,
                pc.resno0,
                pc.compno0,
                pc.resno1,
                pc.compno1,
                pc.layno1.min(tcp.numlayers),
            )
        } else {
            (tcp.prg, 0, 0, max_res, numcomps, tcp.numlayers)
        };
        let mut out = Vec::new();
        let ctx = PiCtx {
            comps: &comps,
            numcomps,
            tx0,
            ty0,
            tx1,
            ty1,
            step_l,
            step_r,
            step_c,
            step_p,
            resno0,
            compno0,
            resno1,
            compno1,
            layno1,
        };
        if prg == -1 {
            lists.push(None);
            continue;
        }
        ctx.run(prg, &mut include, &mut out);
        total += out.len();
        if total >= MAX_PACKETS {
            return Err("too many packets".into());
        }
        lists.push(Some(out));
    }
    // unknown progression order (COD) -> OpenJPEG errors out without decoding packets
    lists
        .into_iter()
        .map(|l| l.ok_or_else(|| "unknown progression order".to_string()))
        .collect()
}

struct PiCtx<'a> {
    comps: &'a [PiComp],
    numcomps: u32,
    tx0: u32,
    ty0: u32,
    tx1: u32,
    ty1: u32,
    step_l: u32,
    step_r: u32,
    step_c: u32,
    step_p: u32,
    resno0: u32,
    compno0: u32,
    resno1: u32,
    compno1: u32,
    layno1: u32,
}

impl PiCtx<'_> {
    #[inline]
    fn index(&self, layno: u32, resno: u32, compno: u32, precno: u32) -> u32 {
        layno
            .wrapping_mul(self.step_l)
            .wrapping_add(resno.wrapping_mul(self.step_r))
            .wrapping_add(compno.wrapping_mul(self.step_c))
            .wrapping_add(precno.wrapping_mul(self.step_p))
    }

    /// minimum dx/dy values (`pi->dx`, `pi->dy`); if `only` is given, a single component (CPRL).
    fn dxdy(&self, only: Option<usize>) -> (u32, u32) {
        let (mut dx, mut dy) = (0u32, 0u32);
        for (ci, comp) in self.comps.iter().enumerate() {
            if only.is_some_and(|o| o != ci) {
                continue;
            }
            let nr = comp.res.len() as u32;
            for (resno, r) in comp.res.iter().enumerate() {
                let sx = r.pdx + nr - 1 - resno as u32;
                if sx < 32 && comp.dx <= u32::MAX / (1u32 << sx) {
                    let v = comp.dx * (1u32 << sx);
                    dx = if dx == 0 { v } else { dx.min(v) };
                }
                let sy = r.pdy + nr - 1 - resno as u32;
                if sy < 32 && comp.dy <= u32::MAX / (1u32 << sy) {
                    let v = comp.dy * (1u32 << sy);
                    dy = if dy == 0 { v } else { dy.min(v) };
                }
            }
        }
        (dx, dy)
    }

    /// Precinct number of an (x, y, component, resolution) point for position-based orders; None if it is to be skipped.
    fn precno_at(&self, compno: u32, resno: u32, x: u64, y: u64) -> Option<u32> {
        let comp = &self.comps[compno as usize];
        let res = &comp.res[resno as usize];
        let levelno = comp.res.len() as u32 - 1 - resno;
        let (cdx, cdy) = (comp.dx as u64, comp.dy as u64);
        if levelno >= 64
            || ((cdx << levelno) >> levelno) as u32 != comp.dx
            || ((cdy << levelno) >> levelno) as u32 != comp.dy
        {
            return None;
        }
        let cd = |a: u64, b: u64| a.div_ceil(b) as u32;
        let trx0 = cd(self.tx0 as u64, cdx << levelno);
        let try0 = cd(self.ty0 as u64, cdy << levelno);
        let trx1 = cd(self.tx1 as u64, cdx << levelno);
        let try1 = cd(self.ty1 as u64, cdy << levelno);
        let rpx = res.pdx + levelno;
        let rpy = res.pdy + levelno;
        if rpx >= 64
            || rpy >= 64
            || ((cdx << rpx) >> rpx) as u32 != comp.dx
            || ((cdy << rpy) >> rpy) as u32 != comp.dy
        {
            return None;
        }
        if !(y.is_multiple_of(cdy << rpy)
            || (y == self.ty0 as u64 && !((try0 as u64) << levelno).is_multiple_of(1u64 << rpy)))
        {
            return None;
        }
        if !(x.is_multiple_of(cdx << rpx)
            || (x == self.tx0 as u64 && !((trx0 as u64) << levelno).is_multiple_of(1u64 << rpx)))
        {
            return None;
        }
        if res.pw == 0 || res.ph == 0 {
            return None;
        }
        if trx0 == trx1 || try0 == try1 {
            return None;
        }
        let prci = (cd(x, cdx << levelno) >> res.pdx).wrapping_sub(trx0 >> res.pdx);
        let prcj = (cd(y, cdy << levelno) >> res.pdy).wrapping_sub(try0 >> res.pdy);
        Some(prci.wrapping_add(prcj.wrapping_mul(res.pw)))
    }

    /// Marks and appends a packet; false: the iterator must stop (index out of bounds).
    #[inline]
    fn emit(
        &self,
        inc: &mut Include,
        out: &mut Vec<Packet>,
        c: u32,
        r: u32,
        p: u32,
        l: u32,
    ) -> bool {
        match inc.take(self.index(l, r, c, p)) {
            None => false,
            Some(true) => {
                out.push((c, r, p, l));
                out.len() < MAX_PACKETS
            }
            Some(false) => true,
        }
    }

    fn run(&self, prg: i32, inc: &mut Include, out: &mut Vec<Packet>) {
        if self.compno0 >= self.numcomps || self.compno1 > self.numcomps {
            return;
        }
        match prg {
            0 | 1 => {
                // LRCP / RLCP
                let lr = prg == 0;
                let (o1, o2) = if lr {
                    (self.layno1, self.resno1)
                } else {
                    (self.resno1, self.layno1)
                };
                let (s1, s2) = if lr {
                    (0, self.resno0)
                } else {
                    (self.resno0, 0)
                };
                for a in s1..o1 {
                    for b in s2..o2 {
                        let (layno, resno) = if lr { (a, b) } else { (b, a) };
                        for compno in self.compno0..self.compno1 {
                            let comp = &self.comps[compno as usize];
                            if resno >= comp.res.len() as u32 {
                                continue;
                            }
                            let r = &comp.res[resno as usize];
                            let precno1 = r.pw.wrapping_mul(r.ph);
                            for precno in 0..precno1 {
                                if !self.emit(inc, out, compno, resno, precno, layno) {
                                    return;
                                }
                            }
                        }
                    }
                }
            }
            2 | 3 => {
                // RPCL / PCRL
                let (dx, dy) = self.dxdy(None);
                if dx == 0 || dy == 0 {
                    return;
                }
                let positions = |f: &mut dyn FnMut(u64, u64) -> bool| -> bool {
                    let mut y = self.ty0 as u64;
                    while y < self.ty1 as u64 {
                        let mut x = self.tx0 as u64;
                        while x < self.tx1 as u64 {
                            if !f(x, y) {
                                return false;
                            }
                            x += dx as u64 - (x % dx as u64);
                        }
                        y += dy as u64 - (y % dy as u64);
                    }
                    true
                };
                if prg == 2 {
                    for resno in self.resno0..self.resno1 {
                        let ok = positions(&mut |x, y| {
                            for compno in self.compno0..self.compno1 {
                                if resno >= self.comps[compno as usize].res.len() as u32 {
                                    continue;
                                }
                                if let Some(precno) = self.precno_at(compno, resno, x, y) {
                                    for layno in 0..self.layno1 {
                                        if !self.emit(inc, out, compno, resno, precno, layno) {
                                            return false;
                                        }
                                    }
                                }
                            }
                            true
                        });
                        if !ok {
                            return;
                        }
                    }
                } else {
                    positions(&mut |x, y| {
                        for compno in self.compno0..self.compno1 {
                            let nr = self.comps[compno as usize].res.len() as u32;
                            for resno in self.resno0..self.resno1.min(nr) {
                                if let Some(precno) = self.precno_at(compno, resno, x, y) {
                                    for layno in 0..self.layno1 {
                                        if !self.emit(inc, out, compno, resno, precno, layno) {
                                            return false;
                                        }
                                    }
                                }
                            }
                        }
                        true
                    });
                }
            }
            4 => {
                // CPRL
                for compno in self.compno0..self.compno1 {
                    let (dx, dy) = self.dxdy(Some(compno as usize));
                    if dx == 0 || dy == 0 {
                        return;
                    }
                    let nr = self.comps[compno as usize].res.len() as u32;
                    let mut y = self.ty0 as u64;
                    while y < self.ty1 as u64 {
                        let mut x = self.tx0 as u64;
                        while x < self.tx1 as u64 {
                            for resno in self.resno0..self.resno1.min(nr) {
                                if let Some(precno) = self.precno_at(compno, resno, x, y) {
                                    for layno in 0..self.layno1 {
                                        if !self.emit(inc, out, compno, resno, precno, layno) {
                                            return;
                                        }
                                    }
                                }
                            }
                            x += dx as u64 - (x % dx as u64);
                        }
                        y += dy as u64 - (y % dy as u64);
                    }
                }
            }
            _ => {}
        }
    }
}

// ------------------------------------------------------------------------------------------------ t2

/// `opj_tcd_is_subband_area_of_interest` (window = image area)
#[allow(clippy::too_many_arguments)]
fn subband_of_interest(
    win: (u32, u32, u32, u32),
    tilec: &TileComp,
    ic: &ImageComp,
    qmfbid: u32,
    resno: u32,
    bandno: u32,
    b: (i32, i32, i32, i32),
) -> bool {
    let margin = if qmfbid == 1 { 2u32 } else { 3 };
    let tcx0 = (tilec.x0 as u32).max(ceildiv_u(win.0, ic.dx));
    let tcy0 = (tilec.y0 as u32).max(ceildiv_u(win.1, ic.dy));
    let tcx1 = (tilec.x1 as u32).min(ceildiv_u(win.2, ic.dx));
    let tcy1 = (tilec.y1 as u32).min(ceildiv_u(win.3, ic.dy));
    let nb = if resno == 0 {
        tilec.numresolutions - 1
    } else {
        tilec.numresolutions - resno
    };
    let x0b = bandno & 1;
    let y0b = bandno >> 1;
    let map = |t: u32, o: u32| -> u32 {
        if nb == 0 {
            t
        } else {
            let off = (1u64 << (nb - 1)) * o as u64;
            if t as u64 <= off {
                0
            } else {
                ceildivpow2_u((t as u64 - off) as u32, nb)
            }
        }
    };
    let mut tbx0 = map(tcx0, x0b);
    let mut tby0 = map(tcy0, y0b);
    let tbx1 = map(tcx1, x0b).saturating_add(margin);
    let tby1 = map(tcy1, y0b).saturating_add(margin);
    tbx0 = tbx0.saturating_sub(margin);
    tby0 = tby0.saturating_sub(margin);
    (b.0 as u32) < tbx1 && (b.1 as u32) < tby1 && (b.2 as u32) > tbx0 && (b.3 as u32) > tby0
}

fn getnumpasses(bio: &mut Bio) -> u32 {
    if bio.read(1) == 0 {
        return 1;
    }
    if bio.read(1) == 0 {
        return 2;
    }
    let n = bio.read(2);
    if n != 3 {
        return 3 + n;
    }
    let n = bio.read(5);
    if n != 31 {
        return 6 + n;
    }
    37 + bio.read(7)
}

fn floorlog2(mut a: u32) -> u32 {
    let mut l = 0;
    while a > 1 {
        a >>= 1;
        l += 1;
    }
    l
}

/// `opj_t2_init_seg`
fn init_seg(cblk: &mut Cblk, index: u32, cblksty: u32, first: bool) {
    let i = index as usize;
    if cblk.segs.len() <= i {
        cblk.segs.resize(i + 1, Seg::default());
    }
    let prev = if i > 0 { cblk.segs[i - 1].maxpasses } else { 0 };
    let seg = &mut cblk.segs[i];
    *seg = Seg::default();
    seg.maxpasses = if cblksty & CBLKSTY_TERMALL != 0 {
        1
    } else if cblksty & CBLKSTY_LAZY != 0 {
        if first {
            10
        } else if prev == 1 || prev == 10 {
            2
        } else {
            1
        }
    } else {
        109
    };
}

/// Packet header source
enum HdrSrc {
    Stream,
    Ppm,
    Ppt,
}

/// Tile decoding context
pub(super) struct TileDecoder<'a> {
    pub cp: &'a mut Cp,
    pub image: &'a mut ImageHdr,
    pub tileno: u32,
    pub strict: bool,
}

impl TileDecoder<'_> {
    /// `opj_t2_read_packet_header`: (whether there is data, bytes read)
    fn read_packet_header(
        &mut self,
        tile: &mut Tile,
        pk: Packet,
        src: &[u8],
        pos: usize,
        max_len: usize,
    ) -> Result<(bool, usize), String> {
        let (compno, resno, precno, layno) = pk;
        let tcp_csty = self.cp.tcps[self.tileno as usize].csty;
        let cblksty = self.cp.tcps[self.tileno as usize].tccps[compno as usize].cblksty;
        let res = &mut tile.comps[compno as usize].resolutions[resno as usize];
        if layno == 0 {
            for band in res.bands.iter_mut() {
                if band.is_empty() {
                    continue;
                }
                let Some(prc) = band.precincts.get_mut(precno as usize) else {
                    return Err("invalid precinct".into());
                };
                if let Some(t) = prc.incltree.as_mut() {
                    t.reset();
                }
                if let Some(t) = prc.imsbtree.as_mut() {
                    t.reset();
                }
                for c in prc.cblks.iter_mut() {
                    c.numsegs = 0;
                    c.real_num_segs = 0;
                }
            }
        }
        let mut cur = pos;
        let end = pos + max_len;
        if tcp_csty & CP_CSTY_SOP != 0
            && max_len >= 6
            && src.get(cur) == Some(&0xff)
            && src.get(cur + 1) == Some(&0x91)
        {
            cur += 6;
        }
        let hsrc = if self.cp.ppm {
            HdrSrc::Ppm
        } else if self.cp.tcps[self.tileno as usize].ppt {
            HdrSrc::Ppt
        } else {
            HdrSrc::Stream
        };
        // header data: (buffer, start, length)
        let (hbuf, hstart, hlen): (&[u8], usize, usize) = match hsrc {
            HdrSrc::Ppm => (
                self.cp.ppm_data.as_deref().unwrap_or(&[]),
                self.cp.ppm_pos,
                self.cp.ppm_len as usize,
            ),
            HdrSrc::Ppt => {
                let t = &self.cp.tcps[self.tileno as usize];
                (
                    t.ppt_data.as_deref().unwrap_or(&[]),
                    t.ppt_pos,
                    t.ppt_len as usize,
                )
            }
            HdrSrc::Stream => (src, cur, end.saturating_sub(cur)),
        };
        let hend = (hstart + hlen).min(hbuf.len());
        let mut bio = Bio::new(&hbuf[hstart.min(hend)..hend]);
        let present = bio.read(1) != 0;
        let mut data_present = false;
        if present {
            for band in res.bands.iter_mut() {
                if band.is_empty() {
                    continue;
                }
                let bnumbps = band.numbps;
                let Some(prc) = band.precincts.get_mut(precno as usize) else {
                    return Err("invalid precinct".into());
                };
                let ncb = prc.cblks.len();
                for cblkno in 0..ncb {
                    let cblk = &mut prc.cblks[cblkno];
                    let included = if cblk.numsegs == 0 {
                        match prc.incltree.as_mut() {
                            Some(t) => t.decode(&mut bio, cblkno as u32, layno as i32 + 1),
                            None => 0,
                        }
                    } else {
                        bio.read(1)
                    };
                    let cblk = &mut prc.cblks[cblkno];
                    if included == 0 {
                        cblk.numnewpasses = 0;
                        continue;
                    }
                    if cblk.numsegs == 0 {
                        let mut i = 0i32;
                        if let Some(t) = prc.imsbtree.as_mut() {
                            while t.decode(&mut bio, cblkno as u32, i) == 0 {
                                i += 1;
                                if i > 1 << 20 {
                                    return Err("corrupt zero-bit-plane tree".into());
                                }
                            }
                        }
                        let cblk = &mut prc.cblks[cblkno];
                        cblk.mb = bnumbps as u32;
                        cblk.numbps = (bnumbps as u32).wrapping_add(1).wrapping_sub(i as u32);
                        cblk.numlenbits = 3;
                    }
                    let cblk = &mut prc.cblks[cblkno];
                    cblk.numnewpasses = getnumpasses(&mut bio);
                    let mut increment = 0u32;
                    while bio.read(1) != 0 {
                        increment += 1;
                        if increment > 64 {
                            break;
                        }
                    }
                    cblk.numlenbits = cblk.numlenbits.wrapping_add(increment);
                    let mut segno;
                    if cblk.numsegs == 0 {
                        segno = 0;
                        init_seg(cblk, 0, cblksty, true);
                    } else {
                        segno = cblk.numsegs - 1;
                        if cblk.segs[segno as usize].numpasses
                            == cblk.segs[segno as usize].maxpasses
                        {
                            segno += 1;
                            init_seg(cblk, segno, cblksty, false);
                        }
                    }
                    let mut n = cblk.numnewpasses as i32;
                    let ht = cblksty & CBLKSTY_HT != 0;
                    loop {
                        let seg = &mut cblk.segs[segno as usize];
                        seg.numnewpasses = if ht {
                            if segno == 0 { 1 } else { n as u32 }
                        } else {
                            (seg.maxpasses as i32 - seg.numpasses as i32).min(n) as u32
                        };
                        let bit_number = cblk.numlenbits.wrapping_add(floorlog2(seg.numnewpasses));
                        if bit_number > 32 {
                            return Err("invalid bit count".into());
                        }
                        let v = bio.read(bit_number);
                        let seg = &mut cblk.segs[segno as usize];
                        seg.newlen = v;
                        n -= seg.numnewpasses as i32;
                        if n > 0 {
                            segno += 1;
                            if segno > 10_000 {
                                return Err("too many segments".into());
                            }
                            init_seg(cblk, segno, cblksty, false);
                        } else {
                            break;
                        }
                    }
                }
            }
            if !bio.inalign() {
                return Err("packet header not aligned".into());
            }
            data_present = true;
        } else {
            bio.inalign();
        }
        let mut hdr = bio.bp;
        if tcp_csty & CP_CSTY_EPH != 0 {
            if hlen.wrapping_sub(hdr) < 2 {
                return Err("no room for EPH".into());
            }
            if hbuf.get(hstart + hdr) != Some(&0xff) || hbuf.get(hstart + hdr + 1) != Some(&0x92) {
                return Err("EPH expected".into());
            }
            hdr += 2;
        }
        if present && hdr == 0 {
            return Err("empty packet header".into());
        }
        match hsrc {
            HdrSrc::Stream => cur += hdr,
            HdrSrc::Ppm => {
                self.cp.ppm_len = self.cp.ppm_len.wrapping_sub(hdr as u32);
                self.cp.ppm_pos += hdr;
            }
            HdrSrc::Ppt => {
                let t = &mut self.cp.tcps[self.tileno as usize];
                t.ppt_len = t.ppt_len.wrapping_sub(hdr as u32);
                t.ppt_pos += hdr;
            }
        }
        Ok((data_present, cur - pos))
    }

    /// `opj_t2_read_packet_data` (`skip`: `opj_t2_skip_packet_data`)
    fn read_packet_data(
        &mut self,
        tile: &mut Tile,
        pk: Packet,
        pos: usize,
        max_len: usize,
        skip: bool,
    ) -> Result<usize, String> {
        let (compno, resno, precno, _) = pk;
        let res = &mut tile.comps[compno as usize].resolutions[resno as usize];
        let mut cur = 0usize;
        let mut partial = false;
        for band in res.bands.iter_mut() {
            if band.is_empty() {
                continue;
            }
            let Some(prc) = band.precincts.get_mut(precno as usize) else {
                continue;
            };
            for cblk in prc.cblks.iter_mut() {
                if cblk.numnewpasses == 0 {
                    continue;
                }
                if !skip && (partial || cblk.corrupted) {
                    cblk.chunks.clear();
                    cblk.corrupted = true;
                    continue;
                }
                let mut segi = if cblk.numsegs == 0 {
                    cblk.numsegs = 1;
                    0usize
                } else {
                    let s = cblk.numsegs as usize - 1;
                    let seg = cblk.segs.get(s).ok_or("segment")?;
                    if seg.numpasses == seg.maxpasses {
                        cblk.numsegs += 1;
                        s + 1
                    } else {
                        s
                    }
                };
                loop {
                    let seg = *cblk.segs.get(segi).ok_or("segment")?;
                    if cur as u64 + seg.newlen as u64 > max_len as u64 {
                        if self.strict {
                            return Err("segment too long".into());
                        }
                        if skip {
                            return Ok(max_len);
                        }
                        partial = true;
                        cblk.corrupted = true;
                        cblk.chunks.clear();
                        break;
                    }
                    if !skip {
                        cblk.chunks.push((pos + cur, seg.newlen));
                    }
                    cur += seg.newlen as usize;
                    let s = &mut cblk.segs[segi];
                    if !skip {
                        s.len = s.len.wrapping_add(s.newlen);
                    }
                    s.numpasses += s.numnewpasses;
                    cblk.numnewpasses -= s.numnewpasses;
                    if !skip {
                        s.real_num_passes = s.numpasses;
                    }
                    if cblk.numnewpasses > 0 {
                        segi += 1;
                        cblk.numsegs += 1;
                    } else {
                        break;
                    }
                }
                if !skip {
                    cblk.real_num_segs = cblk.numsegs;
                }
            }
        }
        Ok(if partial { max_len } else { cur })
    }

    /// `opj_t2_decode_packets`
    fn t2_decode(&mut self, tile: &mut Tile, src: &[u8]) -> Result<(), String> {
        let lists = packet_lists(self.cp, self.image, self.tileno)?;
        let win = (self.image.x0, self.image.y0, self.image.x1, self.image.y1);
        let mut pos = 0usize;
        let mut max_len = src.len();
        let nl = self.cp.tcps[self.tileno as usize].num_layers_to_decode;
        for list in lists {
            let mut first_pass_failed = vec![true; self.image.comps.len()];
            for pk in list {
                let (compno, resno, precno, layno) = pk;
                let tilec = &tile.comps[compno as usize];
                let qmfbid = self.cp.tcps[self.tileno as usize].tccps[compno as usize].qmfbid;
                let skip = if layno >= nl || resno >= tilec.minimum_num_resolutions {
                    true
                } else {
                    let res = &tilec.resolutions[resno as usize];
                    !res.bands.iter().any(|b| {
                        b.precincts.get(precno as usize).is_some_and(|p| {
                            subband_of_interest(
                                win,
                                tilec,
                                &self.image.comps[compno as usize],
                                qmfbid,
                                resno,
                                b.bandno,
                                (p.x0, p.y0, p.x1, p.y1),
                            )
                        })
                    })
                };
                let (present, hlen) = self.read_packet_header(tile, pk, src, pos, max_len)?;
                let mut nread = hlen;
                if !skip {
                    first_pass_failed[compno as usize] = false;
                }
                if present {
                    nread += self.read_packet_data(tile, pk, pos + hlen, max_len - hlen, skip)?;
                }
                let ic = &mut self.image.comps[compno as usize];
                if !skip {
                    ic.resno_decoded = ic.resno_decoded.max(resno);
                }
                if first_pass_failed[compno as usize] && ic.resno_decoded == 0 {
                    ic.resno_decoded = tile.comps[compno as usize].minimum_num_resolutions - 1;
                }
                pos += nread;
                max_len -= nread;
            }
        }
        Ok(())
    }

    /// `opj_tcd_decode_tile` (whole-tile path): results in `tile.comps[*].data`.
    pub fn decode(&mut self, tile: &mut Tile, src: &[u8]) -> Result<(), String> {
        let tcp_idx = self.tileno as usize;
        for tc in tile.comps.iter_mut() {
            let r = &tc.resolutions[tc.minimum_num_resolutions as usize - 1];
            let n = (r.x1 - r.x0).max(0) as usize * (r.y1 - r.y0).max(0) as usize;
            tc.data = super::zero_samples(n)?;
        }
        self.t2_decode(tile, src)?;
        // tier 1
        let tcp = &self.cp.tcps[tcp_idx];
        let win = (self.image.x0, self.image.y0, self.image.x1, self.image.y1);
        // Code blocks are independent (OpenJPEG also distributes them across threads): first the blocks of interest
        // are listed in order, decoding (MQ + passes + ROI) happens in threads, and the results are again
        // written to the tile data in list order. The first error (decoding or placement) comes from the same
        // block as in the sequential version; on success the output is bit-for-bit identical to a sequential run.
        for (compno, tc) in tile.comps.iter_mut().enumerate() {
            let tccp = &tcp.tccps[compno];
            let ic = &self.image.comps[compno];
            let tile_w = {
                let r = &tc.resolutions[tc.minimum_num_resolutions as usize - 1];
                (r.x1 - r.x0) as usize
            };
            let tcv = TileCompView {
                x0: tc.x0,
                y0: tc.y0,
                x1: tc.x1,
                y1: tc.y1,
                numresolutions: tc.numresolutions,
            };
            let min_res = tc.minimum_num_resolutions as usize;
            let TileComp {
                resolutions, data, ..
            } = tc;
            // (block, band, width/height of the previous resolution)
            let mut jobs: Vec<(&Cblk, &Band, i32, i32)> = Vec::new();
            for resno in 0..min_res {
                let (prev_w, prev_h) = if resno > 0 {
                    let p = &resolutions[resno - 1];
                    (p.x1 - p.x0, p.y1 - p.y0)
                } else {
                    (0, 0)
                };
                let res = &resolutions[resno];
                for band in &res.bands {
                    for prc in &band.precincts {
                        if !tcv.interest(
                            win,
                            ic,
                            tccp.qmfbid,
                            resno as u32,
                            band.bandno,
                            (prc.x0, prc.y0, prc.x1, prc.y1),
                        ) {
                            continue;
                        }
                        for cblk in &prc.cblks {
                            if !tcv.interest(
                                win,
                                ic,
                                tccp.qmfbid,
                                resno as u32,
                                band.bandno,
                                (cblk.x0, cblk.y0, cblk.x1, cblk.y1),
                            ) {
                                continue;
                            }
                            jobs.push((cblk, band, prev_w, prev_h));
                        }
                    }
                }
            }
            // Decodes one block; the result is in `w.t1.data` (block-sized).
            let run = |w: &mut Cblk1,
                       (cblk, band, _, _): (&Cblk, &Band, i32, i32)|
             -> Result<(), String> {
                let Cblk1 { t1, segbuf, cdata } = w;
                segbuf.clear();
                cdata.clear();
                if !cblk.corrupted && !cblk.chunks.is_empty() {
                    for &(off, len) in &cblk.chunks {
                        let e = (off + len as usize).min(src.len());
                        cdata.extend_from_slice(&src[off.min(e)..e]);
                    }
                    for s in &cblk.segs[..(cblk.real_num_segs as usize).min(cblk.segs.len())] {
                        segbuf.push((s.len, s.real_num_passes));
                    }
                }
                let cw = (cblk.x1 - cblk.x0).max(0) as usize;
                let ch = (cblk.y1 - cblk.y0).max(0) as usize;
                if tccp.cblksty & CBLKSTY_HT != 0 {
                    // opj_t1_ht_decode_cblk: segments via numsegs, the corruption flag is not checked
                    segbuf.clear();
                    cdata.clear();
                    for &(off, len) in &cblk.chunks {
                        let e = (off + len as usize).min(src.len());
                        cdata.extend_from_slice(&src[off.min(e)..e]);
                    }
                    for s in cblk.segs.iter().take((cblk.numsegs as usize).min(2)) {
                        segbuf.push((s.len, s.real_num_passes));
                    }
                    let inp = HtInput {
                        data: cdata,
                        has_chunks: !cblk.chunks.is_empty(),
                        segs: segbuf,
                        mb: cblk.mb,
                        numbps: cblk.numbps,
                        w: cw,
                        h: ch,
                        cblksty: tccp.cblksty,
                    };
                    ht::decode_cblk(&inp, tccp.roishift as u32, &mut t1.data)?;
                } else {
                    let inp = CblkInput {
                        data: cdata,
                        segs: segbuf,
                        numbps: cblk.numbps,
                        w: cw,
                        h: ch,
                    };
                    if !t1.decode_cblk(&inp, band.bandno, tccp.roishift as u32, tccp.cblksty) {
                        return Err("code block could not be decoded (bpno >= 31)".into());
                    }
                }
                // ROI shift
                if tccp.roishift != 0 {
                    if tccp.roishift >= 31 {
                        t1.data.iter_mut().for_each(|v| *v = 0);
                    } else {
                        let thresh = 1i32 << tccp.roishift;
                        for v in t1.data.iter_mut() {
                            let mag = v.wrapping_abs();
                            if mag >= thresh {
                                let m = mag >> tccp.roishift;
                                *v = if *v < 0 { -m } else { m };
                            }
                        }
                    }
                }
                Ok(())
            };
            // Places the decoded block into the tile data (inverse quantization).
            let place = |data: &mut [i32],
                         vals: &[i32],
                         (cblk, band, prev_w, prev_h): (&Cblk, &Band, i32, i32)|
             -> Result<(), String> {
                let cw = (cblk.x1 - cblk.x0).max(0) as usize;
                let ch = (cblk.y1 - cblk.y0).max(0) as usize;
                let mut x = (cblk.x0 - band.x0).max(0) as usize;
                let mut y = (cblk.y0 - band.y0).max(0) as usize;
                if band.bandno & 1 != 0 {
                    x += prev_w as usize;
                }
                if band.bandno & 2 != 0 {
                    y += prev_h as usize;
                }
                if x + cw > tile_w || (y + ch) * tile_w > data.len() {
                    return Err("code block outside tile".into());
                }
                if tccp.qmfbid == 1 {
                    for j in 0..ch {
                        let dst = &mut data[(y + j) * tile_w + x..(y + j) * tile_w + x + cw];
                        for (d, s) in dst.iter_mut().zip(&vals[j * cw..j * cw + cw]) {
                            *d = s / 2;
                        }
                    }
                } else {
                    let stepsize = 0.5f32 * band.stepsize;
                    for j in 0..ch {
                        let dst = &mut data[(y + j) * tile_w + x..(y + j) * tile_w + x + cw];
                        for (d, s) in dst.iter_mut().zip(&vals[j * cw..j * cw + cw]) {
                            *d = ((*s as f32) * stepsize).to_bits() as i32;
                        }
                    }
                }
                Ok(())
            };
            let area: usize = jobs
                .iter()
                .map(|(c, ..)| (c.x1 - c.x0).max(0) as usize * (c.y1 - c.y0).max(0) as usize)
                .sum();
            let threads = t1_threads(jobs.len(), area);
            if threads <= 1 {
                let mut w = Cblk1::default();
                for &j in &jobs {
                    run(&mut w, j)?;
                    place(data, &w.t1.data, j)?;
                }
            } else {
                let next = std::sync::atomic::AtomicUsize::new(0);
                let parts: Vec<Vec<(usize, Result<Vec<i32>, String>)>> = std::thread::scope(|sc| {
                    let hs: Vec<_> = (0..threads)
                        .map(|_| {
                            sc.spawn(|| {
                                crate::platform::worker_qos();
                                let mut w = Cblk1::default();
                                let mut out = Vec::new();
                                loop {
                                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                    if i >= jobs.len() {
                                        break;
                                    }
                                    out.push((
                                        i,
                                        run(&mut w, jobs[i])
                                            .map(|_| std::mem::take(&mut w.t1.data)),
                                    ));
                                }
                                out
                            })
                        })
                        .collect();
                    hs.into_iter()
                        .map(|h| h.join().expect("code block thread"))
                        .collect()
                });
                let mut res: Vec<Option<Result<Vec<i32>, String>>> =
                    (0..jobs.len()).map(|_| None).collect();
                for (i, r) in parts.into_iter().flatten() {
                    res[i] = Some(r);
                }
                for (&j, r) in jobs.iter().zip(res) {
                    let vals = r.expect("all blocks decoded")?;
                    place(data, &vals, j)?;
                }
            }
        }
        // inverse wavelet: components are independent — with several large components each runs in its own thread
        // (result identical to a sequential run)
        let fused = dwt::fused_mode();
        let image = &self.image;
        let idwt = |compno: usize, tc: &mut TileComp| {
            let numres = image.comps[compno].resno_decoded as usize + 1;
            let boxes: Vec<dwt::ResBox> = tc
                .resolutions
                .iter()
                .map(|r| (r.x0, r.y0, r.x1, r.y1))
                .collect();
            let r = &tc.resolutions[tc.minimum_num_resolutions as usize - 1];
            let w = (r.x1 - r.x0) as usize;
            let numres = numres.min(boxes.len());
            if tcp.tccps[compno].qmfbid == 1 {
                dwt::decode_53(&mut tc.data, &boxes, numres, w);
            } else {
                dwt::decode_97_mode(&mut tc.data, &boxes, numres, w, fused);
            }
        };
        let big = tile
            .comps
            .iter()
            .filter(|c| c.data.len() >= 256 * 1024)
            .count();
        if big >= 2 && crate::compat::adapter::page_threads() > 1 {
            std::thread::scope(|sc| {
                for (compno, tc) in tile.comps.iter_mut().enumerate() {
                    let idwt = &idwt;
                    sc.spawn(move || {
                        crate::platform::worker_qos();
                        idwt(compno, tc)
                    });
                }
            });
        } else {
            for (compno, tc) in tile.comps.iter_mut().enumerate() {
                idwt(compno, tc);
            }
        }
        // component transform
        if tcp.mct != 0 {
            let nc = tile.comps.len();
            if nc >= 3 {
                let mnr = tile.comps[0].minimum_num_resolutions;
                if tile.comps[1].minimum_num_resolutions != mnr
                    || tile.comps[2].minimum_num_resolutions != mnr
                {
                    return Err("tile component sizes differ (MCT)".into());
                }
                let area = |c: &TileComp| {
                    let r = &c.resolutions[mnr as usize - 1];
                    (r.x1 - r.x0) as u64 * (r.y1 - r.y0) as u64
                };
                let n = area(&tile.comps[0]);
                let rd = |i: usize| self.image.comps[i].resno_decoded;
                if rd(0) != rd(1)
                    || rd(0) != rd(2)
                    || area(&tile.comps[1]) != n
                    || area(&tile.comps[2]) != n
                {
                    return Err("tile component sizes differ (MCT)".into());
                }
                let (a, rest) = tile.comps.split_at_mut(1);
                let (b, c) = rest.split_at_mut(1);
                let n = n as usize;
                if tcp.tccps[0].qmfbid == 1 {
                    dwt::rct(
                        &mut a[0].data[..n],
                        &mut b[0].data[..n],
                        &mut c[0].data[..n],
                    );
                } else {
                    dwt::ict(
                        &mut a[0].data[..n],
                        &mut b[0].data[..n],
                        &mut c[0].data[..n],
                    );
                }
            }
        }
        // DC shift + clamping
        for (compno, tc) in tile.comps.iter_mut().enumerate() {
            let ic = &self.image.comps[compno];
            let tccp = &tcp.tccps[compno];
            let r = &tc.resolutions[ic.resno_decoded as usize];
            let width = (r.x1 - r.x0) as usize;
            let height = (r.y1 - r.y0) as usize;
            let full = &tc.resolutions[tc.minimum_num_resolutions as usize - 1];
            let stride = (full.x1 - full.x0) as usize;
            let (lmin, lmax): (i64, i64) = if ic.sgnd != 0 {
                (-(1i64 << (ic.prec - 1)), (1i64 << (ic.prec - 1)) - 1)
            } else {
                (0, ((1u64 << ic.prec) - 1) as u32 as i32 as i64)
            };
            if width == 0 || height == 0 {
                continue;
            }
            let shift = tccp.dc_level_shift as i64;
            let reversible = tccp.qmfbid == 1;
            for j in 0..height {
                let row = &mut tc.data[j * stride..j * stride + width];
                if reversible {
                    for v in row {
                        *v = ((*v as i64 + shift) as i32 as i64).clamp(lmin, lmax) as i32;
                    }
                } else {
                    for v in row {
                        let f = f32::from_bits(*v as u32);
                        *v = if f > i32::MAX as f32 {
                            lmax as i32
                        } else if f < i32::MIN as f32 {
                            lmin as i32
                        } else {
                            (lrintf(f) + shift).clamp(lmin, lmax) as i32
                        };
                    }
                }
            }
        }
        Ok(())
    }
}

/// `opj_lrintf` (`lrintf`: round to nearest, ties to even) for a value in the `i32` range. On x86-64 this is
/// `cvtss2si` (what lrintf compiles to; `f32::round_ties_even` would be a software routine without SSE4.1);
/// elsewhere `round_ties_even` (one instruction on aarch64).
#[inline(always)]
fn lrintf(f: f32) -> i64 {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: SSE is part of the x86-64 baseline; MXCSR is in its default round-to-nearest-even mode
    return unsafe { std::arch::x86_64::_mm_cvtss_si64(std::arch::x86_64::_mm_set_ss(f)) };
    #[cfg(not(target_arch = "x86_64"))]
    return f.round_ties_even() as i64;
}

/// Tile-component geometry for `opj_tcd_is_subband_area_of_interest` (borrow-conflict-free copy).
/// Code block decoder thread workspace
#[derive(Default)]
struct Cblk1 {
    t1: T1,
    segbuf: Vec<(u32, u32)>,
    cdata: Vec<u8>,
}

/// Tier 1 thread count: page thread policy (`TESSEROXIDE_THREADS` / `OMP_THREAD_LIMIT` /
/// core count, see `compat::adapter::page_threads`); for small tiles (thread startup
/// cost dominates) a single thread.
fn t1_threads(nblocks: usize, area: usize) -> usize {
    if nblocks < 8 || area < 64 * 1024 {
        return 1;
    }
    crate::compat::adapter::page_threads()
        .min(nblocks / 4)
        .max(1)
}

struct TileCompView {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    numresolutions: u32,
}

impl TileCompView {
    fn interest(
        &self,
        win: (u32, u32, u32, u32),
        ic: &ImageComp,
        qmfbid: u32,
        resno: u32,
        bandno: u32,
        b: (i32, i32, i32, i32),
    ) -> bool {
        let tc = TileComp {
            x0: self.x0,
            y0: self.y0,
            x1: self.x1,
            y1: self.y1,
            numresolutions: self.numresolutions,
            minimum_num_resolutions: 0,
            resolutions: Vec::new(),
            data: Vec::new(),
        };
        subband_of_interest(win, &tc, ic, qmfbid, resno, bandno, b)
    }
}

impl Tile {
    /// (x0, y0, x1, y1) at the decoded resolution, row stride and data (input of `opj_j2k_update_image_data`).
    pub fn comp_output(
        &self,
        compno: usize,
        resno_decoded: u32,
    ) -> ((i32, i32, i32, i32), usize, &[i32]) {
        let tc = &self.comps[compno];
        let r = &tc.resolutions[(resno_decoded as usize).min(tc.resolutions.len() - 1)];
        let full = &tc.resolutions[tc.minimum_num_resolutions as usize - 1];
        (
            (r.x0, r.y0, r.x1, r.y1),
            (full.x1 - full.x0) as usize,
            &tc.data,
        )
    }
    pub fn take_data(&mut self, compno: usize) -> Vec<i32> {
        std::mem::take(&mut self.comps[compno].data)
    }
}
