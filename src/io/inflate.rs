// Derived from zlib 1.2.12 (https://zlib.net/),
// Zlib: inflate.c, inftrees.c, adler32.c
//   Copyright (C) 1995-2022 Mark Adler
//   Copyright (C) 1995-2011, 2016 Mark Adler
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 5.

//! zlib-stream inflater with zlib 1.2.12 `inflate()` semantics (the zlib Leptonica/libtiff link against), for
//! TIFF Deflate strips (libtiff `ZIPDecode`).
//!
//! The decoder is a port of zlib's `inflate.c` mode machine and `inftrees.c` (`inflate_table`: the same
//! over-subscribed / incomplete code rules, the same error points: header check, method, window size, preset
//! dictionary, block type, stored lengths, code length sets, bit length repeats, missing end-of-block, invalid
//! codes, distance too far back, adler32 check). It runs once over the whole requested output, which gives
//! the same result as libtiff's repeated `inflate(Z_PARTIAL_FLUSH)` calls:
//! - output is written as it is decoded, so a failing stream leaves the same decoded prefix;
//! - once the output is full zlib still processes everything that needs no output (an end-of-block, block
//!   headers and tables, the distance of a match, the adler32 trailer) and stops at the first literal/match
//!   byte or when the input runs out — so e.g. a bad adler32 right after the last byte is still an error.
//!
//! Speed: wider root tables (11/8 bits instead of zlib 9/6; the table contents follow `inflate_table`), a
//! 64-bit bit buffer refilled 8 bytes at a time and 16-byte match copies in the inner loop (libdeflate /
//! zlib-ng style), vectorizable adler32.

/// Outcome of [`inflate_zlib`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    /// `Z_STREAM_END`: the stream ended (trailer checked)
    StreamEnd,
    /// `Z_OK`: stopped because the output is full or the input ran out
    Ok,
    /// `Z_DATA_ERROR` (or `Z_NEED_DICT`: a preset dictionary is never available)
    DataError,
}

// table entry: op | bits << 8 | val << 16 (zlib `code`)
#[inline(always)]
fn e_op(e: u32) -> u32 {
    e & 0xff
}
#[inline(always)]
fn e_bits(e: u32) -> u32 {
    (e >> 8) & 0xff
}
#[inline(always)]
fn e_val(e: u32) -> u32 {
    e >> 16
}
#[inline(always)]
fn ent(op: u32, bits: u32, val: u32) -> u32 {
    op | bits << 8 | val << 16
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CodeType {
    Codes,
    Lens,
    Dists,
}

const MAXBITS: usize = 15;
const LBASE: [u16; 31] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258, 0, 0,
];
const LEXT: [u16; 31] = [
    16, 16, 16, 16, 16, 16, 16, 16, 17, 17, 17, 17, 18, 18, 18, 18, 19, 19, 19, 19, 20, 20, 20, 20,
    21, 21, 21, 21, 16, 199, 202,
];
const DBASE: [u16; 32] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577, 0, 0,
];
const DEXT: [u16; 32] = [
    16, 16, 16, 16, 17, 17, 18, 18, 19, 19, 20, 20, 21, 21, 22, 22, 23, 23, 24, 24, 25, 25, 26, 26,
    27, 27, 28, 28, 29, 29, 64, 64,
];

