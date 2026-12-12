// Derived from OpenJPEG 2.5.4 (https://github.com/uclouvain/openjpeg),
// BSD-2-Clause: src/lib/openjp2/j2k.c
//   Copyright (c) 2002-2014, Universite catholique de Louvain (UCL), Belgium
//   Copyright (c) 2002-2014, Professor Benoit Macq
//   Copyright (c) 2001-2003, David Janssens
//   Copyright (c) 2002-2003, Yannick Verschueren
//   Copyright (c) 2003-2007, Francois-Olivier Devaux
//   Copyright (c) 2003-2014, Antonin Descampe
//   Copyright (c) 2005, Herve Drolon, FreeImage Team
//   Copyright (c) 2008, Jerome Fimes, Communications & Systemes <jerome.fimes@c-s.fr>
//   Copyright (c) 2006-2007, Parvatha Elangovan
//   Copyright (c) 2010-2011, Kaori Hagihara
//   Copyright (c) 2011-2012, Centre National d'Etudes Spatiales (CNES), France
//   Copyright (c) 2012, CS Systemes d'Information, France
//   Copyright (c) 2017, IntoPIX SA <support@intopix.com>
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 6.

//! JPEG 2000 codestream decoder (OpenJPEG 2.5.4 `j2k.c`): main header markers, tile part headers
//! (SOT/SOD, TNsot correction, PPM/PPT), decoding tiles and copying them into the output image.
//!
//! Leptonica defaults: `cp_reduce = 0`, `cp_layer = 0` (all layers), no region selection, strict mode
//! (`strict = OPJ_TRUE`, the OpenJPEG 2.5 default: a truncated stream is an error).
use super::tcd::{self, Cp, ImageComp, ImageHdr, Poc, StepSize, Tccp, Tcp, TileDecoder};

pub(super) type R<T> = std::result::Result<T, String>;

const MS_SOC: u32 = 0xff4f;
const MS_SOT: u32 = 0xff90;
const MS_SOD: u32 = 0xff93;
const MS_EOC: u32 = 0xffd9;
const MS_CAP: u32 = 0xff50;
const MS_SIZ: u32 = 0xff51;
const MS_COD: u32 = 0xff52;
const MS_COC: u32 = 0xff53;
const MS_TLM: u32 = 0xff55;
const MS_PLM: u32 = 0xff57;
const MS_PLT: u32 = 0xff58;
const MS_CPF: u32 = 0xff59;
const MS_QCD: u32 = 0xff5c;
const MS_QCC: u32 = 0xff5d;
const MS_RGN: u32 = 0xff5e;
const MS_POC: u32 = 0xff5f;
const MS_PPM: u32 = 0xff60;
const MS_PPT: u32 = 0xff61;
const MS_CRG: u32 = 0xff63;
const MS_COM: u32 = 0xff64;
const MS_MCT: u32 = 0xff74;
const MS_MCC: u32 = 0xff75;
const MS_MCO: u32 = 0xff77;
const MS_CBD: u32 = 0xff78;
const MS_SOP: u32 = 0xff91;

/// Upper bound on the total number of samples in the output image (against corrupt/oversized files; 2^28 = 1 GiB i32)
pub(super) const MAX_IMAGE_SAMPLES: u64 = 1 << 28;
/// Upper bound on tiles x components: every tile gets its own parameters for every component (about 1 KB each).
/// Enough for the 65535 tiles the format allows with 4 components.
const MAX_TILE_COMPS: usize = 1 << 18;

const ST_MHSIZ: u32 = 0x0002;
const ST_MH: u32 = 0x0004;
const ST_TPHSOT: u32 = 0x0008;
const ST_TPH: u32 = 0x0010;
const ST_NEOC: u32 = 0x0040;
const ST_DATA: u32 = 0x0080;
const ST_EOC: u32 = 0x0100;

/// Memory stream (Leptonica `opjCreateMemoryStream` + `opj_stream_*`).
pub(super) struct Stream<'a> {
    pub d: &'a [u8],
    pub pos: usize,
}

impl<'a> Stream<'a> {
    pub fn left(&self) -> usize {
        self.d.len().saturating_sub(self.pos)
    }
    /// Reads at most n bytes (may be a short read).
    pub fn read(&mut self, n: usize) -> &'a [u8] {
        let s = self.pos.min(self.d.len());
        let e = (s + n).min(self.d.len());
        self.pos = e;
        &self.d[s..e]
    }
    pub fn read_exact(&mut self, n: usize) -> Option<&'a [u8]> {
        let r = self.read(n);
        if r.len() == n { Some(r) } else { None }
    }
    pub fn read_u16(&mut self) -> Option<u32> {
        self.read_exact(2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]) as u32)
    }
    /// `opj_stream_read_skip`: if it would go past the end, goes to the end and returns the number of bytes skipped (-1 if 0).
    pub fn skip(&mut self, n: usize) -> i64 {
        let left = self.left();
        if n > left {
            self.pos = self.d.len();
            return if left == 0 { -1 } else { left as i64 };
        }
        self.pos += n;
        n as i64
    }
}

fn be(d: &[u8], n: usize) -> u32 {
    d[..n].iter().fold(0u32, |a, &b| (a << 8) | b as u32)
}

