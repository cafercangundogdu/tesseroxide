// Derived from OpenJPEG 2.5.4 (https://github.com/uclouvain/openjpeg),
// BSD-2-Clause: src/lib/openjp2/jp2.c
//   Copyright (c) 2002-2014, Universite catholique de Louvain (UCL), Belgium
//   Copyright (c) 2002-2014, Professor Benoit Macq
//   Copyright (c) 2001-2003, David Janssens
//   Copyright (c) 2002-2003, Yannick Verschueren
//   Copyright (c) 2003-2007, Francois-Olivier Devaux
//   Copyright (c) 2003-2014, Antonin Descampe
//   Copyright (c) 2005, Herve Drolon, FreeImage Team
//   Copyright (c) 2010-2011, Kaori Hagihara
//   Copyright (c) 2008, 2011-2012, Centre National d'Etudes Spatiales (CNES), FR
//   Copyright (c) 2012, CS Systemes d'Information, France
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 6.

//! JP2 file format boxes (OpenJPEG 2.5.4 `jp2.c` decoder path): signature, `ftyp`, `jp2h` (`ihdr`, `colr`,
//! `bpcc`, `pclr`, `cmap`, `cdef`) and the codestream box; post-decode palette (`pclr`/`cmap`) and channel definition
//! (`cdef`) application. Color space / ICC conversion is not done in the library (nor by Leptonica).
use super::j2k::{R, Stream};
use super::tcd::ImageComp;

const JP2_JP: u32 = 0x6a50_2020;
const JP2_FTYP: u32 = 0x6674_7970;
const JP2_JP2H: u32 = 0x6a70_3268;
const JP2_JP2C: u32 = 0x6a70_3263;
const JP2_IHDR: u32 = 0x6968_6472;
const JP2_COLR: u32 = 0x636f_6c72;
const JP2_BPCC: u32 = 0x6270_6363;
const JP2_PCLR: u32 = 0x7063_6c72;
const JP2_CMAP: u32 = 0x636d_6170;
const JP2_CDEF: u32 = 0x6364_6566;

const ST_SIGNATURE: u32 = 0x1;
const ST_FILE_TYPE: u32 = 0x2;
const ST_HEADER: u32 = 0x4;
const ST_CODESTREAM: u32 = 0x10;

fn be(d: &[u8], n: usize) -> u32 {
    d[..n].iter().fold(0u32, |a, &b| (a << 8) | b as u32)
}

struct Pclr {
    entries: Vec<u32>,
    channel_size: Vec<u8>,
    channel_sign: Vec<u8>,
    nr_entries: u16,
    nr_channels: u8,
    /// (cmp, mtyp, pcol)
    cmap: Option<Vec<(u16, u8, u8)>>,
}

/// JP2 decoder state (`opj_jp2_t`, the fields used).
#[derive(Default)]
pub(super) struct Jp2 {
    state: u32,
    has_ihdr: bool,
    has_jp2h: bool,
    pub w: u32,
    pub h: u32,
    numcomps: u32,
    comps_read: bool,
    has_colr: bool,
    pclr: Option<Pclr>,
    /// (cn, typ, asoc)
    cdef: Option<Vec<(u16, u16, u16)>>,
}

impl Jp2 {
    /// `opj_jp2_read_header_procedure`: reads up to the jp2c box header.
    pub fn read_header_procedure(&mut self, s: &mut Stream) -> R<()> {
        loop {
            let hdr_start = s.pos;
            let h = s.read(8);
            if h.len() != 8 {
                return Ok(());
            }
            let mut length = be(h, 4) as u64;
            let typ = be(&h[4..], 4);
            let mut nread = 8u64;
            if length == 0 {
                let left = s.left() as u64;
                if left > 0xFFFF_FFFF - 8 {
                    return Err("box larger than 2^32".into());
                }
                length = left + 8;
            } else if length == 1 {
                let x = s.read(8);
                if x.len() != 8 {
                    return Ok(());
                }
                nread = 16;
                if be(x, 4) != 0 {
                    return Err("box larger than 2^32".into());
                }
                length = be(&x[4..], 4) as u64;
            }
            let _ = hdr_start;
            if typ == JP2_JP2C {
                if self.state & ST_HEADER != 0 {
                    self.state |= ST_CODESTREAM;
                    return Ok(());
                }
                return Err("codestream in wrong place".into());
            } else if length == 0 {
                return Err("undefined-length box".into());
            } else if length < nread {
                return Err("invalid box size".into());
            }
            let top = matches!(typ, JP2_JP | JP2_FTYP | JP2_JP2H);
            let img = matches!(
                typ,
                JP2_IHDR | JP2_COLR | JP2_BPCC | JP2_PCLR | JP2_CMAP | JP2_CDEF
            );
            let dsize = (length - nread) as usize;
            if top || img {
                if !top && self.state & ST_HEADER == 0 {
                    if s.skip(dsize) != dsize as i64 {
                        return Err("could not skip box".into());
                    }
                    continue;
                }
                if dsize > s.left() {
                    return Err("invalid box size".into());
                }
                let data = s.read_exact(dsize).ok_or("could not read box")?;
                match typ {
                    JP2_JP => self.read_jp(data)?,
                    JP2_FTYP => self.read_ftyp(data)?,
                    JP2_JP2H => self.read_jp2h(data)?,
                    _ => self.read_img_box(typ, data)?,
                }
            } else {
                if self.state & ST_SIGNATURE == 0 {
                    return Err("first box must be the JP2 signature".into());
                }
                if self.state & ST_FILE_TYPE == 0 {
                    return Err("second box must be ftyp".into());
                }
                if s.skip(dsize) != dsize as i64 {
                    if self.state & ST_CODESTREAM != 0 {
                        return Ok(());
                    }
                    return Err("could not skip box".into());
                }
            }
        }
    }