/// zlib `inflate_table`: builds `table` (root `*bits` bits, sub-tables after it) for `lens`. `Err` = over-subscribed
/// or incomplete set (an incomplete set is allowed only for a single one-bit code of a LENS/DISTS table).
fn inflate_table(
    ty: CodeType,
    lens: &[u16],
    table: &mut Vec<u32>,
    bits: &mut u32,
) -> Result<(), ()> {
    let mut count = [0u16; MAXBITS + 1];
    for &l in lens {
        count[l as usize] += 1;
    }
    let mut root = *bits;
    let mut max = MAXBITS as u32;
    while max >= 1 && count[max as usize] == 0 {
        max -= 1;
    }
    table.clear();
    if root > max {
        root = max;
    }
    if max == 0 {
        // no symbols at all: every lookup is an invalid code of one bit (the error comes when decoding)
        table.push(ent(64, 1, 0));
        table.push(ent(64, 1, 0));
        *bits = 1;
        return Ok(());
    }
    let mut min = 1u32;
    while min < max && count[min as usize] == 0 {
        min += 1;
    }
    if root < min {
        root = min;
    }
    let mut left: i32 = 1;
    for len in 1..=MAXBITS {
        left <<= 1;
        left -= count[len] as i32;
        if left < 0 {
            return Err(()); // over-subscribed
        }
    }
    if left > 0 && (ty == CodeType::Codes || max != 1) {
        return Err(()); // incomplete set
    }
    let mut offs = [0u16; MAXBITS + 1];
    for len in 1..MAXBITS {
        offs[len + 1] = offs[len] + count[len];
    }
    let mut work = [0u16; 320];
    for (sym, &l) in lens.iter().enumerate() {
        if l != 0 {
            work[offs[l as usize] as usize] = sym as u16;
            offs[l as usize] += 1;
        }
    }
    let (base, extra, mtch): (&[u16], &[u16], u32) = match ty {
        CodeType::Codes => (&[], &[], 20),
        CodeType::Lens => (&LBASE, &LEXT, 257),
        CodeType::Dists => (&DBASE, &DEXT, 0),
    };
    let mut huff: u32 = 0;
    let mut sym: usize = 0;
    let mut len = min;
    let mut next: usize = 0; // index of the current table in `table`
    let mut curr = root;
    let mut drop = 0u32;
    let mut low = u32::MAX;
    let mut used = 1usize << root;
    let mask = used as u32 - 1;
    table.resize(used, 0);
    loop {
        let w = work[sym] as u32;
        let here = if w + 1 < mtch {
            ent(0, len - drop, w)
        } else if w >= mtch {
            ent(
                extra[(w - mtch) as usize] as u32,
                len - drop,
                base[(w - mtch) as usize] as u32,
            )
        } else {
            ent(32 + 64, len - drop, 0) // end of block
        };
        let incr = 1u32 << (len - drop);
        let mut fill = 1u32 << curr;
        let next_min = fill;
        loop {
            fill -= incr;
            table[next + ((huff >> drop) + fill) as usize] = here;
            if fill == 0 {
                break;
            }
        }
        // backwards increment the len-bit code huff
        let mut incr = 1u32 << (len - 1);
        while huff & incr != 0 {
            incr >>= 1;
        }
        if incr != 0 {
            huff &= incr - 1;
            huff += incr;
        } else {
            huff = 0;
        }
        sym += 1;
        count[len as usize] -= 1;
        if count[len as usize] == 0 {
            if len == max {
                break;
            }
            len = lens[work[sym] as usize] as u32;
        }
        if len > root && (huff & mask) != low {
            if drop == 0 {
                drop = root;
            }
            next += next_min as usize;
            curr = len - drop;
            let mut left: i32 = 1 << curr;
            while curr + drop < max {
                left -= count[(curr + drop) as usize] as i32;
                if left <= 0 {
                    break;
                }
                curr += 1;
                left <<= 1;
            }
            used += 1 << curr;
            table.resize(used, 0);
            low = huff & mask;
            table[low as usize] = ent(curr, root, next as u32);
        }
    }
    if huff != 0 {
        // incomplete code: the one remaining entry is an invalid code
        table[next + huff as usize] = ent(64, len - drop, 0);
    }
    *bits = root;
    Ok(())
}

/// zlib's fixed-code tables (+ their root bits).
fn fixed_tables() -> &'static (Vec<u32>, u32, Vec<u32>, u32) {
    static T: std::sync::OnceLock<(Vec<u32>, u32, Vec<u32>, u32)> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut lens = [0u16; 288];
        for (i, l) in lens.iter_mut().enumerate() {
            *l = match i {
                0..=143 => 8,
                144..=255 => 9,
                256..=279 => 7,
                _ => 8,
            };
        }
        let (mut lt, mut lb) = (Vec::new(), 10);
        inflate_table(CodeType::Lens, &lens, &mut lt, &mut lb).unwrap();
        let (mut dt, mut db) = (Vec::new(), 5);
        inflate_table(CodeType::Dists, &[5u16; 32], &mut dt, &mut db).unwrap();
        (lt, lb, dt, db)
    })
}