/// Marker handler: in which states it is valid.
fn marker_states(id: u32) -> Option<u32> {
    Some(match id {
        MS_SOT => ST_MH | ST_TPHSOT,
        MS_COD | MS_COC | MS_RGN | MS_QCD | MS_QCC | MS_POC | MS_COM | MS_MCT | MS_MCC | MS_MCO => {
            ST_MH | ST_TPH
        }
        MS_SIZ => ST_MHSIZ,
        MS_TLM | MS_PLM | MS_PPM | MS_CRG | MS_CBD | MS_CAP | MS_CPF => ST_MH,
        MS_PLT | MS_PPT => ST_TPH,
        MS_SOP => 0,
        _ => return None,
    })
}
/// States of an unknown marker (`J2K_MS_UNK`)
const UNK_STATES: u32 = ST_MH | ST_TPH;

/// Codestream decoder (`opj_j2k_t`, decoder side).
pub(super) struct J2k {
    pub cp: Cp,
    pub image: ImageHdr,
    default_tcp: Tcp,
    state: u32,
    current_tile_number: u32,
    sot_length: u32,
    last_tile_part: bool,
    can_decode: bool,
    nb_tile_parts_correction_checked: bool,
    nb_tile_parts_correction: u32,
    /// JP2 `ihdr` sizes (0: absent)
    pub ihdr_w: u32,
    pub ihdr_h: u32,
    rsiz: u32,
}

impl J2k {
    pub fn new() -> J2k {
        J2k {
            cp: Cp::default(),
            image: ImageHdr::default(),
            default_tcp: Tcp::default(),
            state: 0,
            current_tile_number: 0,
            sot_length: 0,
            last_tile_part: false,
            can_decode: false,
            nb_tile_parts_correction_checked: false,
            nb_tile_parts_correction: 0,
            ihdr_w: 0,
            ihdr_h: 0,
            rsiz: 0,
        }
    }

    fn tcp_mut(&mut self) -> &mut Tcp {
        if self.state == ST_TPH {
            &mut self.cp.tcps[self.current_tile_number as usize]
        } else {
            &mut self.default_tcp
        }
    }

    // -------------------------------------------------------------------------------------- main header

    /// `opj_j2k_read_header_procedure` + `opj_j2k_copy_default_tcp_and_create_tcd`
    pub fn read_header(&mut self, s: &mut Stream) -> R<()> {
        self.state = 0x0001;
        if s.read_u16() != Some(MS_SOC) {
            return Err("expected SOC".into());
        }
        self.state = ST_MHSIZ;
        let mut marker = s.read_u16().ok_or("stream too short")?;
        let (mut has_siz, mut has_cod, mut has_qcd) = (false, false, false);
        while marker != MS_SOT {
            if marker < 0xff00 {
                return Err(format!("expected marker: {marker:#x}"));
            }
            let mut states = marker_states(marker);
            if states.is_none() {
                marker = self.read_unk(s)?;
                if marker == MS_SOT {
                    break;
                }
                states = marker_states(marker);
            }
            let st = states.unwrap_or(UNK_STATES);
            has_siz |= marker == MS_SIZ;
            has_cod |= marker == MS_COD;
            has_qcd |= marker == MS_QCD;
            if self.state & st == 0 {
                return Err("marker not at expected position".into());
            }
            let size = s.read_u16().ok_or("stream too short")?;
            if size < 2 {
                return Err("invalid marker size".into());
            }
            let data = s.read_exact(size as usize - 2).ok_or("stream too short")?;
            if states.is_none() || st == 0 {
                return Err("no marker handler".into());
            }
            self.handle(marker, data)?;
            marker = s.read_u16().ok_or("stream too short")?;
        }
        if !has_siz || !has_cod || !has_qcd {
            return Err("missing SIZ/COD/QCD".into());
        }
        self.merge_ppm()?;
        self.state = ST_TPHSOT;
        // copy the default tile parameters to every tile
        let nt = self.cp.tcps.len();
        for i in 0..nt {
            let mut t = self.default_tcp.clone();
            t.cod = false;
            t.ppt = false;
            t.ppt_data = None;
            t.ppt_markers.clear();
            t.current_tile_part_number = -1;
            t.data = None;
            self.cp.tcps[i] = t;
        }
        Ok(())
    }

    /// `opj_j2k_read_unk`: advances 2 bytes at a time until a known marker.
    fn read_unk(&mut self, s: &mut Stream) -> R<u32> {
        loop {
            let m = s.read_u16().ok_or("stream too short")?;
            if m >= 0xff00 {
                let st = marker_states(m).unwrap_or(UNK_STATES);
                if self.state & st == 0 {
                    return Err("marker not at expected position".into());
                }
                if marker_states(m).is_some() {
                    return Ok(m);
                }
            }
        }
    }

