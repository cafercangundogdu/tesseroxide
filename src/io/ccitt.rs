// Derived from libtiff 4.7.2 (https://libtiff.gitlab.io/libtiff/),
// libtiff license: libtiff/tif_fax3.c, libtiff/tif_fax3.h, tools/mkg3states.c
//   Copyright (c) 1990-1997 Sam Leffler
//   Copyright (c) 1991-1997 Silicon Graphics, Inc.
//   Copyright (C) 1990, 1995  Frank D. Cringle.
//   Copyright (c) 1991-1997 Sam Leffler
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 4.

//! CCITT fax decoder: port of libtiff 4.7.2 `tif_fax3.c` / `tif_fax3.h` (Frank Cringle's table-driven
//! viewfax decoder): modified Huffman (TIFF compression 2 / 32771, `Fax3DecodeRLE`), Group 3 1D/2D
//! (`Fax3Decode1D` / `Fax3Decode2D`, EOL synchronisation and the "retry without EOL" fallback) and Group 4
//! (`Fax4Decode`). The state tables are generated exactly like libtiff's `mkg3states` (`tif_fax3sm.c`).
//!
//! Leptonica reads 1 bpp TIFF with `TIFFReadScanline`, so libtiff calls the decoder once per row; the
//! per-call semantics are kept: [`Fax::row`] decodes one row and returns `false` exactly where libtiff
//! returns -1 (premature EOF, run buffer overflow, an EOFB/EOL in G4, the per-strip "reached" counters of
//! `CheckReachedCounters`). A bad code word only ends the row (the rest is white, `CLEANUP_RUNS`) like
//! libtiff. The run array is emulated memory-exactly (`_TIFFFax3fillruns` clips runs in place and stale
//! entries can be read back through the reference line on corrupt data).
//!
//! The output is one `u32` per pixel (the Leptonica 1 bpp convention: black = 1), written run by run.

/// Encoding type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    /// TIFF 2 (byte-aligned rows, `FAXMODE_BYTEALIGN`) or 32771 (16-bit aligned, `FAXMODE_WORDALIGN`), no EOL
    Rle { word_align: bool },
    /// TIFF 3: `two_d` = T4Options bit 0
    G3 { two_d: bool },
    /// TIFF 4
    G4,
}

// finite state machine codes (tif_fax3.h)
const S_NULL: u32 = 0;
const S_PASS: u32 = 1;
const S_HORIZ: u32 = 2;
const S_V0: u32 = 3;
const S_VR: u32 = 4;
const S_VL: u32 = 5;
const S_EXT: u32 = 6;
const S_TERMW: u32 = 7;
const S_TERMB: u32 = 8;
const S_MAKEUPW: u32 = 9;
const S_MAKEUPB: u32 = 10;
const S_MAKEUP: u32 = 11;
const S_EOL: u32 = 12;

/// `EOF_REACHED_COUNT_THRESHOLD`
const REACHED_LIMIT: i32 = 8192;

/// State tables: `TIFFFaxMainTable` (128), `TIFFFaxWhiteTable` (4096), `TIFFFaxBlackTable` (8192), one
/// `u32` per entry: state | width << 4 | param << 8.
struct Tables {
    main: Box<[u32]>,
    white: Box<[u32]>,
    black: Box<[u32]>,
}