    /// Checks after `opj_jp2_read_header`.
    pub fn check_header(&self) -> R<()> {
        if !self.has_jp2h {
            return Err("missing jp2h box".into());
        }
        if !self.has_ihdr {
            return Err("missing ihdr box".into());
        }
        Ok(())
    }

    fn read_jp(&mut self, d: &[u8]) -> R<()> {
        if self.state != 0 {
            return Err("signature box must be the first box".into());
        }
        if d.len() != 4 || be(d, 4) != 0x0d0a_870a {
            return Err("bad JP signature".into());
        }
        self.state |= ST_SIGNATURE;
        Ok(())
    }

    fn read_ftyp(&mut self, d: &[u8]) -> R<()> {
        if self.state != ST_SIGNATURE {
            return Err("ftyp must be the second box".into());
        }
        if d.len() < 8 || !(d.len() - 8).is_multiple_of(4) {
            return Err("bad ftyp size".into());
        }
        self.state |= ST_FILE_TYPE;
        Ok(())
    }

    fn read_jp2h(&mut self, mut d: &[u8]) -> R<()> {
        if self.state & ST_FILE_TYPE != ST_FILE_TYPE {
            return Err("jp2h not in expected place".into());
        }
        let mut has_ihdr = false;
        while !d.is_empty() {
            if d.len() < 8 {
                return Err("jp2h: box shorter than 8 bytes".into());
            }
            let mut length = be(d, 4) as usize;
            let typ = be(&d[4..], 4);
            let mut nread = 8usize;
            if length == 1 {
                if d.len() < 16 {
                    return Err("jp2h: XL box too short".into());
                }
                if be(&d[8..], 4) != 0 {
                    return Err("box larger than 2^32".into());
                }
                length = be(&d[12..], 4) as usize;
                nread = 16;
                if length == 0 {
                    return Err("undefined-length box".into());
                }
            } else if length == 0 {
                return Err("undefined-length box".into());
            }
            if length < nread {
                return Err("inconsistent box size".into());
            }
            if length > d.len() {
                return Err("jp2h: inconsistent box size".into());
            }
            let data = &d[nread..length];
            if matches!(
                typ,
                JP2_IHDR | JP2_COLR | JP2_BPCC | JP2_PCLR | JP2_CMAP | JP2_CDEF
            ) {
                self.read_img_box(typ, data)?;
            }
            if typ == JP2_IHDR {
                has_ihdr = true;
            }
            d = &d[length..];
        }
        if !has_ihdr {
            return Err("jp2h: missing ihdr".into());
        }
        self.state |= ST_HEADER;
        self.has_jp2h = true;
        Ok(())
    }