    fn handle(&mut self, marker: u32, d: &[u8]) -> R<()> {
        match marker {
            MS_SIZ => self.read_siz(d),
            MS_COD => self.read_cod(d),
            MS_COC => self.read_coc(d),
            MS_QCD => self.read_qcd(d),
            MS_QCC => self.read_qcc(d),
            MS_RGN => self.read_rgn(d),
            MS_POC => self.read_poc(d),
            MS_TLM | MS_PLM => {
                if d.len() < if marker == MS_TLM { 2 } else { 1 } {
                    return Err("TLM/PLM could not be read".into());
                }
                Ok(())
            }
            MS_PLT => {
                if d.is_empty() {
                    return Err("PLT could not be read".into());
                }
                let mut len = 0u32;
                for &b in &d[1..] {
                    len |= (b & 0x7f) as u32;
                    if b & 0x80 != 0 {
                        len = len.wrapping_shl(7);
                    } else {
                        len = 0;
                    }
                }
                if len != 0 {
                    Err("PLT could not be read".into())
                } else {
                    Ok(())
                }
            }
            MS_PPM => self.read_ppm(d),
            MS_PPT => self.read_ppt(d),
            MS_CRG => {
                if d.len() != self.image.comps.len() * 4 {
                    return Err("CRG could not be read".into());
                }
                Ok(())
            }
            MS_COM | MS_CAP | MS_CPF => Ok(()),
            MS_CBD => self.read_cbd(d),
            MS_MCT | MS_MCC | MS_MCO => {
                Err("Part 2 multi-component transform (MCT/MCC/MCO) not supported".into())
            }
            MS_SOT => self.read_sot(d),
            _ => Err("no marker handler".into()),
        }
    }

    fn read_siz(&mut self, d: &[u8]) -> R<()> {
        if d.len() < 36 || !(d.len() - 36).is_multiple_of(3) {
            return Err("invalid SIZ size".into());
        }
        let nb_comp = (d.len() - 36) / 3;
        self.rsiz = be(d, 2);
        let im = &mut self.image;
        im.x1 = be(&d[2..], 4);
        im.y1 = be(&d[6..], 4);
        im.x0 = be(&d[10..], 4);
        im.y0 = be(&d[14..], 4);
        let cp = &mut self.cp;
        cp.tdx = be(&d[18..], 4);
        cp.tdy = be(&d[22..], 4);
        cp.tx0 = be(&d[26..], 4);
        cp.ty0 = be(&d[30..], 4);
        let csiz = be(&d[34..], 2);
        if csiz >= 16385 {
            return Err("SIZ: invalid component count".into());
        }
        if csiz as usize != nb_comp {
            return Err("SIZ: component count mismatch".into());
        }
        if im.x0 >= im.x1 || im.y0 >= im.y1 {
            return Err("SIZ: image size zero/negative".into());
        }
        if cp.tdx == 0 || cp.tdy == 0 {
            return Err("SIZ: invalid tile size".into());
        }
        let tx1 = cp.tx0.saturating_add(cp.tdx);
        let ty1 = cp.ty0.saturating_add(cp.tdy);
        if cp.tx0 > im.x0 || cp.ty0 > im.y0 || tx1 <= im.x0 || ty1 <= im.y0 {
            return Err("SIZ: invalid tile offset".into());
        }
        let (siz_w, siz_h) = (im.x1 - im.x0, im.y1 - im.y0);
        if self.ihdr_w > 0 && self.ihdr_h > 0 && (self.ihdr_w != siz_w || self.ihdr_h != siz_h) {
            return Err("SIZ and ihdr dimensions differ".into());
        }
        im.comps.clear();
        for i in 0..nb_comp {
            let o = 36 + 3 * i;
            let t = d[o] as u32;
            let c = ImageComp {
                prec: (t & 0x7f) + 1,
                sgnd: t >> 7,
                dx: d[o + 1] as u32,
                dy: d[o + 2] as u32,
                ..Default::default()
            };
            if c.dx < 1 || c.dy < 1 {
                return Err("SIZ: invalid subsampling".into());
            }
            if c.prec > 31 {
                return Err("SIZ: precision > 31".into());
            }
            im.comps.push(c);
        }
        cp.tw = ((im.x1 - cp.tx0) as u64).div_ceil(cp.tdx as u64) as u32;
        cp.th = ((im.y1 - cp.ty0) as u64).div_ceil(cp.tdy as u64) as u32;
        if cp.tw == 0 || cp.th == 0 || cp.tw > 65535 / cp.th {
            return Err("invalid tile count".into());
        }
        let nt = (cp.tw * cp.th) as usize;
        if nt * nb_comp > MAX_TILE_COMPS {
            return Err("too many tiles and components".into());
        }
        cp.tcps = vec![Tcp::default(); nt];
        self.default_tcp.tccps = vec![Tccp::default(); nb_comp];
        for (i, c) in im.comps.iter().enumerate() {
            if c.sgnd == 0 {
                self.default_tcp.tccps[i].dc_level_shift = 1 << (c.prec - 1);
            }
        }
        self.state = ST_MH;
        // opj_image_comp_header_update
        let x0 = cp.tx0.max(im.x0);
        let y0 = cp.ty0.max(im.y0);
        let x1 = cp
            .tx0
            .wrapping_add((cp.tw - 1).wrapping_mul(cp.tdx))
            .saturating_add(cp.tdx)
            .min(im.x1);
        let y1 = cp
            .ty0
            .wrapping_add((cp.th - 1).wrapping_mul(cp.tdy))
            .saturating_add(cp.tdy)
            .min(im.y1);
        for c in im.comps.iter_mut() {
            let cx0 = (x0 as u64).div_ceil(c.dx as u64) as u32;
            let cy0 = (y0 as u64).div_ceil(c.dy as u64) as u32;
            let cx1 = (x1 as u64).div_ceil(c.dx as u64) as u32;
            let cy1 = (y1 as u64).div_ceil(c.dy as u64) as u32;
            c.w = cx1.wrapping_sub(cx0);
            c.h = cy1.wrapping_sub(cy0);
            c.x0 = cx0;
            c.y0 = cy0;
        }
        Ok(())
    }