/// adler32 of `d` (zlib `adler32`).
pub(crate) fn adler32(d: &[u8]) -> u32 {
    const BASE: u32 = 65521;
    const NMAX: usize = 5552;
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in d.chunks(NMAX / 16 * 16) {
        let mut blocks = chunk.chunks_exact(16);
        for blk in &mut blocks {
            // b += 16 a + sum((16 - i) * x_i), a += sum(x_i)
            let mut s = 0u32;
            let mut ws = 0u32;
            for (i, &x) in blk.iter().enumerate() {
                s += x as u32;
                ws += (16 - i as u32) * x as u32;
            }
            b += 16 * a + ws;
            a += s;
        }
        for &x in blocks.remainder() {
            a += x as u32;
            b += a;
        }
        a %= BASE;
        b %= BASE;
    }
    b << 16 | a
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Head,
    Type,
    Stored,
    Copy,
    Table,
    LenLens,
    CodeLens,
    Len,
    LenExt,
    Dist,
    DistExt,
    Match,
    Lit,
    Check,
}

/// Inflates the zlib stream `src` into `out` (zlib `inflate` with `windowBits` 15 and adler32 checking, run until
/// it would return). Returns the status and the number of bytes written.
pub(crate) fn inflate_zlib(src: &[u8], out: &mut [u8]) -> (Status, usize) {
    let mut st = State {
        src,
        pos: 0,
        hold: 0,
        bits: 0,
        op: 0,
    };
    let r = st.run(out);
    (r, st.op)
}

struct State<'a> {
    src: &'a [u8],
    pos: usize,
    hold: u64,
    bits: u32,
    op: usize,
}

/// `goto inf_leave` (input exhausted or output full) or BAD
enum Leave {
    Ok,
    Bad,
}