/// `mkg3states.c` prototypes: (code: right justified, lsb-first, zero filled; val: run << 4 | width).
mod proto {
    pub const PASS: &[(u16, u16)] = &[(0x0008, 4)];
    pub const HORIZ: &[(u16, u16)] = &[(0x0004, 3)];
    pub const V0: &[(u16, u16)] = &[(0x0001, 1)];
    pub const VR: &[(u16, u16)] = &[
        (0x0006, (1 << 4) + 3),
        (0x0030, (2 << 4) + 6),
        (0x0060, (3 << 4) + 7),
    ];
    pub const VL: &[(u16, u16)] = &[
        (0x0002, (1 << 4) + 3),
        (0x0010, (2 << 4) + 6),
        (0x0020, (3 << 4) + 7),
    ];
    pub const EXT: &[(u16, u16)] = &[(0x0040, 7)];
    pub const EOLV: &[(u16, u16)] = &[(0x0000, 7)];
    pub const MAKEUPW: &[(u16, u16)] = &[
        (0x001b, 1029),
        (0x0009, 2053),
        (0x003a, 3078),
        (0x0076, 4103),
        (0x006c, 5128),
        (0x00ec, 6152),
        (0x0026, 7176),
        (0x00a6, 8200),
        (0x0016, 9224),
        (0x00e6, 10248),
        (0x0066, 11273),
        (0x0166, 12297),
        (0x0096, 13321),
        (0x0196, 14345),
        (0x0056, 15369),
        (0x0156, 16393),
        (0x00d6, 17417),
        (0x01d6, 18441),
        (0x0036, 19465),
        (0x0136, 20489),
        (0x00b6, 21513),
        (0x01b6, 22537),
        (0x0032, 23561),
        (0x0132, 24585),
        (0x00b2, 25609),
        (0x0006, 26630),
        (0x01b2, 27657),
    ];
    pub const MAKEUPB: &[(u16, u16)] = &[
        (0x03c0, 1034),
        (0x0130, 2060),
        (0x0930, 3084),
        (0x0da0, 4108),
        (0x0cc0, 5132),
        (0x02c0, 6156),
        (0x0ac0, 7180),
        (0x06c0, 8205),
        (0x16c0, 9229),
        (0x0a40, 10253),
        (0x1a40, 11277),
        (0x0640, 12301),
        (0x1640, 13325),
        (0x09c0, 14349),
        (0x19c0, 15373),
        (0x05c0, 16397),
        (0x15c0, 17421),
        (0x0dc0, 18445),
        (0x1dc0, 19469),
        (0x0940, 20493),
        (0x1940, 21517),
        (0x0540, 22541),
        (0x1540, 23565),
        (0x0b40, 24589),
        (0x1b40, 25613),
        (0x04c0, 26637),
        (0x14c0, 27661),
    ];
    pub const MAKEUP: &[(u16, u16)] = &[
        (0x0080, 28683),
        (0x0180, 29707),
        (0x0580, 30731),
        (0x0480, 31756),
        (0x0c80, 32780),
        (0x0280, 33804),
        (0x0a80, 34828),
        (0x0680, 35852),
        (0x0e80, 36876),
        (0x0380, 37900),
        (0x0b80, 38924),
        (0x0780, 39948),
        (0x0f80, 40972),
    ];
    pub const TERMW: &[(u16, u16)] = &[
        (0x00ac, 8),
        (0x0038, 22),
        (0x000e, 36),
        (0x0001, 52),
        (0x000d, 68),
        (0x0003, 84),
        (0x0007, 100),
        (0x000f, 116),
        (0x0019, 133),
        (0x0005, 149),
        (0x001c, 165),
        (0x0002, 181),
        (0x0004, 198),
        (0x0030, 214),
        (0x000b, 230),
        (0x002b, 246),
        (0x0015, 262),
        (0x0035, 278),
        (0x0072, 295),
        (0x0018, 311),
        (0x0008, 327),
        (0x0074, 343),
        (0x0060, 359),
        (0x0010, 375),
        (0x000a, 391),
        (0x006a, 407),
        (0x0064, 423),
        (0x0012, 439),
        (0x000c, 455),
        (0x0040, 472),
        (0x00c0, 488),
        (0x0058, 504),
        (0x00d8, 520),
        (0x0048, 536),
        (0x00c8, 552),
        (0x0028, 568),
        (0x00a8, 584),
        (0x0068, 600),
        (0x00e8, 616),
        (0x0014, 632),
        (0x0094, 648),
        (0x0054, 664),
        (0x00d4, 680),
        (0x0034, 696),
        (0x00b4, 712),
        (0x0020, 728),
        (0x00a0, 744),
        (0x0050, 760),
        (0x00d0, 776),
        (0x004a, 792),
        (0x00ca, 808),
        (0x002a, 824),
        (0x00aa, 840),
        (0x0024, 856),
        (0x00a4, 872),
        (0x001a, 888),
        (0x009a, 904),
        (0x005a, 920),
        (0x00da, 936),
        (0x0052, 952),
        (0x00d2, 968),
        (0x004c, 984),
        (0x00cc, 1000),
        (0x002c, 1016),
    ];
    pub const TERMB: &[(u16, u16)] = &[
        (0x03b0, 10),
        (0x0002, 19),
        (0x0003, 34),
        (0x0001, 50),
        (0x0006, 67),
        (0x000c, 84),
        (0x0004, 100),
        (0x0018, 117),
        (0x0028, 134),
        (0x0008, 150),
        (0x0010, 167),
        (0x0050, 183),
        (0x0070, 199),
        (0x0020, 216),
        (0x00e0, 232),
        (0x0030, 249),
        (0x03a0, 266),
        (0x0060, 282),
        (0x0040, 298),
        (0x0730, 315),
        (0x00b0, 331),
        (0x01b0, 347),
        (0x0760, 363),
        (0x00a0, 379),
        (0x0740, 395),
        (0x00c0, 411),
        (0x0530, 428),
        (0x0d30, 444),
        (0x0330, 460),
        (0x0b30, 476),
        (0x0160, 492),
        (0x0960, 508),
        (0x0560, 524),
        (0x0d60, 540),
        (0x04b0, 556),
        (0x0cb0, 572),
        (0x02b0, 588),
        (0x0ab0, 604),
        (0x06b0, 620),
        (0x0eb0, 636),
        (0x0360, 652),
        (0x0b60, 668),
        (0x05b0, 684),
        (0x0db0, 700),
        (0x02a0, 716),
        (0x0aa0, 732),
        (0x06a0, 748),
        (0x0ea0, 764),
        (0x0260, 780),
        (0x0a60, 796),
        (0x04a0, 812),
        (0x0ca0, 828),
        (0x0240, 844),
        (0x0ec0, 860),
        (0x01c0, 876),
        (0x0e40, 892),
        (0x0140, 908),
        (0x01a0, 924),
        (0x09a0, 940),
        (0x0d40, 956),
        (0x0340, 972),
        (0x05a0, 988),
        (0x0660, 1004),
        (0x0e60, 1020),
    ];
    pub const EOLH: &[(u16, u16)] = &[(0x0000, 11)];
}