    /// `opj_j2k_read_SPCod_SPCoc`: returns the number of remaining bytes.
    fn read_spcod(&mut self, compno: usize, d: &[u8]) -> R<usize> {
        if d.len() < 5 {
            return Err("SPCod/SPCoc could not be read".into());
        }
        let tccp = &mut self.tcp_mut().tccps[compno];
        tccp.numresolutions = d[0] as u32 + 1;
        if tccp.numresolutions > 33 {
            return Err("resolution count too large".into());
        }
        tccp.cblkw = d[1] as u32 + 2;
        tccp.cblkh = d[2] as u32 + 2;
        if tccp.cblkw > 10 || tccp.cblkh > 10 || tccp.cblkw + tccp.cblkh > 12 {
            return Err("invalid code block size".into());
        }
        tccp.cblksty = d[3] as u32;
        if tccp.cblksty & 0x80 != 0 {
            return Err("mixed HT code blocks not supported".into());
        }
        tccp.qmfbid = d[4] as u32;
        if tccp.qmfbid > 1 {
            return Err("invalid wavelet transform".into());
        }
        let mut rest = d.len() - 5;
        if tccp.csty & 1 != 0 {
            let n = tccp.numresolutions as usize;
            if rest < n {
                return Err("SPCod/SPCoc could not be read".into());
            }
            for i in 0..n {
                let t = d[5 + i] as u32;
                if i != 0 && (t & 0xf == 0 || t >> 4 == 0) {
                    return Err("invalid region size".into());
                }
                tccp.prcw[i] = t & 0xf;
                tccp.prch[i] = t >> 4;
            }
            rest -= n;
        } else {
            for i in 0..tccp.numresolutions as usize {
                tccp.prcw[i] = 15;
                tccp.prch[i] = 15;
            }
        }
        Ok(rest)
    }

    fn read_cod(&mut self, d: &[u8]) -> R<()> {
        let nc = self.image.comps.len();
        let tcp = self.tcp_mut();
        tcp.cod = true;
        if d.len() < 5 {
            return Err("COD could not be read".into());
        }
        tcp.csty = d[0] as u32;
        if tcp.csty & !0x07 != 0 {
            return Err("unknown Scod".into());
        }
        tcp.prg = d[1] as i32;
        if tcp.prg > 4 {
            tcp.prg = -1;
        }
        tcp.numlayers = be(&d[2..], 2);
        if tcp.numlayers < 1 {
            return Err("invalid layer count".into());
        }
        tcp.num_layers_to_decode = tcp.numlayers;
        tcp.mct = d[4] as u32;
        if tcp.mct > 1 {
            return Err("invalid multi-component transform".into());
        }
        let csty = tcp.csty & 1;
        for t in tcp.tccps.iter_mut().take(nc) {
            t.csty = csty;
        }
        let rest = self.read_spcod(0, &d[5..])?;
        if rest != 0 {
            return Err("COD could not be read".into());
        }
        // opj_j2k_copy_tile_component_parameters
        let tcp = self.tcp_mut();
        let r = tcp.tccps[0].clone();
        for t in tcp.tccps.iter_mut().skip(1) {
            t.numresolutions = r.numresolutions;
            t.cblkw = r.cblkw;
            t.cblkh = r.cblkh;
            t.cblksty = r.cblksty;
            t.qmfbid = r.qmfbid;
            t.prcw[..r.numresolutions as usize]
                .copy_from_slice(&r.prcw[..r.numresolutions as usize]);
            t.prch[..r.numresolutions as usize]
                .copy_from_slice(&r.prch[..r.numresolutions as usize]);
        }
        Ok(())
    }

    fn comp_room(&self) -> usize {
        if self.image.comps.len() <= 256 { 1 } else { 2 }
    }

    fn read_coc(&mut self, d: &[u8]) -> R<()> {
        let room = self.comp_room();
        if d.len() < room + 1 {
            return Err("COC could not be read".into());
        }
        let compno = be(d, room) as usize;
        if compno >= self.image.comps.len() {
            return Err("COC: invalid component number".into());
        }
        self.tcp_mut().tccps[compno].csty = d[room] as u32;
        let rest = self.read_spcod(compno, &d[room + 1..])?;
        if rest != 0 {
            return Err("COC could not be read".into());
        }
        Ok(())
    }