impl State<'_> {
    /// PULLBYTE: `false` = no input left
    #[inline(always)]
    fn pull(&mut self) -> bool {
        if self.pos >= self.src.len() {
            return false;
        }
        self.hold |= (self.src[self.pos] as u64) << self.bits;
        self.pos += 1;
        self.bits += 8;
        true
    }
    #[inline(always)]
    fn need(&mut self, n: u32) -> bool {
        while self.bits < n {
            if !self.pull() {
                return false;
            }
        }
        true
    }
    #[inline(always)]
    fn take(&mut self, n: u32) -> u32 {
        let v = (self.hold & ((1u64 << n) - 1)) as u32;
        self.hold >>= n;
        self.bits -= n;
        v
    }
    #[inline(always)]
    fn peek(&self, n: u32) -> u32 {
        (self.hold & ((1u64 << n) - 1)) as u32
    }
    #[inline(always)]
    fn drop_bits(&mut self, n: u32) {
        self.hold >>= n;
        self.bits -= n;
    }

    /// Decodes one symbol of `table` (root `rb` bits) like zlib's slow path: only the code's own length must be
    /// available. `None` = input exhausted.
    fn decode(&mut self, table: &[u32], rb: u32) -> Option<u32> {
        let mut here;
        loop {
            here = table[self.peek(rb) as usize];
            if e_bits(here) <= self.bits {
                break;
            }
            if !self.pull() {
                return None;
            }
        }
        if e_op(here) != 0 && e_op(here) & 0xf0 == 0 {
            let last = here;
            loop {
                here = table[(e_val(last) + (self.peek(e_bits(last) + e_op(last)) >> e_bits(last)))
                    as usize];
                if e_bits(last) + e_bits(here) <= self.bits {
                    break;
                }
                if !self.pull() {
                    return None;
                }
            }
            self.drop_bits(e_bits(last));
        }
        self.drop_bits(e_bits(here));
        Some(here)
    }

    fn run(&mut self, out: &mut [u8]) -> Status {
        let mut mode = Mode::Head;
        let mut last = false;
        // dynamic tables
        let mut lens = [0u16; 320];
        let (mut nlen, mut ndist, mut ncode, mut have) = (0usize, 0usize, 0usize, 0usize);
        let mut dyn_len: Vec<u32> = Vec::new();
        let mut dyn_dist: Vec<u32> = Vec::new();
        let mut codes: Vec<u32> = Vec::new();
        let (mut lenbits, mut distbits, mut codebits) = (0u32, 0u32, 0u32);
        let mut fixed = false;
        let (mut length, mut extra, mut offset) = (0usize, 0u32, 0usize);
        let r: Leave = 'leave: loop {
            match mode {
                Mode::Head => {
                    if !self.need(16) {
                        break 'leave Leave::Ok;
                    }
                    let h = self.peek(16);
                    if !(((h & 0xff) << 8) + (h >> 8)).is_multiple_of(31) {
                        break 'leave Leave::Bad; // "incorrect header check"
                    }
                    if h & 0x0f != 8 {
                        break 'leave Leave::Bad; // "unknown compression method"
                    }
                    self.drop_bits(4);
                    let len = self.take(4) + 8;
                    if len > 15 {
                        break 'leave Leave::Bad; // "invalid window size"
                    }
                    let flg = self.take(8);
                    if flg & 0x20 != 0 {
                        break 'leave Leave::Bad; // preset dictionary: Z_NEED_DICT
                    }
                    // INITBITS
                    self.hold = 0;
                    self.bits = 0;
                    mode = Mode::Type;
                }
                Mode::Type => {
                    if last {
                        // BYTEBITS
                        let b = self.bits & 7;
                        self.drop_bits(b);
                        mode = Mode::Check;
                        continue;
                    }
                    if !self.need(3) {
                        break 'leave Leave::Ok;
                    }
                    last = self.take(1) != 0;
                    match self.take(2) {
                        0 => mode = Mode::Stored,
                        1 => {
                            fixed = true;
                            mode = Mode::Len;
                        }
                        2 => mode = Mode::Table,
                        _ => break 'leave Leave::Bad, // "invalid block type"
                    }
                }
                Mode::Stored => {
                    let b = self.bits & 7;
                    self.drop_bits(b);
                    if !self.need(32) {
                        break 'leave Leave::Ok;
                    }
                    let h = self.hold as u32;
                    if (h & 0xffff) != ((h >> 16) ^ 0xffff) {
                        break 'leave Leave::Bad; // "invalid stored block lengths"
                    }
                    length = (h & 0xffff) as usize;
                    self.hold = 0;
                    self.bits = 0;
                    mode = Mode::Copy;
                }
                Mode::Copy => {
                    if length > 0 {
                        let copy = length
                            .min(self.src.len() - self.pos)
                            .min(out.len() - self.op);
                        if copy == 0 {
                            break 'leave Leave::Ok;
                        }
                        out[self.op..self.op + copy]
                            .copy_from_slice(&self.src[self.pos..self.pos + copy]);
                        self.op += copy;
                        self.pos += copy;
                        length -= copy;
                        continue;
                    }
                    mode = Mode::Type;
                }
                Mode::Table => {
                    if !self.need(14) {
                        break 'leave Leave::Ok;
                    }
                    nlen = self.take(5) as usize + 257;
                    ndist = self.take(5) as usize + 1;
                    ncode = self.take(4) as usize + 4;
                    if nlen > 286 || ndist > 30 {
                        break 'leave Leave::Bad; // "too many length or distance symbols"
                    }
                    have = 0;
                    mode = Mode::LenLens;
                }
                Mode::LenLens => {
                    const ORDER: [usize; 19] = [
                        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
                    ];
                    while have < ncode {
                        if !self.need(3) {
                            break 'leave Leave::Ok;
                        }
                        lens[ORDER[have]] = self.take(3) as u16;
                        have += 1;
                    }
                    while have < 19 {
                        lens[ORDER[have]] = 0;
                        have += 1;
                    }
                    codebits = 7;
                    if inflate_table(CodeType::Codes, &lens[..19], &mut codes, &mut codebits)
                        .is_err()
                    {
                        break 'leave Leave::Bad; // "invalid code lengths set"
                    }
                    have = 0;
                    mode = Mode::CodeLens;
                }
                Mode::CodeLens => {
                    while have < nlen + ndist {
                        // CODES tables never have sub-tables or invalid entries (except the empty table)
                        let mut here;
                        loop {
                            here = codes[self.peek(codebits) as usize];
                            if e_bits(here) <= self.bits {
                                break;
                            }
                            if !self.pull() {
                                break 'leave Leave::Ok;
                            }
                        }
                        let val = e_val(here);
                        let hb = e_bits(here);
                        if val < 16 {
                            self.drop_bits(hb);
                            lens[have] = val as u16;
                            have += 1;
                        } else {
                            let (len, copy);
                            if val == 16 {
                                if !self.need(hb + 2) {
                                    break 'leave Leave::Ok;
                                }
                                self.drop_bits(hb);
                                if have == 0 {
                                    break 'leave Leave::Bad; // "invalid bit length repeat"
                                }
                                len = lens[have - 1];
                                copy = 3 + self.take(2) as usize;
                            } else if val == 17 {
                                if !self.need(hb + 3) {
                                    break 'leave Leave::Ok;
                                }
                                self.drop_bits(hb);
                                len = 0;
                                copy = 3 + self.take(3) as usize;
                            } else {
                                if !self.need(hb + 7) {
                                    break 'leave Leave::Ok;
                                }
                                self.drop_bits(hb);
                                len = 0;
                                copy = 11 + self.take(7) as usize;
                            }
                            if have + copy > nlen + ndist {
                                break 'leave Leave::Bad; // "invalid bit length repeat"
                            }
                            lens[have..have + copy].fill(len);
                            have += copy;
                        }
                    }
                    if lens[256] == 0 {
                        break 'leave Leave::Bad; // "invalid code -- missing end-of-block"
                    }
                    lenbits = 11;
                    if inflate_table(CodeType::Lens, &lens[..nlen], &mut dyn_len, &mut lenbits)
                        .is_err()
                    {
                        break 'leave Leave::Bad; // "invalid literal/lengths set"
                    }
                    distbits = 8;
                    if inflate_table(
                        CodeType::Dists,
                        &lens[nlen..nlen + ndist],
                        &mut dyn_dist,
                        &mut distbits,
                    )
                    .is_err()
                    {
                        break 'leave Leave::Bad; // "invalid distances set"
                    }
                    fixed = false;
                    mode = Mode::Len;
                }
                Mode::Len => {
                    let (lt, lb, dt, db) = if fixed {
                        let f = fixed_tables();
                        (&f.0[..], f.1, &f.2[..], f.3)
                    } else {
                        (&dyn_len[..], lenbits, &dyn_dist[..], distbits)
                    };
                    // fast loop while there is plenty of input and output room
                    if self.src.len() - self.pos >= 16 && out.len() - self.op >= 258 + 16 {
                        match self.fast(out, lt, lb, dt, db) {
                            Fast::Room => continue,
                            Fast::EndOfBlock => {
                                mode = Mode::Type;
                                continue;
                            }
                            Fast::Bad => break 'leave Leave::Bad,
                        }
                    }
                    let Some(here) = self.decode(lt, lb) else {
                        break 'leave Leave::Ok;
                    };
                    length = e_val(here) as usize;
                    let op = e_op(here);
                    if op == 0 {
                        mode = Mode::Lit;
                        continue;
                    }
                    if op & 32 != 0 {
                        mode = Mode::Type;
                        continue;
                    }
                    if op & 64 != 0 {
                        break 'leave Leave::Bad; // "invalid literal/length code"
                    }
                    extra = op & 15;
                    mode = Mode::LenExt;
                }
                Mode::LenExt => {
                    if extra != 0 {
                        if !self.need(extra) {
                            break 'leave Leave::Ok;
                        }
                        length += self.take(extra) as usize;
                    }
                    mode = Mode::Dist;
                }
                Mode::Dist => {
                    let (dt, db) = if fixed {
                        let f = fixed_tables();
                        (&f.2[..], f.3)
                    } else {
                        (&dyn_dist[..], distbits)
                    };
                    let Some(here) = self.decode(dt, db) else {
                        break 'leave Leave::Ok;
                    };
                    if e_op(here) & 64 != 0 {
                        break 'leave Leave::Bad; // "invalid distance code"
                    }
                    offset = e_val(here) as usize;
                    extra = e_op(here) & 15;
                    mode = Mode::DistExt;
                }
                Mode::DistExt => {
                    if extra != 0 {
                        if !self.need(extra) {
                            break 'leave Leave::Ok;
                        }
                        offset += self.take(extra) as usize;
                    }
                    mode = Mode::Match;
                }
                Mode::Match => {
                    // zlib 1.2.12 checks the distance only when there is output room
                    if self.op == out.len() {
                        break 'leave Leave::Ok;
                    }
                    if offset > self.op {
                        break 'leave Leave::Bad; // "invalid distance too far back"
                    }
                    let copy = length.min(out.len() - self.op);
                    let from = self.op - offset;
                    for k in 0..copy {
                        out[self.op + k] = out[from + k];
                    }
                    self.op += copy;
                    length -= copy;
                    if length == 0 {
                        mode = Mode::Len;
                    }
                }
                Mode::Lit => {
                    if self.op == out.len() {
                        break 'leave Leave::Ok;
                    }
                    out[self.op] = length as u8;
                    self.op += 1;
                    mode = Mode::Len;
                }
                Mode::Check => {
                    if !self.need(32) {
                        break 'leave Leave::Ok;
                    }
                    let h = self.hold as u32;
                    if h.swap_bytes() != adler32(&out[..self.op]) {
                        break 'leave Leave::Bad; // "incorrect data check"
                    }
                    return Status::StreamEnd;
                }
            }
        };
        match r {
            Leave::Ok => Status::Ok,
            Leave::Bad => Status::DataError,
        }
    }

    /// Inner loop (zlib `inflate_fast` equivalent): decodes while at least 8 input bytes remain and there is room
    /// for a maximal match (+16 bytes of copy slack). Returns at a symbol boundary with fewer than 8 bits held
    /// (whole bytes are given back to the input). Literals: up to three per refill, the next table entry is
    /// looked up before the current byte is stored (the low bits do not change on a refill).
    #[inline(never)]
    fn fast(&mut self, out: &mut [u8], lt: &[u32], lb: u32, dt: &[u32], db: u32) -> Fast {
        let src = self.src;
        let lmask = (1u64 << lb) - 1;
        let dmask = (1u64 << db) - 1;
        let mut hold = self.hold;
        let mut bits = self.bits;
        let mut pos = self.pos;
        let mut op = self.op;
        let end_in = src.len() - 8;
        let end_out = out.len() - (258 + 16);
        // refill to >= 56 bits (enough for length + distance with extra bits); the bytes held past `bits` are
        // the following input bytes at their own positions, so OR-ing them again is harmless
        macro_rules! refill {
            () => {
                let word = u64::from_le_bytes(src[pos..pos + 8].try_into().unwrap());
                hold |= word << bits;
                pos += ((63 - bits) >> 3) as usize;
                bits |= 56;
            };
        }
        // `here` is valid (looked up from >= lb held bits) unless `stale`
        let mut here = 0u32;
        let mut stale = true;
        let res = 'sym: loop {
            if pos > end_in || op > end_out {
                break Fast::Room;
            }
            refill!();
            if stale {
                here = lt[(hold & lmask) as usize];
                stale = false;
            }
            if e_op(here) == 0 {
                // literal (root entry: <= lb bits); two more fit in the >= 56 - 2 * lb bits left
                for _ in 0..2 {
                    let b = e_bits(here);
                    hold >>= b;
                    bits -= b;
                    let v = e_val(here) as u8;
                    here = lt[(hold & lmask) as usize];
                    out[op] = v;
                    op += 1;
                    if e_op(here) != 0 {
                        continue 'sym;
                    }
                }
                let b = e_bits(here);
                hold >>= b;
                bits -= b;
                let v = e_val(here) as u8;
                here = lt[(hold & lmask) as usize];
                out[op] = v;
                op += 1;
                continue 'sym;
            }
            stale = true;
            loop {
                let b = e_bits(here);
                hold >>= b;
                bits -= b;
                let o = e_op(here);
                if o == 0 {
                    // literal from a sub-table
                    out[op] = e_val(here) as u8;
                    op += 1;
                    continue 'sym;
                }
                if o & 16 != 0 {
                    let x = o & 15;
                    let len = e_val(here) as usize + (hold & ((1u64 << x) - 1)) as usize;
                    hold >>= x;
                    bits -= x;
                    let mut dh = dt[(hold & dmask) as usize];
                    loop {
                        let b = e_bits(dh);
                        hold >>= b;
                        bits -= b;
                        let o = e_op(dh);
                        if o & 16 != 0 {
                            let x = o & 15;
                            let dist = e_val(dh) as usize + (hold & ((1u64 << x) - 1)) as usize;
                            hold >>= x;
                            bits -= x;
                            if dist > op {
                                break 'sym Fast::Bad; // invalid distance too far back
                            }
                            copy_match(out, op, dist, len);
                            op += len;
                            continue 'sym;
                        } else if o & 64 == 0 {
                            dh = dt[(e_val(dh) as u64 + (hold & ((1u64 << o) - 1))) as usize];
                        } else {
                            break 'sym Fast::Bad; // invalid distance code
                        }
                    }
                } else if o & 64 == 0 {
                    here = lt[(e_val(here) as u64 + (hold & ((1u64 << o) - 1))) as usize];
                } else if o & 32 != 0 {
                    break 'sym Fast::EndOfBlock;
                } else {
                    break 'sym Fast::Bad; // invalid literal/length code
                }
            }
        };
        self.save(hold, bits, pos, op);
        res
    }

    /// Stores the fast-loop state, giving whole unused bytes back to the input (`inflate_fast` epilogue).
    #[inline(always)]
    fn save(&mut self, hold: u64, bits: u32, pos: usize, op: usize) {
        let back = bits >> 3;
        self.pos = pos - back as usize;
        self.bits = bits - (back << 3);
        self.hold = hold & ((1u64 << self.bits) - 1);
        self.op = op;
    }
}