/// `FillTable`: every entry whose low `width` bits are the code gets (state, width, run).
fn fill_table(t: &mut [u32], size: u32, p: &[(u16, u16)], state: u32) {
    let limit = 1usize << size;
    for &(code, val) in p {
        let width = (val & 15) as u32;
        let param = (val >> 4) as u32;
        let mut c = code as usize;
        while c < limit {
            t[c] = state | width << 4 | param << 8;
            c += 1 << width;
        }
    }
}

fn tables() -> &'static Tables {
    static T: std::sync::OnceLock<Tables> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        use proto::*;
        let mut main = vec![0u32; 128];
        let mut white = vec![0u32; 4096];
        let mut black = vec![0u32; 8192];
        fill_table(&mut main, 7, PASS, S_PASS);
        fill_table(&mut main, 7, HORIZ, S_HORIZ);
        fill_table(&mut main, 7, V0, S_V0);
        fill_table(&mut main, 7, VR, S_VR);
        fill_table(&mut main, 7, VL, S_VL);
        fill_table(&mut main, 7, EXT, S_EXT);
        fill_table(&mut main, 7, EOLV, S_EOL);
        fill_table(&mut white, 12, MAKEUPW, S_MAKEUPW);
        fill_table(&mut white, 12, MAKEUP, S_MAKEUP);
        fill_table(&mut white, 12, TERMW, S_TERMW);
        fill_table(&mut white, 12, EOLH, S_EOL);
        fill_table(&mut black, 13, MAKEUPB, S_MAKEUPB);
        fill_table(&mut black, 13, MAKEUP, S_MAKEUP);
        fill_table(&mut black, 13, TERMB, S_TERMB);
        fill_table(&mut black, 13, EOLH, S_EOL);
        Tables {
            main: main.into(),
            white: white.into(),
            black: black.into(),
        }
    })
}

#[inline(always)]
fn st(e: u32) -> u32 {
    e & 15
}
#[inline(always)]
fn width(e: u32) -> i32 {
    ((e >> 4) & 15) as i32
}
#[inline(always)]
fn param(e: u32) -> u32 {
    e >> 8
}

/// libtiff returns -1 from the decoder (the row cannot be read; Leptonica gives up on the page).
struct Fail;

/// `SYNC_EOL` outcome.
enum Sync {
    Ok,
    Eof,
    NoEol,
}

/// Fax decoder state of one page (`Fax3CodecState`); [`Fax::start_strip`] = `Fax3PreDecode`.
pub(super) struct Fax<'a> {
    mode: Mode,
    // --- bit input (`BitAcc`, `BitsAvail`, `cp`, `ep`; lsb-first, bytes reversed unless FillOrder = 2)
    d: &'a [u8],
    cp: usize,
    rev: bool,
    acc: u32,
    avail: i32,
    /// file offset of the strip (`isAligned(cp, uint16_t)` of RLEW on the memory-mapped file)
    base: usize,
    eolcnt: i32,
    // --- `FAXMODE_NOEOL` (set for the rest of the page by the "retry without EOL" fallback)
    noeol: bool,
    // --- run arrays: `runs` (2 * nruns entries, zeroed once per page), `curruns` / `refruns` offsets
    runs: Vec<u32>,
    nruns: usize,
    cur: usize,
    refr: usize,
    lastx: i32,
    line: u32,
    eof_cnt: i32,
    eol_cnt: i32,
    unexp_cnt: i32,
    // --- per-row decoding state (`a0`, `RunLength`, `pa`, `thisrun`, `b1`, `pb`)
    a0: i32,
    run_length: i32,
    pa: usize,
    thisrun: usize,
    b1: i32,
    pb: usize,
    /// output values of a white and a black run
    vals: [u32; 2],
}