    /// `opj_j2k_read_SQcd_SQcc`: number of remaining bytes (error if negative)
    fn read_sqcd(&mut self, compno: usize, d: &[u8]) -> R<usize> {
        if d.is_empty() {
            return Err("SQcd/SQcc could not be read".into());
        }
        let size = d.len() - 1;
        let tccp = &mut self.tcp_mut().tccps[compno];
        let t = d[0] as u32;
        tccp.qntsty = t & 0x1f;
        tccp.numgbits = t >> 5;
        let num_band = if tccp.qntsty == 1 {
            1
        } else if tccp.qntsty == 0 {
            size
        } else {
            size / 2
        };
        if tccp.qntsty == 0 {
            for b in 0..num_band {
                let v = d[1 + b] as i32;
                if b < 97 {
                    tccp.stepsizes[b] = StepSize {
                        expn: v >> 3,
                        mant: 0,
                    };
                }
            }
            if size < num_band {
                return Err("SQcd could not be read".into());
            }
        } else {
            if size < 2 * num_band {
                return Err("SQcd could not be read".into());
            }
            for b in 0..num_band {
                let v = be(&d[1 + 2 * b..], 2) as i32;
                if b < 97 {
                    tccp.stepsizes[b] = StepSize {
                        expn: v >> 11,
                        mant: v & 0x7ff,
                    };
                }
            }
        }
        let rest = if tccp.qntsty == 0 {
            size - num_band
        } else {
            size - 2 * num_band
        };
        if tccp.qntsty == 1 {
            let s0 = tccp.stepsizes[0];
            for b in 1..97 {
                let e = s0.expn - ((b as i32 - 1) / 3);
                tccp.stepsizes[b] = StepSize {
                    expn: if e > 0 { e } else { 0 },
                    mant: s0.mant,
                };
            }
        }
        Ok(rest)
    }

    fn read_qcd(&mut self, d: &[u8]) -> R<()> {
        if self.read_sqcd(0, d)? != 0 {
            return Err("QCD could not be read".into());
        }
        let tcp = self.tcp_mut();
        let r = tcp.tccps[0].clone();
        for t in tcp.tccps.iter_mut().skip(1) {
            t.qntsty = r.qntsty;
            t.numgbits = r.numgbits;
            t.stepsizes = r.stepsizes;
        }
        Ok(())
    }

    fn read_qcc(&mut self, d: &[u8]) -> R<()> {
        let room = self.comp_room();
        if d.len() < room {
            return Err("QCC could not be read".into());
        }
        let compno = be(d, room) as usize;
        if compno >= self.image.comps.len() {
            return Err("QCC: invalid component number".into());
        }
        if self.read_sqcd(compno, &d[room..])? != 0 {
            return Err("QCC could not be read".into());
        }
        Ok(())
    }

    fn read_rgn(&mut self, d: &[u8]) -> R<()> {
        let room = self.comp_room();
        if d.len() != 2 + room {
            return Err("RGN could not be read".into());
        }
        let compno = be(d, room) as usize;
        if compno >= self.image.comps.len() {
            return Err("RGN: invalid component number".into());
        }
        self.tcp_mut().tccps[compno].roishift = d[room + 1] as i32;
        Ok(())
    }

    fn read_poc(&mut self, d: &[u8]) -> R<()> {
        let nc = self.image.comps.len() as u32;
        let room = self.comp_room();
        let chunk = 5 + 2 * room;
        let cur = d.len() / chunk;
        if cur == 0 || !d.len().is_multiple_of(chunk) {
            return Err("POC could not be read".into());
        }
        let tcp = self.tcp_mut();
        let old = if tcp.poc { tcp.numpocs as usize + 1 } else { 0 };
        let total = cur + old;
        if total >= 32 {
            return Err("too many POC".into());
        }
        tcp.poc = true;
        tcp.pocs.resize(32, Poc::default());
        for i in 0..cur {
            let o = i * chunk;
            let mut p = &d[o..];
            let resno0 = p[0] as u32;
            p = &p[1..];
            let compno0 = be(p, room);
            p = &p[room..];
            let layno1 = be(p, 2).min(tcp.numlayers);
            p = &p[2..];
            let resno1 = p[0] as u32;
            p = &p[1..];
            let compno1 = be(p, room).min(nc);
            p = &p[room..];
            let prg = p[0] as i32;
            tcp.pocs[old + i] = Poc {
                resno0,
                compno0,
                layno1,
                resno1,
                compno1,
                prg,
            };
        }
        tcp.numpocs = total as u32 - 1;
        Ok(())
    }

    fn read_cbd(&mut self, d: &[u8]) -> R<()> {
        let nc = self.image.comps.len();
        if d.len() != nc + 2 || be(d, 2) as usize != nc {
            return Err("CBD could not be read".into());
        }
        for (i, c) in self.image.comps.iter_mut().enumerate() {
            let t = d[2 + i] as u32;
            c.sgnd = (t >> 7) & 1;
            c.prec = (t & 0x7f) + 1;
            if c.prec > 31 {
                return Err("CBD: precision > 31".into());
            }
        }
        Ok(())
    }

    fn read_ppm(&mut self, d: &[u8]) -> R<()> {
        if d.len() < 2 {
            return Err("PPM could not be read".into());
        }
        self.cp.ppm = true;
        let z = d[0] as usize;
        if self.cp.ppm_markers.len() <= z {
            self.cp.ppm_markers.resize(z + 1, None);
        }
        if self.cp.ppm_markers[z].is_some() {
            return Err("Zppm repeated".into());
        }
        self.cp.ppm_markers[z] = Some(d[1..].to_vec());
        Ok(())
    }