    fn read_img_box(&mut self, typ: u32, d: &[u8]) -> R<()> {
        match typ {
            JP2_IHDR => {
                if self.comps_read {
                    return Ok(());
                }
                if d.len() != 14 {
                    return Err("bad ihdr size".into());
                }
                self.h = be(d, 4);
                self.w = be(&d[4..], 4);
                self.numcomps = be(&d[8..], 2);
                if self.h < 1 || self.w < 1 || self.numcomps < 1 {
                    return Err("bad ihdr values".into());
                }
                if self.numcomps > 16384 {
                    return Err("bad ihdr component count".into());
                }
                self.comps_read = true;
                self.has_ihdr = true;
                Ok(())
            }
            JP2_COLR => {
                if d.len() < 3 {
                    return Err("bad colr size".into());
                }
                if self.has_colr {
                    return Ok(());
                }
                match d[0] {
                    1 => {
                        if d.len() < 7 {
                            return Err("bad colr size".into());
                        }
                        self.has_colr = true;
                    }
                    2 => self.has_colr = true,
                    _ => {}
                }
                Ok(())
            }
            JP2_BPCC => {
                if d.len() != self.numcomps as usize {
                    return Err("bad bpcc size".into());
                }
                Ok(())
            }
            JP2_PCLR => {
                if self.pclr.is_some() || d.len() < 3 {
                    return Err("bad pclr".into());
                }
                let ne = be(d, 2) as u16;
                if ne == 0 || ne > 1024 {
                    return Err("bad pclr entry count".into());
                }
                let npc = d[2];
                if npc == 0 {
                    return Err("pclr column count is 0".into());
                }
                if d.len() < 3 + npc as usize {
                    return Err("pclr too short".into());
                }
                let mut size = Vec::with_capacity(npc as usize);
                let mut sign = Vec::with_capacity(npc as usize);
                for i in 0..npc as usize {
                    let b = d[3 + i];
                    size.push((b & 0x7f) + 1);
                    sign.push((b & 0x80 != 0) as u8);
                }
                // OpenJPEG stores pclr before reading the entries; an error is returned on missing data
                let mut entries = Vec::with_capacity(ne as usize * npc as usize);
                let mut p = 3 + npc as usize;
                for _ in 0..ne {
                    for &sz in size.iter() {
                        let nb = (sz as usize).div_ceil(8).min(4);
                        if d.len() < p + nb {
                            self.pclr = Some(Pclr {
                                entries,
                                channel_size: size,
                                channel_sign: sign,
                                nr_entries: ne,
                                nr_channels: npc,
                                cmap: None,
                            });
                            return Err("pclr too short".into());
                        }
                        entries.push(be(&d[p..], nb));
                        p += nb;
                    }
                }
                self.pclr = Some(Pclr {
                    entries,
                    channel_size: size,
                    channel_sign: sign,
                    nr_entries: ne,
                    nr_channels: npc,
                    cmap: None,
                });
                Ok(())
            }
            JP2_CMAP => {
                let Some(pclr) = self.pclr.as_mut() else {
                    return Err("pclr required before cmap".into());
                };
                if pclr.cmap.is_some() {
                    return Err("only one cmap allowed".into());
                }
                let n = pclr.nr_channels as usize;
                if d.len() < n * 4 {
                    return Err("cmap too short".into());
                }
                pclr.cmap = Some(
                    (0..n)
                        .map(|i| (be(&d[4 * i..], 2) as u16, d[4 * i + 2], d[4 * i + 3]))
                        .collect(),
                );
                Ok(())
            }
            JP2_CDEF => {
                if self.cdef.is_some() {
                    return Err("only one cdef allowed".into());
                }
                if d.len() < 2 {
                    return Err("cdef too short".into());
                }
                let n = be(d, 2) as usize;
                if n == 0 {
                    return Err("cdef empty".into());
                }
                if d.len() < 2 + n * 6 {
                    return Err("cdef too short".into());
                }
                self.cdef = Some(
                    (0..n)
                        .map(|i| {
                            (
                                be(&d[2 + 6 * i..], 2) as u16,
                                be(&d[4 + 6 * i..], 2) as u16,
                                be(&d[6 + 6 * i..], 2) as u16,
                            )
                        })
                        .collect(),
                );
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// `opj_jp2_apply_color_postprocessing`: `opj_jp2_check_color`, `opj_jp2_apply_pclr`, `opj_jp2_apply_cdef`.
    pub fn postprocess(&mut self, comps: &mut Vec<ImageComp>) -> R<()> {
        // check_color
        if let Some(cdef) = &self.cdef {
            let mut nr = comps.len() as u32;
            if let Some(p) = &self.pclr
                && p.cmap.is_some()
            {
                nr = p.nr_channels as u32;
            }
            for &(cn, _, asoc) in cdef {
                if cn as u32 >= nr {
                    return Err("cdef: bad component number".into());
                }
                if asoc == 65535 {
                    continue;
                }
                if asoc > 0 && (asoc - 1) as u32 >= nr {
                    return Err("cdef: bad component number".into());
                }
            }
            while nr > 0 {
                if !cdef.iter().any(|c| c.0 as u32 == nr - 1) {
                    return Err("missing channel definition".into());
                }
                nr -= 1;
            }
        }
        if let Some(p) = self.pclr.as_mut()
            && let Some(cmap) = p.cmap.as_mut()
        {
            let n = p.nr_channels as usize;
            let mut sane = true;
            for c in cmap.iter() {
                if c.0 as usize >= comps.len() {
                    sane = false;
                }
            }
            let mut usage = vec![false; n];
            for (i, c) in cmap.iter().enumerate() {
                let (mtyp, pcol) = (c.1, c.2 as usize);
                if mtyp != 0 && mtyp != 1 {
                    sane = false;
                } else if pcol >= n {
                    sane = false;
                } else if usage[pcol] && mtyp == 1 {
                    sane = false;
                } else if mtyp == 0 && pcol != 0 {
                    sane = false;
                } else if mtyp == 1 && pcol != i {
                    sane = false;
                } else {
                    usage[pcol] = true;
                }
            }
            for (i, c) in cmap.iter().enumerate() {
                if !usage[i] && c.1 != 0 {
                    sane = false;
                }
            }
            if sane && comps.len() == 1 && usage.iter().any(|u| !u) {
                for (i, c) in cmap.iter_mut().enumerate() {
                    c.1 = 1;
                    c.2 = i as u8;
                }
            }
            if !sane {
                return Err("inconsistent cmap".into());
            }
        }
        // pclr
        if let Some(p) = self.pclr.take()
            && let Some(cmap) = &p.cmap
        {
            let n = p.nr_channels as usize;
            for c in cmap {
                if comps[c.0 as usize].data.is_none() {
                    return Err("pclr: no component data".into());
                }
            }
            // every column becomes a component of the full size; a file can list 255 of them
            let total: u64 = cmap
                .iter()
                .map(|c| &comps[c.0 as usize])
                .map(|c| c.w as u64 * c.h as u64)
                .sum();
            if total > 4 * super::j2k::MAX_IMAGE_SAMPLES {
                return Err("pclr: image too large".into());
            }
            let mut newc: Vec<ImageComp> = Vec::with_capacity(n);
            for (i, c) in cmap.iter().enumerate() {
                let old = &comps[c.0 as usize];
                let mut nc = ImageComp { data: None, ..*old };
                nc.prec = p.channel_size[i] as u32;
                nc.sgnd = p.channel_sign[i] as u32;
                let src = old.data.as_ref().unwrap();
                let max = (nc.w as usize * nc.h as usize).min(src.len());
                let top_k = p.nr_entries as i32 - 1;
                let mut dst = super::zero_samples(max)?;
                if c.1 == 0 {
                    dst.copy_from_slice(&src[..max]);
                } else {
                    let pcol = c.2 as usize;
                    for (o, &k) in dst.iter_mut().zip(src) {
                        *o = p
                            .entries
                            .get(k.clamp(0, top_k) as usize * n + pcol)
                            .copied()
                            .unwrap_or(0) as i32;
                    }
                }
                nc.data = Some(dst);
                newc.push(nc);
            }
            *comps = newc;
        }
        // cdef
        if let Some(mut info) = self.cdef.take() {
            let n = info.len();
            for i in 0..n {
                let (cn, typ, asoc) = info[i];
                let cn = cn as usize;
                if cn >= comps.len() {
                    continue;
                }
                if asoc == 0 || asoc == 65535 {
                    continue;
                }
                let acn = (asoc - 1) as usize;
                if acn >= comps.len() {
                    continue;
                }
                if cn != acn && typ == 0 {
                    comps.swap(cn, acn);
                    for item in info.iter_mut().skip(i + 1) {
                        if item.0 as usize == cn {
                            item.0 = acn as u16;
                        } else if item.0 as usize == acn {
                            item.0 = cn as u16;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every palette column becomes a component of the full size: the total is limited before the first allocation.
    #[test]
    fn palette_size_limit() {
        let expand = |side: u32, columns: u8| {
            let mut jp2 = Jp2 {
                comps_read: true,
                pclr: Some(Pclr {
                    entries: vec![7; columns as usize],
                    channel_size: vec![8; columns as usize],
                    channel_sign: vec![0; columns as usize],
                    nr_entries: 1,
                    nr_channels: columns,
                    cmap: Some((0..columns).map(|i| (0, 1, i)).collect()),
                }),
                ..Default::default()
            };
            let index = ImageComp {
                w: side,
                h: side,
                data: Some(vec![0; 4]),
                ..Default::default()
            };
            let mut comps = vec![index];
            jp2.postprocess(&mut comps).map(|()| comps)
        };
        let comps = expand(2, 3).unwrap();
        assert_eq!(comps.len(), 3);
        assert!(comps.iter().all(|c| c.data == Some(vec![7; 4])));
        assert_eq!(expand(1 << 14, 5).unwrap_err(), "pclr: image too large");
    }
}