enum Fast {
    Room,
    EndOfBlock,
    Bad,
}

/// LZ77 copy of `len` bytes from `dist` back (forward byte semantics); `out` has 16 bytes of slack past the match.
#[inline(always)]
fn copy_match(out: &mut [u8], op: usize, dist: usize, len: usize) {
    let from = op - dist;
    if dist >= 16 {
        // 16-byte chunks; each chunk reads only bytes written before it
        let mut k = 0;
        while k < len {
            let tmp: [u8; 16] = out[from + k..from + k + 16].try_into().unwrap();
            out[op + k..op + k + 16].copy_from_slice(&tmp);
            k += 16;
        }
    } else if dist == 1 {
        let v = out[from];
        out[op..op + len].fill(v);
    } else if dist >= 8 {
        let mut k = 0;
        while k < len {
            let tmp: [u8; 8] = out[from + k..from + k + 8].try_into().unwrap();
            out[op + k..op + k + 8].copy_from_slice(&tmp);
            k += 8;
        }
    } else {
        // the copy is periodic with period `dist`, hence also with period m = the first multiple of dist >= 8:
        // m bytes one by one, then 8-byte chunks from m back
        let m = dist * 8usize.div_ceil(dist);
        let first = m.min(len);
        for k in 0..first {
            out[op + k] = out[from + k];
        }
        let mut k = first;
        while k < len {
            let tmp: [u8; 8] = out[op + k - m..op + k - m + 8].try_into().unwrap();
            out[op + k..op + k + 8].copy_from_slice(&tmp);
            k += 8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rnd(st: &mut u64) -> u64 {
        *st ^= *st << 13;
        *st ^= *st >> 7;
        *st ^= *st << 17;
        *st
    }

    /// Image-like data: runs, repeats at various distances, noise.
    fn sample(st: &mut u64, n: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(n);
        while v.len() < n {
            match rnd(st) % 4 {
                0 => {
                    let b = rnd(st) as u8;
                    let k = (rnd(st) % 300) as usize;
                    v.extend(std::iter::repeat_n(b, k));
                }
                1 if v.len() > 40 => {
                    let d = 1 + (rnd(st) as usize % v.len().min(40000));
                    let k = (rnd(st) % 400) as usize;
                    for _ in 0..k {
                        v.push(v[v.len() - d]);
                    }
                }
                _ => {
                    let k = (rnd(st) % 50) as usize;
                    let a = (rnd(st) % 256) as u32 + 1;
                    for _ in 0..k {
                        v.push((rnd(st) % a as u64) as u8);
                    }
                }
            }
        }
        v.truncate(n);
        v
    }

    /// Valid streams of every block type (stored/fixed/dynamic, miniz levels 0..=10): identical to the previous
    /// decoder (miniz_oxide), the end is reached and the adler32 checked; shorter outputs stop without error.
    #[test]
    fn matches_miniz_on_valid_streams() {
        let mut st = 0x9e37_79b9_7f4a_7c15u64;
        for case in 0..400 {
            let n = (rnd(&mut st) % if case % 10 == 0 { 300_000 } else { 5000 }) as usize;
            let data = sample(&mut st, n);
            let level = (case % 11) as u8;
            let z = miniz_oxide::deflate::compress_to_vec_zlib(&data, level);
            assert_eq!(
                miniz_oxide::inflate::decompress_to_vec_zlib(&z).unwrap(),
                data
            );
            let mut out = vec![0u8; n];
            assert_eq!(
                inflate_zlib(&z, &mut out),
                (Status::StreamEnd, n),
                "case {case} level {level}"
            );
            assert_eq!(out, data);
            if n > 0 {
                let k = rnd(&mut st) as usize % n;
                let mut part = vec![0u8; k];
                let (s, m) = inflate_zlib(&z, &mut part);
                assert_eq!(
                    (s == Status::DataError, m),
                    (false, k),
                    "case {case} partial"
                );
                assert_eq!(part, data[..k]);
            }
            // truncated input: no error, just stops
            if z.len() > 10 {
                let t = rnd(&mut st) as usize % (z.len() - 4);
                let mut out = vec![0u8; n];
                let (s, m) = inflate_zlib(&z[..t], &mut out);
                assert_eq!(s, Status::Ok, "case {case} truncated at {t}");
                assert_eq!(out[..m], data[..m]);
            }
        }
    }

    /// Speed against miniz_oxide: `TESSEROXIDE_INFLATE_BENCH=<file.z> cargo test --release bench_inflate -- --ignored
    /// --nocapture` (a zlib stream; best of 7).
    #[test]
    #[ignore]
    fn bench_inflate() {
        let Ok(p) = std::env::var("TESSEROXIDE_INFLATE_BENCH") else {
            return;
        };
        let z = std::fs::read(p).unwrap();
        let refd = miniz_oxide::inflate::decompress_to_vec_zlib(&z).unwrap();
        let mut out = vec![0u8; refd.len()];
        let best = |f: &mut dyn FnMut()| {
            (0..7)
                .map(|_| {
                    let t = std::time::Instant::now();
                    f();
                    t.elapsed().as_secs_f64() * 1e3
                })
                .fold(f64::MAX, f64::min)
        };
        let ours = best(&mut || assert_eq!(inflate_zlib(&z, &mut out).0, Status::StreamEnd));
        assert_eq!(out, refd);
        let mz = best(&mut || {
            let mut st = Box::new(miniz_oxide::inflate::core::DecompressorOxide::new());
            let flags = miniz_oxide::inflate::core::inflate_flags::TINFL_FLAG_PARSE_ZLIB_HEADER
                | miniz_oxide::inflate::core::inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
            let r = miniz_oxide::inflate::core::decompress(&mut st, &z, &mut out, 0, flags);
            assert_eq!(r.2, refd.len());
        });
        let ad = best(&mut || {
            std::hint::black_box(adler32(&refd));
        });
        eprintln!(
            "{} MB: ours {ours:.2} ms, miniz_oxide {mz:.2} ms, adler32 {ad:.2} ms",
            refd.len() / 1_000_000
        );
    }

    #[test]
    fn errors() {
        let z = miniz_oxide::deflate::compress_to_vec_zlib(b"hello hello hello hello", 6);
        let mut out = [0u8; 23];
        // bad adler32 right after the last byte: zlib still checks it
        let mut bad = z.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(inflate_zlib(&bad, &mut out).0, Status::DataError);
        // header check, method, window size, preset dictionary
        for h in [[0x78u8, 0x9d], [0x79, 0x9c], [0x88, 0x98], [0x78, 0xbb]] {
            assert_eq!(
                inflate_zlib(&[h[0], h[1], 0, 0, 0, 0], &mut out).0,
                Status::DataError,
                "{h:?}"
            );
        }
        // block type 3
        assert_eq!(
            inflate_zlib(&[0x78, 0x9c, 0x07], &mut out).0,
            Status::DataError
        );
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }
}