    /// `opj_j2k_merge_ppm`
    fn merge_ppm(&mut self) -> R<()> {
        if !self.cp.ppm {
            return Ok(());
        }
        let mut out = Vec::new();
        let mut remaining = 0usize;
        for m in self.cp.ppm_markers.iter().flatten() {
            let mut data = &m[..];
            if remaining >= data.len() {
                out.extend_from_slice(data);
                remaining -= data.len();
                data = &[];
            } else {
                out.extend_from_slice(&data[..remaining]);
                data = &data[remaining..];
                remaining = 0;
            }
            while !data.is_empty() {
                if data.len() < 4 {
                    return Err("Nppm could not be read".into());
                }
                let n = be(data, 4) as usize;
                data = &data[4..];
                if data.len() >= n {
                    out.extend_from_slice(&data[..n]);
                    data = &data[n..];
                } else {
                    out.extend_from_slice(data);
                    remaining = n - data.len();
                    data = &[];
                }
            }
        }
        if remaining != 0 {
            return Err("corrupt PPM".into());
        }
        self.cp.ppm_len = out.len() as u32;
        self.cp.ppm_data = Some(out);
        self.cp.ppm_pos = 0;
        self.cp.ppm_markers.clear();
        Ok(())
    }

    fn read_ppt(&mut self, d: &[u8]) -> R<()> {
        if d.len() < 2 {
            return Err("PPT could not be read".into());
        }
        if self.cp.ppm {
            return Err("PPT and PPM together".into());
        }
        let tcp = &mut self.cp.tcps[self.current_tile_number as usize];
        tcp.ppt = true;
        let z = d[0] as usize;
        if tcp.ppt_markers.len() <= z {
            tcp.ppt_markers.resize(z + 1, None);
        }
        if tcp.ppt_markers[z].is_some() {
            return Err("Zppt repeated".into());
        }
        tcp.ppt_markers[z] = Some(d[1..].to_vec());
        Ok(())
    }

    fn merge_ppt(&mut self, tileno: usize) -> R<()> {
        let tcp = &mut self.cp.tcps[tileno];
        if tcp.ppt_data.is_some() {
            return Err("PPT already merged".into());
        }
        if !tcp.ppt {
            return Ok(());
        }
        let out: Vec<u8> = tcp
            .ppt_markers
            .iter()
            .flatten()
            .flat_map(|m| m.iter().copied())
            .collect();
        tcp.ppt_len = out.len() as u32;
        tcp.ppt_data = Some(out);
        tcp.ppt_pos = 0;
        tcp.ppt_markers.clear();
        Ok(())
    }

    // -------------------------------------------------------------------------------------- tile parts

    fn read_sot(&mut self, d: &[u8]) -> R<()> {
        if d.len() != 8 {
            return Err("SOT could not be read".into());
        }
        self.current_tile_number = be(d, 2);
        let tot_len = be(&d[2..], 4);
        let current_part = d[6] as u32;
        let mut num_parts = d[7] as u32;
        let nt = self.cp.tw * self.cp.th;
        if self.current_tile_number >= nt {
            return Err("invalid tile number".into());
        }
        let tcp = &mut self.cp.tcps[self.current_tile_number as usize];
        if tcp.current_tile_part_number + 1 != current_part as i32 {
            return Err("invalid tile-part order".into());
        }
        tcp.current_tile_part_number = current_part as i32;
        if tot_len != 0 && tot_len < 14 && tot_len != 12 {
            return Err("invalid Psot".into());
        }
        if tot_len == 0 {
            self.last_tile_part = true;
        }
        if tcp.nb_tile_parts != 0 && current_part >= tcp.nb_tile_parts {
            self.last_tile_part = true;
            return Err("invalid TPsot".into());
        }
        if num_parts != 0 {
            num_parts += self.nb_tile_parts_correction;
            if tcp.nb_tile_parts != 0 && current_part >= tcp.nb_tile_parts {
                self.last_tile_part = true;
                return Err("invalid TPsot".into());
            }
            if current_part >= num_parts {
                self.last_tile_part = true;
                return Err("invalid TPsot".into());
            }
            tcp.nb_tile_parts = num_parts;
        }
        if tcp.nb_tile_parts != 0 && tcp.nb_tile_parts == current_part + 1 {
            self.can_decode = true;
        }
        self.sot_length = if !self.last_tile_part {
            tot_len.wrapping_sub(12)
        } else {
            0
        };
        self.state = ST_TPH;
        Ok(())
    }

    /// `opj_j2k_read_sod`
    fn read_sod(&mut self, s: &mut Stream) -> R<()> {
        if self.last_tile_part {
            self.sot_length = (s.left() as u32).wrapping_sub(2);
        } else if self.sot_length >= 2 {
            self.sot_length -= 2;
        }
        let tcp = &mut self.cp.tcps[self.current_tile_number as usize];
        let len = self.sot_length as usize;
        if len != 0 {
            if len > s.left() {
                // strict mode
                return Err("tile-part size inconsistent with stream".into());
            }
            let chunk = s.read(len);
            let data = tcp.data.get_or_insert_with(Vec::new);
            data.extend_from_slice(chunk);
            self.state = ST_TPHSOT;
        } else {
            // "PHR" empty tile part: no read (0 bytes is not nonzero) -> state TPHSOT
            tcp.data.get_or_insert_with(Vec::new);
            self.state = ST_TPHSOT;
        }
        Ok(())
    }