impl<'a> Fax<'a> {
    /// `Fax3SetupState` for a row of `w` pixels; `vals` = output value of white / black pixels.
    pub(super) fn new(w: usize, mode: Mode, rev: bool, vals: [u32; 2]) -> Fax<'a> {
        let needs_ref = matches!(mode, Mode::G4 | Mode::G3 { two_d: true });
        let mut nruns = (w + 1).div_ceil(32) * 32;
        if needs_ref {
            nruns *= 2;
        }
        Fax {
            mode,
            d: &[],
            cp: 0,
            rev,
            acc: 0,
            avail: 0,
            base: 0,
            eolcnt: 0,
            noeol: matches!(mode, Mode::Rle { .. }),
            runs: vec![0; 2 * nruns],
            nruns,
            cur: 0,
            refr: if needs_ref { nruns } else { usize::MAX },
            lastx: w as i32,
            line: 0,
            eof_cnt: 0,
            eol_cnt: 0,
            unexp_cnt: 0,
            a0: 0,
            run_length: 0,
            pa: 0,
            thisrun: 0,
            b1: 0,
            pb: 0,
            vals,
        }
    }

    /// `Fax3PreDecode`: a new strip (`data` = its raw bytes at file offset `base`).
    pub(super) fn start_strip(&mut self, data: &'a [u8], base: usize) {
        self.d = data;
        self.cp = 0;
        self.base = base;
        self.acc = 0;
        self.avail = 0;
        self.eolcnt = 0;
        self.eof_cnt = 0;
        self.eol_cnt = 0;
        self.unexp_cnt = 0;
        self.cur = 0;
        if self.refr != usize::MAX {
            self.refr = self.nruns;
            self.runs[self.refr] = self.lastx as u32;
            self.runs[self.refr + 1] = 0;
        }
        self.line = 0;
    }

    /// Decodes one row into `out` (`w` pixels packed MSB first, all 0 on entry). `false`: libtiff's decoder returns -1
    /// for this row.
    pub(super) fn row(&mut self, out: &mut [u8]) -> bool {
        if self.eof_cnt >= REACHED_LIMIT
            || self.eol_cnt >= REACHED_LIMIT
            || self.unexp_cnt >= REACHED_LIMIT
        {
            return false; // CheckReachedCounters
        }
        let r = match self.mode {
            Mode::Rle { word_align } => self.row_rle(out, word_align),
            Mode::G3 { two_d: false } => self.row_1d(out),
            Mode::G3 { two_d: true } => self.row_2d(out),
            Mode::G4 => self.row_g4(out),
        };
        r.is_ok()
    }

    // ------------------------------------------------------------------ bit input

    #[inline(always)]
    fn byte(&self, i: usize) -> u32 {
        let b = self.d[i];
        (if self.rev { b.reverse_bits() } else { b }) as u32
    }
    /// `NeedBits8`: `false` = `goto eoflab` (no valid bit left)
    #[inline(always)]
    fn need8(&mut self, n: i32) -> bool {
        if self.avail < n {
            if self.cp >= self.d.len() {
                if self.avail == 0 {
                    return false;
                }
                self.avail = n; // pad with zeros
            } else {
                self.acc |= self.byte(self.cp) << self.avail;
                self.cp += 1;
                self.avail += 8;
            }
        }
        true
    }
    /// `NeedBits16`
    #[inline(always)]
    fn need16(&mut self, n: i32) -> bool {
        if self.avail < n {
            if self.cp >= self.d.len() {
                if self.avail == 0 {
                    return false;
                }
                self.avail = n;
            } else {
                self.acc |= self.byte(self.cp) << self.avail;
                self.cp += 1;
                self.avail += 8;
                if self.avail < n {
                    if self.cp >= self.d.len() {
                        self.avail = n;
                    } else {
                        self.acc |= self.byte(self.cp) << self.avail;
                        self.cp += 1;
                        self.avail += 8;
                    }
                }
            }
        }
        true
    }
    #[inline(always)]
    fn get(&self, n: i32) -> u32 {
        self.acc & ((1u32 << n) - 1)
    }
    #[inline(always)]
    fn clr(&mut self, n: i32) {
        self.avail -= n;
        self.acc >>= n;
    }
    /// `LOOKUP8` / `LOOKUP16`: `None` = EOF
    #[inline(always)]
    fn lookup(&mut self, wid: i32, tab: &[u32], sixteen: bool) -> Option<u32> {
        let ok = if sixteen {
            self.need16(wid)
        } else {
            self.need8(wid)
        };
        if !ok {
            return None;
        }
        let e = tab[self.get(wid) as usize];
        self.clr(width(e));
        Some(e)
    }

    // ------------------------------------------------------------------ run array

    /// `SETVALUE(x)`
    #[inline(always)]
    fn setvalue(&mut self, x: u32) -> Result<(), Fail> {
        if self.pa >= self.thisrun + self.nruns {
            return Err(Fail); // "Buffer overflow at line ..."
        }
        self.runs[self.pa] = (self.run_length as u32).wrapping_add(x);
        self.pa += 1;
        self.a0 = self.a0.wrapping_add(x as i32);
        self.run_length = 0;
        Ok(())
    }

    /// `CLEANUP_RUNS`
    fn cleanup_runs(&mut self) -> Result<(), Fail> {
        if self.run_length != 0 {
            self.setvalue(0)?;
        }
        if self.a0 != self.lastx {
            self.eol_cnt += 1; // badlength
            while self.a0 > self.lastx && self.pa > self.thisrun {
                self.pa -= 1;
                self.a0 = self.a0.wrapping_sub(self.runs[self.pa] as i32);
            }
            if self.a0 < self.lastx {
                if self.a0 < 0 {
                    self.a0 = 0;
                }
                if (self.pa - self.thisrun) & 1 != 0 {
                    self.setvalue(0)?;
                }
                self.setvalue(self.lastx.wrapping_sub(self.a0) as u32)?;
            } else if self.a0 > self.lastx {
                self.setvalue(self.lastx as u32)?;
                self.setvalue(0)?;
            }
        }
        Ok(())
    }

    /// `CHECK_b1`
    #[inline(always)]
    fn check_b1(&mut self) -> Result<(), Fail> {
        if self.pa != self.thisrun {
            while self.b1 <= self.a0 && self.b1 < self.lastx {
                if self.pb + 1 >= self.refr + self.nruns {
                    return Err(Fail);
                }
                self.b1 = self
                    .b1
                    .wrapping_add(self.runs[self.pb].wrapping_add(self.runs[self.pb + 1]) as i32);
                self.pb += 2;
            }
        }
        Ok(())
    }

    /// `_TIFFFax3fillruns` into a packed 1 bpp row (white runs `vals[0]`, black `vals[1]`). Runs that pass
    /// `lastx` are clipped in the run array itself, as in libtiff (the array becomes the reference line).
    fn fill(&mut self, out: &mut [u8]) {
        let mut i = self.thisrun;
        let mut e = self.pa;
        if (e - i) & 1 != 0 {
            self.runs[e] = 0;
            e += 1;
        }
        let lastx = self.lastx as u32;
        let mut x = 0u32;
        while i < e {
            for k in 0..2 {
                let mut run = self.runs[i + k];
                if x.wrapping_add(run) > lastx || run > lastx {
                    run = lastx - x;
                    self.runs[i + k] = run;
                }
                if run != 0 {
                    // `out` is zero on entry: runs of value 0 need no store
                    if self.vals[k] != 0 {
                        set_bits(out, x as usize, run as usize);
                    }
                    x += run;
                }
            }
            i += 2;
        }
        // libtiff asserts x == lastx (it holds: the cleaned runs sum to lastx and any overflow is clipped)
        debug_assert_eq!(x, lastx);
    }

    // ------------------------------------------------------------------ row expanders

    /// One colour run of `EXPAND1D`: `Ok(true)` = terminating code (continue the row), `Ok(false)` = `done1d`
    /// (EOL or bad code), `Err` = EOF/overflow.
    #[inline(always)]
    fn run1d(&mut self, black: bool) -> Result<bool, Fail> {
        let t = tables();
        let (tab, wid, term, makeup) = if black {
            (&t.black[..], 13, S_TERMB, S_MAKEUPB)
        } else {
            (&t.white[..], 12, S_TERMW, S_MAKEUPW)
        };
        loop {
            let Some(e) = self.lookup(wid, tab, true) else {
                return Err(Fail);
            }; // eof1d -> eoflab
            match st(e) {
                S_EOL => {
                    self.eolcnt = 1;
                    return Ok(false);
                }
                s if s == term => {
                    self.setvalue(param(e))?;
                    return Ok(true);
                }
                s if s == makeup || s == S_MAKEUP => {
                    self.a0 = self.a0.wrapping_add(param(e) as i32);
                    self.run_length = self.run_length.wrapping_add(param(e) as i32);
                }
                _ => {
                    self.unexp_cnt += 1; // unexpected("WhiteTable"/"BlackTable")
                    return Ok(false);
                }
            }
        }
    }

    /// `EXPAND1D` (+ `CLEANUP_RUNS` at `done1d`)
    fn expand1d(&mut self) -> Result<(), Fail> {
        loop {
            if !self.run1d(false)? || self.a0 >= self.lastx {
                break;
            }
            if !self.run1d(true)? || self.a0 >= self.lastx {
                break;
            }
            if self.runs[self.pa - 1] == 0 && self.runs[self.pa - 2] == 0 {
                self.pa -= 2;
            }
        }
        self.cleanup_runs()
    }

    /// One colour run of the 2D horizontal mode: `Ok(false)` = bad code (`badWhite2d` / `badBlack2d`).
    #[inline(always)]
    fn run2d(&mut self, black: bool) -> Result<bool, Fail> {
        let t = tables();
        let (tab, wid, term, makeup) = if black {
            (&t.black[..], 13, S_TERMB, S_MAKEUPB)
        } else {
            (&t.white[..], 12, S_TERMW, S_MAKEUPW)
        };
        loop {
            let Some(e) = self.lookup(wid, tab, true) else {
                return Err(Fail);
            }; // eof2d
            match st(e) {
                s if s == term => {
                    self.setvalue(param(e))?;
                    return Ok(true);
                }
                s if s == makeup || s == S_MAKEUP => {
                    self.a0 = (self.a0 as u32).wrapping_add(param(e)) as i32;
                    self.run_length = (self.run_length as u32).wrapping_add(param(e)) as i32;
                }
                _ => return Ok(false),
            }
        }
    }

    /// `EXPAND2D` up to `eol2d` (+ `CLEANUP_RUNS`).
    fn expand2d(&mut self) -> Result<(), Fail> {
        let main = &tables().main[..];
        'eol: {
            while self.a0 < self.lastx {
                if self.pa >= self.thisrun + self.nruns {
                    return Err(Fail);
                }
                let Some(e) = self.lookup(7, main, false) else {
                    return Err(Fail);
                };
                match st(e) {
                    S_PASS => {
                        self.check_b1()?;
                        if self.pb + 1 >= self.refr + self.nruns {
                            return Err(Fail);
                        }
                        self.b1 = self.b1.wrapping_add(self.runs[self.pb] as i32);
                        self.pb += 1;
                        self.run_length = (self.run_length as u32)
                            .wrapping_add(self.b1.wrapping_sub(self.a0) as u32)
                            as i32;
                        self.a0 = self.b1;
                        self.b1 = self.b1.wrapping_add(self.runs[self.pb] as i32);
                        self.pb += 1;
                    }
                    S_HORIZ => {
                        let black_first = (self.pa - self.thisrun) & 1 != 0;
                        if !self.run2d(black_first)? || !self.run2d(!black_first)? {
                            self.unexp_cnt += 1;
                            break 'eol;
                        }
                        self.check_b1()?;
                    }
                    S_V0 => {
                        self.check_b1()?;
                        self.setvalue(self.b1.wrapping_sub(self.a0) as u32)?;
                        if self.pb >= self.refr + self.nruns {
                            return Err(Fail);
                        }
                        self.b1 = self.b1.wrapping_add(self.runs[self.pb] as i32);
                        self.pb += 1;
                    }
                    S_VR => {
                        self.check_b1()?;
                        self.setvalue(
                            (self.b1.wrapping_sub(self.a0) as u32).wrapping_add(param(e)),
                        )?;
                        if self.pb >= self.refr + self.nruns {
                            return Err(Fail);
                        }
                        self.b1 = self.b1.wrapping_add(self.runs[self.pb] as i32);
                        self.pb += 1;
                    }
                    S_VL => {
                        self.check_b1()?;
                        if self.b1 < (self.a0 as u32).wrapping_add(param(e)) as i32 {
                            self.unexp_cnt += 1;
                            break 'eol;
                        }
                        self.setvalue(
                            (self.b1.wrapping_sub(self.a0) as u32).wrapping_sub(param(e)),
                        )?;
                        self.pb -= 1;
                        self.b1 = self.b1.wrapping_sub(self.runs[self.pb] as i32);
                    }
                    S_EXT => {
                        // uncompressed mode is not supported: "Uncompressed data ..." (no counter)
                        self.runs[self.pa] = self.lastx.wrapping_sub(self.a0) as u32;
                        self.pa += 1;
                        break 'eol;
                    }
                    S_EOL => {
                        self.runs[self.pa] = self.lastx.wrapping_sub(self.a0) as u32;
                        self.pa += 1;
                        if !self.need8(4) {
                            return Err(Fail);
                        }
                        if self.get(4) != 0 {
                            self.unexp_cnt += 1;
                        }
                        self.clr(4);
                        self.eolcnt = 1;
                        break 'eol;
                    }
                    _ => {
                        debug_assert_eq!(st(e), S_NULL);
                        self.unexp_cnt += 1; // badMain2d
                        break 'eol;
                    }
                }
            }
            if self.run_length != 0 {
                if self.run_length.wrapping_add(self.a0) < self.lastx {
                    // expect a final V0
                    if !self.need8(1) {
                        return Err(Fail);
                    }
                    if self.get(1) == 0 {
                        self.unexp_cnt += 1; // badMain2d
                        break 'eol;
                    }
                    self.clr(1);
                }
                self.setvalue(0)?;
            }
        }
        self.cleanup_runs()
    }

    /// `SYNC_EOL`
    fn sync_eol(&mut self) -> Sync {
        if self.noeol {
            return Sync::Ok;
        }
        if self.eolcnt == 0 {
            loop {
                if !self.need16(11) {
                    return Sync::Eof;
                }
                if self.get(11) == 0 {
                    break; // EOL found
                }
                self.clr(1);
            }
        }
        // move after the EOL or detect a missing EOL
        loop {
            if !self.need8(8) {
                return Sync::NoEol;
            }
            if self.get(8) != 0 {
                break;
            }
            self.clr(8);
        }
        while self.get(1) == 0 {
            self.clr(1);
        }
        self.clr(1);
        self.eolcnt = 0;
        Sync::Ok
    }

    fn row_start(&mut self) {
        self.a0 = 0;
        self.run_length = 0;
        self.thisrun = self.cur;
        self.pa = self.thisrun;
    }

    /// `Fax3Decode1D` (one row)
    fn row_1d(&mut self, out: &mut [u8]) -> Result<(), Fail> {
        let saved = (self.acc, self.avail, self.cp, self.eolcnt);
        loop {
            self.row_start();
            match self.sync_eol() {
                Sync::Ok => {}
                Sync::Eof => return Err(Fail),
                Sync::NoEol => {
                    // tryG3WithoutEOL: FAXMODE_NOEOL from now on, the row is decoded again from the call's start
                    self.noeol = true;
                    (self.acc, self.avail, self.cp, self.eolcnt) = saved;
                    continue;
                }
            }
            self.expand1d()?;
            self.fill(out);
            self.line += 1;
            return Ok(());
        }
    }

    /// `Fax3Decode2D` (one row)
    fn row_2d(&mut self, out: &mut [u8]) -> Result<(), Fail> {
        let saved = (self.acc, self.avail, self.cp, self.eolcnt);
        loop {
            self.row_start();
            match self.sync_eol() {
                Sync::Ok => {}
                Sync::Eof => return Err(Fail),
                Sync::NoEol => {
                    self.noeol = true;
                    (self.acc, self.avail, self.cp, self.eolcnt) = saved;
                    continue;
                }
            }
            if !self.need8(1) {
                return Err(Fail);
            }
            let is1d = self.get(1) != 0; // 1D/2D-encoding tag bit
            self.clr(1);
            self.pb = self.refr;
            self.b1 = self.runs[self.pb] as i32;
            self.pb += 1;
            if is1d {
                self.expand1d()?;
            } else {
                self.expand2d()?;
            }
            self.fill(out);
            if self.pa < self.thisrun + self.nruns {
                self.setvalue(0)?; // imaginary change for reference
            }
            std::mem::swap(&mut self.cur, &mut self.refr);
            self.line += 1;
            return Ok(());
        }
    }

    /// `Fax4Decode` (one row; an EOFB/EOL in the row returns -1 since no row was completed in this call)
    fn row_g4(&mut self, out: &mut [u8]) -> Result<(), Fail> {
        self.row_start();
        self.pb = self.refr;
        self.b1 = self.runs[self.pb] as i32;
        self.pb += 1;
        self.expand2d()?;
        if self.eolcnt != 0 {
            return Err(Fail);
        }
        self.fill(out);
        self.setvalue(0)?; // imaginary change for reference
        std::mem::swap(&mut self.cur, &mut self.refr);
        self.line += 1;
        Ok(())
    }

    /// `Fax3DecodeRLE` (one row)
    fn row_rle(&mut self, out: &mut [u8], word_align: bool) -> Result<(), Fail> {
        self.row_start();
        self.expand1d()?;
        self.fill(out);
        if word_align {
            let n = self.avail - (self.avail & !15);
            self.clr(n);
            if self.avail == 0 && (self.base + self.cp) & 1 != 0 {
                self.cp += 1;
            }
        } else {
            let n = self.avail - (self.avail & !7);
            self.clr(n);
        }
        self.line += 1;
        Ok(())
    }
}