    /// `opj_j2k_need_nb_tile_parts_correction`
    fn need_correction(&self, s: &Stream, tile_no: u32) -> R<bool> {
        let mut t = Stream { d: s.d, pos: s.pos };
        loop {
            let Some(m) = t.read_u16() else {
                return Ok(false);
            };
            if m != MS_SOT {
                return Ok(false);
            }
            let size = t.read_u16().ok_or("stream too short")?;
            if size != 10 {
                return Err("inconsistent marker size".into());
            }
            let d = t.read_exact(8).ok_or("stream too short")?;
            let tno = be(d, 2);
            let tot = be(&d[2..], 4);
            let cur = d[6] as u32;
            let num = d[7] as u32;
            if tno == tile_no {
                return Ok(cur == num);
            }
            if tot < 14 {
                return Ok(false);
            }
            let skip = (tot - 12) as usize;
            if t.skip(skip) != skip as i64 {
                return Ok(false);
            }
        }
    }

    /// `opj_j2k_read_tile_header`: tile to decode (None: finished).
    fn read_tile_header(&mut self, s: &mut Stream) -> R<Option<u32>> {
        let nt = self.cp.tw * self.cp.th;
        let mut marker = MS_SOT;
        if self.state == ST_EOC {
            marker = MS_EOC;
        } else if self.state != ST_TPHSOT {
            return Err("expected SOT".into());
        }
        while !self.can_decode && marker != MS_EOC {
            while marker != MS_SOD {
                if s.left() == 0 {
                    self.state = ST_NEOC;
                    break;
                }
                let size = s.read_u16().ok_or("stream too short")?;
                if size < 2 {
                    return Err("inconsistent marker size".into());
                }
                if marker == 0x8080 && s.left() == 0 {
                    self.state = ST_NEOC;
                    break;
                }
                if self.state & ST_TPH != 0 && self.sot_length != 0 {
                    if self.sot_length < size + 2 {
                        return Err("Sot size smaller than marker size".into());
                    }
                    self.sot_length -= size + 2;
                }
                let msize = size as usize - 2;
                let st = marker_states(marker).unwrap_or(UNK_STATES);
                if self.state & st == 0 {
                    return Err("marker not at expected position".into());
                }
                if msize > s.left() {
                    return Err("marker size inconsistent with stream".into());
                }
                let data = s.read_exact(msize).ok_or("stream too short")?;
                if marker_states(marker).is_none() || st == 0 {
                    return Err("no marker handler".into());
                }
                self.handle(marker, data)?;
                marker = s.read_u16().ok_or("stream too short")?;
            }
            if s.left() == 0 && self.state == ST_NEOC {
                break;
            }
            self.read_sod(s)?;
            if self.can_decode && !self.nb_tile_parts_correction_checked {
                self.nb_tile_parts_correction_checked = true;
                let cur = self.current_tile_number;
                if self.cp.tcps[cur as usize].nb_tile_parts != 1 && self.need_correction(s, cur)? {
                    self.can_decode = false;
                    self.nb_tile_parts_correction = 1;
                    for t in self.cp.tcps.iter_mut() {
                        if t.nb_tile_parts != 0 {
                            t.nb_tile_parts += 1;
                        }
                    }
                }
            }
            if !self.can_decode {
                match s.read_u16() {
                    Some(m) => marker = m,
                    None => {
                        if self.current_tile_number + 1 == nt {
                            let found = self.cp.tcps.iter().position(|t| {
                                t.current_tile_part_number == 0 && t.nb_tile_parts == 0
                            });
                            if let Some(t) = found {
                                self.current_tile_number = t as u32;
                                marker = MS_EOC;
                                self.state = ST_EOC;
                                break;
                            }
                        }
                        return Err("stream too short".into());
                    }
                }
            }
        }
        if marker == MS_EOC && self.state != ST_EOC {
            self.current_tile_number = 0;
            self.state = ST_EOC;
        }
        if !self.can_decode {
            while self.current_tile_number < nt
                && self.cp.tcps[self.current_tile_number as usize]
                    .data
                    .is_none()
            {
                self.current_tile_number += 1;
            }
            if self.current_tile_number == nt {
                return Ok(None);
            }
        }
        self.merge_ppt(self.current_tile_number as usize)?;
        self.state |= ST_DATA;
        Ok(Some(self.current_tile_number))
    }

    /// Stream state update after `opj_j2k_decode_tile`.
    fn after_tile(&mut self, s: &mut Stream) -> R<()> {
        self.can_decode = false;
        self.state &= !ST_DATA;
        if s.left() == 0 && self.state == ST_NEOC {
            return Ok(());
        }
        if self.state != ST_EOC {
            let Some(m) = s.read_u16() else {
                return Err("stream too short".into());
            };
            if m == MS_EOC {
                self.current_tile_number = 0;
                self.state = ST_EOC;
            } else if m != MS_SOT {
                if s.left() == 0 {
                    self.state = ST_NEOC;
                    return Ok(());
                }
                return Err("stream too short, expected SOT".into());
            }
        }
        Ok(())
    }

    fn decode_one(&mut self, tileno: u32) -> R<tcd::Tile> {
        let data = self.cp.tcps[tileno as usize]
            .data
            .take()
            .ok_or("missing tile data")?;
        let mut tile = tcd::init_tile(&self.cp, &mut self.image, tileno)?;
        let mut dec = TileDecoder {
            cp: &mut self.cp,
            image: &mut self.image,
            tileno,
            strict: true,
        };
        dec.decode(&mut tile, &data)?;
        Ok(tile)
    }

    /// `opj_j2k_decode_tiles` + `opj_j2k_update_image_data`: component data into `image.comps[*].data`.
    pub fn decode(&mut self, s: &mut Stream) -> R<()> {
        let total: u64 = self
            .image
            .comps
            .iter()
            .map(|c| c.w as u64 * c.h as u64)
            .sum();
        if total > MAX_IMAGE_SAMPLES {
            return Err("image too large".into());
        }
        let (x0, y0, x1, y1) = (self.image.x0, self.image.y0, self.image.x1, self.image.y1);
        if self.cp.tw == 1
            && self.cp.th == 1
            && self.cp.tx0 == 0
            && self.cp.ty0 == 0
            && x0 == 0
            && y0 == 0
            && x1 == self.cp.tdx
            && y1 == self.cp.tdy
        {
            let t = self
                .read_tile_header(s)?
                .ok_or("tile 1/1 could not be decoded")?;
            let mut tile = self.decode_one(t)?;
            self.after_tile(s)?;
            for i in 0..self.image.comps.len() {
                self.image.comps[i].data = Some(tile.take_data(i));
            }
            return Ok(());
        }
        let nt = self.cp.tw * self.cp.th;
        let mut nr = 0;
        loop {
            let tno = if self.cp.tw == 1 && self.cp.th == 1 && self.cp.tcps[0].data.is_some() {
                self.current_tile_number = 0;
                self.state |= ST_DATA;
                0
            } else {
                match self.read_tile_header(s)? {
                    Some(t) => t,
                    None => break,
                }
            };
            let mut tile = self.decode_one(tno)?;
            self.after_tile(s)?;
            self.update_image_data(&mut tile)?;
            if s.left() == 0 && self.state == ST_NEOC {
                break;
            }
            nr += 1;
            if nr == nt {
                break;
            }
        }
        if self.image.comps.iter().any(|c| c.data.is_none()) {
            return Err("not all components decoded".into());
        }
        Ok(())
    }

    /// `opj_j2k_update_image_data`
    fn update_image_data(&mut self, tile: &mut tcd::Tile) -> R<()> {
        for (i, ic) in self.image.comps.iter_mut().enumerate() {
            let ((rx0, ry0, rx1, ry1), stride, src) = tile.comp_output(i, ic.resno_decoded);
            let wsrc = (rx1 - rx0) as u32;
            let hsrc = (ry1 - ry0) as u32;
            let x0d = ic.x0;
            let y0d = ic.y0;
            let x1d = x0d + ic.w;
            let y1d = y0d + ic.h;
            let (sxd, ox0, wd, ox1);
            if x0d < rx0 as u32 {
                sxd = rx0 as u32 - x0d;
                ox0 = 0i64;
                if x1d >= rx1 as u32 {
                    wd = wsrc;
                    ox1 = 0i64;
                } else {
                    wd = x1d - rx0 as u32;
                    ox1 = (wsrc - wd) as i64;
                }
            } else {
                sxd = 0;
                ox0 = x0d as i64 - rx0 as i64;
                if x1d >= rx1 as u32 {
                    wd = (wsrc as i64 - ox0) as u32;
                    ox1 = 0;
                } else {
                    wd = ic.w;
                    ox1 = rx1 as i64 - x1d as i64;
                }
            }
            let (syd, oy0, hd, oy1);
            if y0d < ry0 as u32 {
                syd = ry0 as u32 - y0d;
                oy0 = 0i64;
                if y1d >= ry1 as u32 {
                    hd = hsrc;
                    oy1 = 0i64;
                } else {
                    hd = y1d - ry0 as u32;
                    oy1 = (hsrc - hd) as i64;
                }
            } else {
                syd = 0;
                oy0 = y0d as i64 - ry0 as i64;
                if y1d >= ry1 as u32 {
                    hd = (hsrc as i64 - oy0) as u32;
                    oy1 = 0;
                } else {
                    hd = ic.h;
                    oy1 = ry1 as i64 - y1d as i64;
                }
            }
            if ox0 < 0 || oy0 < 0 || ox1 < 0 || oy1 < 0 || (wd as i32) < 0 || (hd as i32) < 0 {
                return Err("tile could not be placed in image".into());
            }
            let so = ox0 as usize + oy0 as usize * stride;
            let dw = ic.w as usize;
            let doff = sxd as usize + syd as usize * dw;
            let n = dw * ic.h as usize;
            if ic.data.is_none()
                && so == 0
                && doff == 0
                && stride == dw
                && wd as usize == dw
                && hd == ic.h
                && src.len() >= n
            {
                // the tile covers the whole component with the same row layout: the copy would reproduce its
                // first `n` samples, so the tile's buffer is moved instead (no second full-size buffer)
                let mut d = tile.take_data(i);
                d.truncate(n);
                ic.data = Some(d);
                continue;
            }
            let dst = match &mut ic.data {
                Some(d) => d,
                none => none.insert(super::zero_samples(n)?),
            };
            for j in 0..hd as usize {
                let s0 = so + j * stride;
                let d0 = doff + j * dw;
                if s0 + wd as usize > src.len() || d0 + wd as usize > dst.len() {
                    return Err("tile copy out of bounds".into());
                }
                dst[d0..d0 + wd as usize].copy_from_slice(&src[s0..s0 + wd as usize]);
            }
        }
        Ok(())
    }
}