/// Sets bits `[x, x + n)` of a packed MSB-first row to 1.
#[inline]
fn set_bits(row: &mut [u8], x: usize, n: usize) {
    let (mut x, end) = (x, x + n);
    if x % 8 != 0 {
        // head: bits x..min(end, next byte boundary) of byte x / 8
        let stop = end.min((x / 8 + 1) * 8);
        let (a, b) = (x % 8, stop - x / 8 * 8);
        row[x / 8] |= (0xffu8 >> a) & !(0xffu8.checked_shr(b as u32).unwrap_or(0));
        x = stop;
    }
    if x >= end {
        return;
    }
    let full = (end - x) / 8;
    row[x / 8..x / 8 + full].fill(0xff);
    x += full * 8;
    if x < end {
        row[x / 8] |= !(0xffu8 >> (end - x));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fnv(t: &[u32]) -> u64 {
        t.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &v| {
            (h ^ v as u64).wrapping_mul(0x100_0000_01b3)
        })
    }

    /// The generated tables are identical to libtiff's `tif_fax3sm.c` (parsed if the reference sources are
    /// present; the FNV digests below are of those tables).
    #[test]
    fn tables_match_libtiff() {
        let t = tables();
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .map(|a| a.join(".references/libtiff/libtiff/tif_fax3sm.c"))
            .find(|p| p.is_file());
        if let Some(p) = src {
            let c = std::fs::read_to_string(p).unwrap();
            for (name, mine) in [
                ("TIFFFaxMainTable", &t.main),
                ("TIFFFaxWhiteTable", &t.white),
                ("TIFFFaxBlackTable", &t.black),
            ] {
                let s = &c[c.find(&format!("{name}[")).unwrap()..];
                let body = &s[s.find('{').unwrap()..s.find("};").unwrap()];
                let nums: Vec<u32> = body
                    .split(|ch: char| !ch.is_ascii_digit())
                    .filter(|x| !x.is_empty())
                    .map(|x| x.parse().unwrap())
                    .collect();
                let packed: Vec<u32> = nums
                    .chunks_exact(3)
                    .map(|v| v[0] | v[1] << 4 | v[2] << 8)
                    .collect();
                assert_eq!(&packed[..], &mine[..], "{name}");
            }
        } else {
            eprintln!("tif_fax3sm.c not found, only the digests are checked");
        }
        assert_eq!(
            (t.main.len(), t.white.len(), t.black.len()),
            (128, 4096, 8192)
        );
        assert_eq!(
            [fnv(&t.main), fnv(&t.white), fnv(&t.black)],
            [
                13440237703922964718,
                15649653439490561093,
                4662244425612871461
            ]
        );
    }

    /// Valid G4 streams (our encoder, `render::g4`): identical to the previous decoder (`ccitt_ref`).
    #[test]
    fn g4_matches_previous_decoder() {
        let mut st = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = move |n: u64| {
            st ^= st << 13;
            st ^= st >> 7;
            st ^= st << 17;
            st % n
        };
        for case in 0..200 {
            let (w, h) = (1 + rnd(300) as usize, 1 + rnd(40) as usize);
            let mut img = crate::io::Image::new(w, h, 1);
            let dens = rnd(100);
            for y in 0..h {
                for x in 0..w {
                    // runs with some vertical coherence
                    let v = if rnd(100) < dens / 4 {
                        rnd(2)
                    } else if y > 0 {
                        img.get(x, y - 1) as u64
                    } else {
                        (x / (1 + case % 17)) as u64 & 1
                    };
                    img.set(x, y, v as u32);
                }
            }
            let enc = crate::render::g4::encode(&img);
            let old =
                crate::io::ccitt_ref::decode(&enc, w, h, crate::io::ccitt_ref::Mode::G4).unwrap();
            let mut fax = Fax::new(w, Mode::G4, true, [0, 1]);
            fax.start_strip(&enc, 0);
            let bpl = w.div_ceil(8);
            let mut row = vec![0u8; bpl];
            for y in 0..h {
                row.fill(0);
                assert!(fax.row(&mut row), "case {case} row {y}");
                // the reference decoder may leave bits past `w` in the last byte: compare pixels
                for x in 0..w {
                    let o = (old[y * bpl + x / 8] >> (7 - x % 8)) & 1;
                    let r = (row[x / 8] >> (7 - x % 8)) & 1;
                    assert_eq!(r, o, "case {case} ({x},{y})");
                    assert_eq!(r as u32, img.get(x, y), "case {case} ({x},{y}) vs source");
                }
                if w % 8 != 0 {
                    assert_eq!(
                        row[bpl - 1] & (0xff >> (w % 8)),
                        0,
                        "case {case} row {y}: padding"
                    );
                }
            }
        }
    }
}
