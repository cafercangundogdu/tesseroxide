// Derived from Leptonica 1.87.0 (https://github.com/DanBloomberg/leptonica),
// BSD-2-Clause: src/zlibmem.c
//   Copyright (C) 2001 Leptonica.  All rights reserved.
// Derived from zlib 1.2.12 (https://zlib.net/),
// Zlib: deflate.c, trees.c
//   Copyright (C) 1995-2022 Jean-loup Gailly and Mark Adler
//   Copyright (C) 1995-2021 Jean-loup Gailly
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, sections 2 and 5.

//! Bit-exact port of zlib 1.2.12 `deflate` (level 6, default strategy, windowBits 15, memLevel 8):
//! deflate.c (`deflate`, `deflate_slow`, `fill_window`, generic `longest_match`) and trees.c.
//! Together with the Leptonica `zlibCompress` loop (32 KB input/output buffers, `Z_SYNC_FLUSH`
//! between chunks) it produces byte-for-byte identical output to Tesseract's PDF streams (verified
//! against the macOS system zlib and vanilla zlib 1.2.12). The compressed output is a pure
//! function of the zlib algorithm; on zlib-ng based distributions Tesseract may produce different bytes.

const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
const MIN_LOOKAHEAD: usize = MAX_MATCH + MIN_MATCH + 1;
const WIN_INIT: usize = MAX_MATCH;
const W_BITS: usize = 15;
const W_SIZE: usize = 1 << W_BITS;
const W_MASK: usize = W_SIZE - 1;
const MAX_DIST: usize = W_SIZE - MIN_LOOKAHEAD;
const HASH_BITS: usize = 15; // memLevel 8 + 7
const HASH_SIZE: usize = 1 << HASH_BITS;
const HASH_MASK: usize = HASH_SIZE - 1;
const HASH_SHIFT: usize = HASH_BITS.div_ceil(MIN_MATCH);
const LIT_BUFSIZE: usize = 1 << (8 + 6);
const TOO_FAR: usize = 4096;
// level 6
const GOOD_MATCH: usize = 8;
const MAX_LAZY: usize = 16;
const NICE_MATCH: usize = 128;
const MAX_CHAIN: usize = 128;

const LENGTH_CODES: usize = 29;
const LITERALS: usize = 256;
const L_CODES: usize = LITERALS + 1 + LENGTH_CODES;
const D_CODES: usize = 30;
const BL_CODES: usize = 19;
const HEAP_SIZE: usize = 2 * L_CODES + 1;
const MAX_BITS: usize = 15;
const MAX_BL_BITS: usize = 7;
const END_BLOCK: usize = 256;
const REP_3_6: usize = 16;
const REPZ_3_10: usize = 17;
const REPZ_11_138: usize = 18;

const EXTRA_LBITS: [u32; LENGTH_CODES] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const EXTRA_DBITS: [u32; D_CODES] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const EXTRA_BLBITS: [u32; BL_CODES] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 3, 7];
const BL_ORDER: [usize; BL_CODES] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

pub const Z_NO_FLUSH: i32 = 0;
pub const Z_SYNC_FLUSH: i32 = 2;
pub const Z_FINISH: i32 = 4;

/// ct_data union: `fc` = Freq/Code, `dl` = Dad/Len.
#[derive(Clone, Copy, Default)]
struct Ct {
    fc: u16,
    dl: u16,
}

struct Static {
    ltree: [Ct; L_CODES + 2],
    dtree: [Ct; D_CODES],
    dist_code: [u8; 512],
    length_code: [u8; MAX_MATCH - MIN_MATCH + 1],
    base_length: [u32; LENGTH_CODES],
    base_dist: [u32; D_CODES],
}

fn bi_reverse(mut code: u32, mut len: u32) -> u32 {
    let mut res = 0;
    loop {
        res |= code & 1;
        code >>= 1;
        res <<= 1;
        len -= 1;
        if len == 0 {
            break;
        }
    }
    res >> 1
}

fn gen_codes(tree: &mut [Ct], max_code: isize, bl_count: &[u16; MAX_BITS + 1]) {
    let mut next_code = [0u16; MAX_BITS + 1];
    let mut code = 0u32;
    for bits in 1..=MAX_BITS {
        code = (code + bl_count[bits - 1] as u32) << 1;
        next_code[bits] = code as u16;
    }
    for n in 0..=max_code.max(-1) {
        if n < 0 {
            break;
        }
        let len = tree[n as usize].dl as usize;
        if len == 0 {
            continue;
        }
        tree[n as usize].fc = bi_reverse(next_code[len] as u32, len as u32) as u16;
        next_code[len] = next_code[len].wrapping_add(1);
    }
}

fn statics() -> &'static Static {
    use std::sync::OnceLock;
    static S: OnceLock<Static> = OnceLock::new();
    S.get_or_init(|| {
        let mut s = Static {
            ltree: [Ct::default(); L_CODES + 2],
            dtree: [Ct::default(); D_CODES],
            dist_code: [0; 512],
            length_code: [0; 256],
            base_length: [0; LENGTH_CODES],
            base_dist: [0; D_CODES],
        };
        let mut length = 0usize;
        let mut code = 0;
        while code < LENGTH_CODES - 1 {
            s.base_length[code] = length as u32;
            for _ in 0..1 << EXTRA_LBITS[code] {
                s.length_code[length] = code as u8;
                length += 1;
            }
            code += 1;
        }
        s.length_code[length - 1] = code as u8;
        let mut dist = 0usize;
        code = 0;
        while code < 16 {
            s.base_dist[code] = dist as u32;
            for _ in 0..1 << EXTRA_DBITS[code] {
                s.dist_code[dist] = code as u8;
                dist += 1;
            }
            code += 1;
        }
        dist >>= 7;
        while code < D_CODES {
            s.base_dist[code] = (dist << 7) as u32;
            for _ in 0..1 << (EXTRA_DBITS[code] - 7) {
                s.dist_code[256 + dist] = code as u8;
                dist += 1;
            }
            code += 1;
        }
        let mut bl_count = [0u16; MAX_BITS + 1];
        for n in 0..=287 {
            let l = match n {
                0..=143 => 8,
                144..=255 => 9,
                256..=279 => 7,
                _ => 8,
            };
            s.ltree[n].dl = l;
            bl_count[l as usize] += 1;
        }
        gen_codes(&mut s.ltree, (L_CODES + 1) as isize, &bl_count);
        for n in 0..D_CODES {
            s.dtree[n].dl = 5;
            s.dtree[n].fc = bi_reverse(n as u32, 5) as u16;
        }
        s
    })
}

#[derive(Clone, Copy)]
enum TreeKind {
    L,
    D,
    Bl,
}

/// deflate_state (only the fields used)
pub struct Deflate {
    // stream
    next_in: Vec<u8>,
    in_pos: usize,
    adler: u32,
    // state
    status: u8, // 0 INIT, 1 BUSY, 2 FINISH
    wrap: i32,
    last_flush: i32,
    pending: Vec<u8>,
    pending_out: usize,
    window: Vec<u8>,
    prev: Vec<u16>,
    head: Vec<u16>,
    ins_h: usize,
    block_start: i64,
    match_length: usize,
    prev_match: usize,
    match_available: bool,
    strstart: usize,
    match_start: usize,
    lookahead: usize,
    prev_length: usize,
    insert: usize,
    high_water: usize,
    // trees
    dyn_ltree: Vec<Ct>,
    dyn_dtree: Vec<Ct>,
    bl_tree: Vec<Ct>,
    l_max: isize,
    d_max: isize,
    bl_max: isize,
    bl_count: [u16; MAX_BITS + 1],
    heap: Vec<usize>,
    heap_len: usize,
    heap_max: usize,
    depth: Vec<u8>,
    sym_buf: Vec<u8>,
    sym_next: usize,
    sym_end: usize,
    opt_len: u64,
    static_len: u64,
    bi_buf: u16,
    bi_valid: u32,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum BlockState {
    NeedMore,
    BlockDone,
    FinishStarted,
    FinishDone,
}

impl Default for Deflate {
    fn default() -> Self {
        Self::new()
    }
}

impl Deflate {
    /// `deflateInit(&z, 6)`
    pub fn new() -> Deflate {
        let mut d = Deflate {
            next_in: Vec::new(),
            in_pos: 0,
            adler: 1,
            status: 0,
            wrap: 1,
            last_flush: -2,
            pending: Vec::new(),
            pending_out: 0,
            window: vec![0; 2 * W_SIZE],
            prev: vec![0; W_SIZE],
            head: vec![0; HASH_SIZE],
            ins_h: 0,
            block_start: 0,
            match_length: MIN_MATCH - 1,
            prev_match: 0,
            match_available: false,
            strstart: 0,
            match_start: 0,
            lookahead: 0,
            prev_length: MIN_MATCH - 1,
            insert: 0,
            high_water: 0,
            dyn_ltree: vec![Ct::default(); HEAP_SIZE],
            dyn_dtree: vec![Ct::default(); 2 * D_CODES + 1],
            bl_tree: vec![Ct::default(); 2 * BL_CODES + 1],
            l_max: 0,
            d_max: 0,
            bl_max: 0,
            bl_count: [0; MAX_BITS + 1],
            heap: vec![0; 2 * L_CODES + 1],
            heap_len: 0,
            heap_max: 0,
            depth: vec![0; 2 * L_CODES + 1],
            sym_buf: vec![0; LIT_BUFSIZE * 3],
            sym_next: 0,
            sym_end: (LIT_BUFSIZE - 1) * 3,
            opt_len: 0,
            static_len: 0,
            bi_buf: 0,
            bi_valid: 0,
        };
        d.init_block();
        d
    }

    fn tree(&mut self, k: TreeKind) -> &mut Vec<Ct> {
        match k {
            TreeKind::L => &mut self.dyn_ltree,
            TreeKind::D => &mut self.dyn_dtree,
            TreeKind::Bl => &mut self.bl_tree,
        }
    }

    // ---------------------------------------------------------------- trees.c
    fn init_block(&mut self) {
        for n in 0..L_CODES {
            self.dyn_ltree[n].fc = 0;
        }
        for n in 0..D_CODES {
            self.dyn_dtree[n].fc = 0;
        }
        for n in 0..BL_CODES {
            self.bl_tree[n].fc = 0;
        }
        self.dyn_ltree[END_BLOCK].fc = 1;
        self.opt_len = 0;
        self.static_len = 0;
        self.sym_next = 0;
    }

    fn put_byte(&mut self, b: u8) {
        self.pending.push(b);
    }
    fn put_short(&mut self, w: u16) {
        self.put_byte(w as u8);
        self.put_byte((w >> 8) as u8);
    }
    fn send_bits(&mut self, value: u32, len: u32) {
        if self.bi_valid > 16 - len {
            let val = value as u16;
            self.bi_buf |= ((val as u32) << self.bi_valid) as u16;
            let b = self.bi_buf;
            self.put_short(b);
            self.bi_buf = ((val as u32) >> (16 - self.bi_valid)) as u16;
            self.bi_valid += len;
            self.bi_valid -= 16;
        } else {
            self.bi_buf |= (((value as u16) as u32) << self.bi_valid) as u16;
            self.bi_valid += len;
        }
    }
    fn bi_flush(&mut self) {
        if self.bi_valid == 16 {
            let b = self.bi_buf;
            self.put_short(b);
            self.bi_buf = 0;
            self.bi_valid = 0;
        } else if self.bi_valid >= 8 {
            let b = self.bi_buf as u8;
            self.put_byte(b);
            self.bi_buf >>= 8;
            self.bi_valid -= 8;
        }
    }
    fn bi_windup(&mut self) {
        if self.bi_valid > 8 {
            let b = self.bi_buf;
            self.put_short(b);
        } else if self.bi_valid > 0 {
            let b = self.bi_buf as u8;
            self.put_byte(b);
        }
        self.bi_buf = 0;
        self.bi_valid = 0;
    }

    fn smaller(tree: &[Ct], depth: &[u8], n: usize, m: usize) -> bool {
        tree[n].fc < tree[m].fc || (tree[n].fc == tree[m].fc && depth[n] <= depth[m])
    }

    fn pqdownheap(&mut self, k: TreeKind, mut kk: usize) {
        let tree = match k {
            TreeKind::L => &self.dyn_ltree,
            TreeKind::D => &self.dyn_dtree,
            TreeKind::Bl => &self.bl_tree,
        };
        let v = self.heap[kk];
        let mut j = kk << 1;
        while j <= self.heap_len {
            if j < self.heap_len && Self::smaller(tree, &self.depth, self.heap[j + 1], self.heap[j])
            {
                j += 1;
            }
            if Self::smaller(tree, &self.depth, v, self.heap[j]) {
                break;
            }
            self.heap[kk] = self.heap[j];
            kk = j;
            j <<= 1;
        }
        self.heap[kk] = v;
    }

    fn gen_bitlen(&mut self, k: TreeKind) {
        let st = statics();
        let (max_code, stree, extra, base, max_length): (
            isize,
            Option<&[Ct]>,
            &[u32],
            usize,
            usize,
        ) = match k {
            TreeKind::L => (
                self.l_max,
                Some(&st.ltree[..]),
                &EXTRA_LBITS[..],
                LITERALS + 1,
                MAX_BITS,
            ),
            TreeKind::D => (
                self.d_max,
                Some(&st.dtree[..]),
                &EXTRA_DBITS[..],
                0,
                MAX_BITS,
            ),
            TreeKind::Bl => (self.bl_max, None, &EXTRA_BLBITS[..], 0, MAX_BL_BITS),
        };
        self.bl_count = [0; MAX_BITS + 1];
        let mut overflow = 0i32;
        let heap = self.heap.clone();
        let hm = self.heap_max;
        let mut opt_len = self.opt_len;
        let mut static_len = self.static_len;
        let mut bl_count = self.bl_count;
        {
            let tree = self.tree(k);
            let root = heap[hm];
            tree[root].dl = 0;
            for &n in heap.iter().take(HEAP_SIZE).skip(hm + 1) {
                let mut bits = tree[tree[n].dl as usize].dl as usize + 1;
                if bits > max_length {
                    bits = max_length;
                    overflow += 1;
                }
                tree[n].dl = bits as u16;
                if n as isize > max_code {
                    continue;
                }
                bl_count[bits] += 1;
                let xbits = if n >= base { extra[n - base] } else { 0 };
                let f = tree[n].fc as u64;
                opt_len = opt_len.wrapping_add(f * (bits as u64 + xbits as u64));
                if let Some(s) = stree {
                    static_len = static_len.wrapping_add(f * (s[n].dl as u64 + xbits as u64));
                }
            }
        }
        if overflow != 0 {
            loop {
                let mut bits = max_length - 1;
                while bl_count[bits] == 0 {
                    bits -= 1;
                }
                bl_count[bits] -= 1;
                bl_count[bits + 1] += 2;
                bl_count[max_length] -= 1;
                overflow -= 2;
                if overflow <= 0 {
                    break;
                }
            }
            let mut h = HEAP_SIZE;
            let tree = self.tree(k);
            for bits in (1..=max_length).rev() {
                let mut n = bl_count[bits];
                while n != 0 {
                    h -= 1;
                    let m = heap[h];
                    if m as isize > max_code {
                        continue;
                    }
                    if tree[m].dl as usize != bits {
                        opt_len = opt_len.wrapping_add(
                            ((bits as u64).wrapping_sub(tree[m].dl as u64))
                                .wrapping_mul(tree[m].fc as u64),
                        );
                        tree[m].dl = bits as u16;
                    }
                    n -= 1;
                }
            }
        }
        self.bl_count = bl_count;
        self.opt_len = opt_len;
        self.static_len = static_len;
    }

    fn build_tree(&mut self, k: TreeKind) {
        let st = statics();
        let (stree, elems): (Option<&[Ct]>, usize) = match k {
            TreeKind::L => (Some(&st.ltree[..]), L_CODES),
            TreeKind::D => (Some(&st.dtree[..]), D_CODES),
            TreeKind::Bl => (None, BL_CODES),
        };
        let mut max_code: isize = -1;
        self.heap_len = 0;
        self.heap_max = HEAP_SIZE;
        for n in 0..elems {
            if self.tree(k)[n].fc != 0 {
                self.heap_len += 1;
                let hl = self.heap_len;
                self.heap[hl] = n;
                max_code = n as isize;
                self.depth[n] = 0;
            } else {
                self.tree(k)[n].dl = 0;
            }
        }
        while self.heap_len < 2 {
            let node = if max_code < 2 {
                max_code += 1;
                max_code as usize
            } else {
                0
            };
            self.heap_len += 1;
            let hl = self.heap_len;
            self.heap[hl] = node;
            self.tree(k)[node].fc = 1;
            self.depth[node] = 0;
            self.opt_len = self.opt_len.wrapping_sub(1);
            if let Some(s) = stree {
                self.static_len = self.static_len.wrapping_sub(s[node].dl as u64);
            }
        }
        match k {
            TreeKind::L => self.l_max = max_code,
            TreeKind::D => self.d_max = max_code,
            TreeKind::Bl => self.bl_max = max_code,
        }
        let mut n = self.heap_len / 2;
        while n >= 1 {
            self.pqdownheap(k, n);
            n -= 1;
        }
        let mut node = elems;
        loop {
            // pqremove
            let nn = self.heap[1];
            self.heap[1] = self.heap[self.heap_len];
            self.heap_len -= 1;
            self.pqdownheap(k, 1);
            let m = self.heap[1];
            self.heap_max -= 1;
            let hm = self.heap_max;
            self.heap[hm] = nn;
            self.heap_max -= 1;
            let hm = self.heap_max;
            self.heap[hm] = m;
            let (fn_, fm) = (self.tree(k)[nn].fc, self.tree(k)[m].fc);
            self.tree(k)[node].fc = fn_.wrapping_add(fm);
            let dn = self.depth[nn].max(self.depth[m]);
            self.depth[node] = dn.wrapping_add(1);
            self.tree(k)[nn].dl = node as u16;
            self.tree(k)[m].dl = node as u16;
            self.heap[1] = node;
            node += 1;
            self.pqdownheap(k, 1);
            if self.heap_len < 2 {
                break;
            }
        }
        self.heap_max -= 1;
        let hm = self.heap_max;
        self.heap[hm] = self.heap[1];
        self.gen_bitlen(k);
        let bl = self.bl_count;
        gen_codes(self.tree(k), max_code, &bl);
    }

    fn scan_tree(&mut self, k: TreeKind, max_code: isize) {
        let mut prevlen: i32 = -1;
        let mut nextlen = self.tree(k)[0].dl as i32;
        let mut count = 0;
        let (mut max_count, mut min_count) = (7, 4);
        if nextlen == 0 {
            max_count = 138;
            min_count = 3;
        }
        self.tree(k)[(max_code + 1) as usize].dl = 0xffff;
        for n in 0..=max_code {
            let curlen = nextlen;
            nextlen = self.tree(k)[(n + 1) as usize].dl as i32;
            count += 1;
            if count < max_count && curlen == nextlen {
                continue;
            } else if count < min_count {
                self.bl_tree[curlen as usize].fc += count as u16;
            } else if curlen != 0 {
                if curlen != prevlen {
                    self.bl_tree[curlen as usize].fc += 1;
                }
                self.bl_tree[REP_3_6].fc += 1;
            } else if count <= 10 {
                self.bl_tree[REPZ_3_10].fc += 1;
            } else {
                self.bl_tree[REPZ_11_138].fc += 1;
            }
            count = 0;
            prevlen = curlen;
            if nextlen == 0 {
                max_count = 138;
                min_count = 3;
            } else if curlen == nextlen {
                max_count = 6;
                min_count = 3;
            } else {
                max_count = 7;
                min_count = 4;
            }
        }
    }

    fn send_code_bl(&mut self, c: usize) {
        let t = self.bl_tree[c];
        self.send_bits(t.fc as u32, t.dl as u32);
    }

    fn send_tree(&mut self, k: TreeKind, max_code: isize) {
        let mut prevlen: i32 = -1;
        let mut nextlen = self.tree(k)[0].dl as i32;
        let mut count = 0;
        let (mut max_count, mut min_count) = (7, 4);
        if nextlen == 0 {
            max_count = 138;
            min_count = 3;
        }
        for n in 0..=max_code {
            let curlen = nextlen;
            nextlen = self.tree(k)[(n + 1) as usize].dl as i32;
            count += 1;
            if count < max_count && curlen == nextlen {
                continue;
            } else if count < min_count {
                loop {
                    self.send_code_bl(curlen as usize);
                    count -= 1;
                    if count == 0 {
                        break;
                    }
                }
            } else if curlen != 0 {
                if curlen != prevlen {
                    self.send_code_bl(curlen as usize);
                    count -= 1;
                }
                self.send_code_bl(REP_3_6);
                self.send_bits((count - 3) as u32, 2);
            } else if count <= 10 {
                self.send_code_bl(REPZ_3_10);
                self.send_bits((count - 3) as u32, 3);
            } else {
                self.send_code_bl(REPZ_11_138);
                self.send_bits((count - 11) as u32, 7);
            }
            count = 0;
            prevlen = curlen;
            if nextlen == 0 {
                max_count = 138;
                min_count = 3;
            } else if curlen == nextlen {
                max_count = 6;
                min_count = 3;
            } else {
                max_count = 7;
                min_count = 4;
            }
        }
    }

    fn build_bl_tree(&mut self) -> usize {
        let (lm, dm) = (self.l_max, self.d_max);
        self.scan_tree(TreeKind::L, lm);
        self.scan_tree(TreeKind::D, dm);
        self.build_tree(TreeKind::Bl);
        let mut max_blindex = BL_CODES - 1;
        while max_blindex >= 3 {
            if self.bl_tree[BL_ORDER[max_blindex]].dl != 0 {
                break;
            }
            max_blindex -= 1;
        }
        self.opt_len = self
            .opt_len
            .wrapping_add(3 * (max_blindex as u64 + 1) + 5 + 5 + 4);
        max_blindex
    }

    fn send_all_trees(&mut self, lcodes: usize, dcodes: usize, blcodes: usize) {
        self.send_bits((lcodes - 257) as u32, 5);
        self.send_bits((dcodes - 1) as u32, 5);
        self.send_bits((blcodes - 4) as u32, 4);
        for &o in BL_ORDER.iter().take(blcodes) {
            let l = self.bl_tree[o].dl;
            self.send_bits(l as u32, 3);
        }
        self.send_tree(TreeKind::L, lcodes as isize - 1);
        self.send_tree(TreeKind::D, dcodes as isize - 1);
    }

    fn stored_block(&mut self, buf: Option<(usize, usize)>, last: bool) {
        self.send_bits(last as u32, 3);
        self.bi_windup();
        let len = buf.map(|b| b.1).unwrap_or(0);
        self.put_short(len as u16);
        self.put_short(!(len as u16));
        if let Some((start, n)) = buf {
            let w = self.window[start..start + n].to_vec();
            self.pending.extend_from_slice(&w);
        }
    }

    fn d_code(dist: usize) -> usize {
        let st = statics();
        if dist < 256 {
            st.dist_code[dist] as usize
        } else {
            st.dist_code[256 + (dist >> 7)] as usize
        }
    }

    fn compress_block(&mut self, dynamic: bool) {
        let st = statics();
        let mut sx = 0;
        let code_of = |s: &Deflate, lit: bool, c: usize| -> Ct {
            if dynamic {
                if lit { s.dyn_ltree[c] } else { s.dyn_dtree[c] }
            } else if lit {
                st.ltree[c]
            } else {
                st.dtree[c]
            }
        };
        while sx < self.sym_next {
            let mut dist = self.sym_buf[sx] as usize | ((self.sym_buf[sx + 1] as usize) << 8);
            let mut lc = self.sym_buf[sx + 2] as usize;
            sx += 3;
            if dist == 0 {
                let t = code_of(self, true, lc);
                self.send_bits(t.fc as u32, t.dl as u32);
            } else {
                let code = st.length_code[lc] as usize;
                let t = code_of(self, true, code + LITERALS + 1);
                self.send_bits(t.fc as u32, t.dl as u32);
                let extra = EXTRA_LBITS[code];
                if extra != 0 {
                    lc -= st.base_length[code] as usize;
                    self.send_bits(lc as u32, extra);
                }
                dist -= 1;
                let code = Self::d_code(dist);
                let t = code_of(self, false, code);
                self.send_bits(t.fc as u32, t.dl as u32);
                let extra = EXTRA_DBITS[code];
                if extra != 0 {
                    dist -= st.base_dist[code] as usize;
                    self.send_bits(dist as u32, extra);
                }
            }
        }
        let t = code_of(self, true, END_BLOCK);
        self.send_bits(t.fc as u32, t.dl as u32);
    }

    fn tr_flush_block(&mut self, buf: Option<(usize, usize)>, stored_len: usize, last: bool) {
        self.build_tree(TreeKind::L);
        self.build_tree(TreeKind::D);
        let max_blindex = self.build_bl_tree();
        let mut opt_lenb = (self.opt_len.wrapping_add(3 + 7)) >> 3;
        let static_lenb = (self.static_len.wrapping_add(3 + 7)) >> 3;
        if static_lenb <= opt_lenb {
            opt_lenb = static_lenb;
        }
        if stored_len as u64 + 4 <= opt_lenb && buf.is_some() {
            self.stored_block(buf, last);
        } else if static_lenb == opt_lenb {
            self.send_bits((1 << 1) + last as u32, 3);
            self.compress_block(false);
        } else {
            self.send_bits((2 << 1) + last as u32, 3);
            let (l, d) = (self.l_max, self.d_max);
            self.send_all_trees((l + 1) as usize, (d + 1) as usize, max_blindex + 1);
            self.compress_block(true);
        }
        self.init_block();
        if last {
            self.bi_windup();
        }
    }

    fn tally(&mut self, dist: usize, lc: usize) -> bool {
        self.sym_buf[self.sym_next] = dist as u8;
        self.sym_buf[self.sym_next + 1] = (dist >> 8) as u8;
        self.sym_buf[self.sym_next + 2] = lc as u8;
        self.sym_next += 3;
        if dist == 0 {
            self.dyn_ltree[lc].fc += 1;
        } else {
            let st = statics();
            self.dyn_ltree[st.length_code[lc] as usize + LITERALS + 1].fc += 1;
            self.dyn_dtree[Self::d_code(dist - 1)].fc += 1;
        }
        self.sym_next == self.sym_end
    }

    // ---------------------------------------------------------------- deflate.c
    fn update_hash(&mut self, c: u8) {
        self.ins_h = ((self.ins_h << HASH_SHIFT) ^ c as usize) & HASH_MASK;
    }

    fn insert_string(&mut self, s: usize) -> usize {
        self.update_hash(self.window[s + MIN_MATCH - 1]);
        let h = self.head[self.ins_h];
        self.prev[s & W_MASK] = h;
        self.head[self.ins_h] = s as u16;
        h as usize
    }

    fn slide_hash(&mut self) {
        for p in self.head.iter_mut() {
            let m = *p as usize;
            *p = if m >= W_SIZE { (m - W_SIZE) as u16 } else { 0 };
        }
        for p in self.prev.iter_mut() {
            let m = *p as usize;
            *p = if m >= W_SIZE { (m - W_SIZE) as u16 } else { 0 };
        }
    }

    fn read_buf(&mut self, at: usize, size: usize) -> usize {
        let avail = self.next_in.len() - self.in_pos;
        let len = avail.min(size);
        if len == 0 {
            return 0;
        }
        let src = &self.next_in[self.in_pos..self.in_pos + len];
        self.window[at..at + len].copy_from_slice(src);
        self.adler = adler32(self.adler, src);
        self.in_pos += len;
        len
    }

    fn avail_in(&self) -> usize {
        self.next_in.len() - self.in_pos
    }

    fn fill_window(&mut self) {
        let window_size = 2 * W_SIZE;
        loop {
            let mut more = window_size - self.lookahead - self.strstart;
            if self.strstart >= W_SIZE + MAX_DIST {
                self.window.copy_within(W_SIZE..2 * W_SIZE - more, 0);
                self.match_start = self.match_start.wrapping_sub(W_SIZE);
                self.strstart -= W_SIZE;
                self.block_start -= W_SIZE as i64;
                if self.insert > self.strstart {
                    self.insert = self.strstart;
                }
                self.slide_hash();
                more += W_SIZE;
            }
            if self.avail_in() == 0 {
                break;
            }
            let n = self.read_buf(self.strstart + self.lookahead, more);
            self.lookahead += n;
            if self.lookahead + self.insert >= MIN_MATCH {
                let mut str = self.strstart - self.insert;
                self.ins_h = self.window[str] as usize;
                self.update_hash(self.window[str + 1]);
                while self.insert > 0 {
                    self.update_hash(self.window[str + MIN_MATCH - 1]);
                    self.prev[str & W_MASK] = self.head[self.ins_h];
                    self.head[self.ins_h] = str as u16;
                    str += 1;
                    self.insert -= 1;
                    if self.lookahead + self.insert < MIN_MATCH {
                        break;
                    }
                }
            }
            if !(self.lookahead < MIN_LOOKAHEAD && self.avail_in() != 0) {
                break;
            }
        }
        if self.high_water < window_size {
            let curr = self.strstart + self.lookahead;
            if self.high_water < curr {
                let init = (window_size - curr).min(WIN_INIT);
                self.window[curr..curr + init].fill(0);
                self.high_water = curr + init;
            } else if self.high_water < curr + WIN_INIT {
                let init = (curr + WIN_INIT - self.high_water).min(window_size - self.high_water);
                let hw = self.high_water;
                self.window[hw..hw + init].fill(0);
                self.high_water += init;
            }
        }
    }

    fn longest_match(&mut self, mut cur_match: usize) -> usize {
        let mut chain_length = MAX_CHAIN;
        let scan0 = self.strstart;
        let mut best_len = self.prev_length;
        let mut nice_match = NICE_MATCH;
        let limit = self.strstart.saturating_sub(MAX_DIST);
        let w = &self.window;
        let strend = scan0 + MAX_MATCH;
        let mut scan_end1 = w[scan0 + best_len - 1];
        let mut scan_end = w[scan0 + best_len];
        if self.prev_length >= GOOD_MATCH {
            chain_length >>= 2;
        }
        if nice_match > self.lookahead {
            nice_match = self.lookahead;
        }
        loop {
            let m = cur_match;
            if !(w[m + best_len] != scan_end
                || w[m + best_len - 1] != scan_end1
                || w[m] != w[scan0]
                || w[m + 1] != w[scan0 + 1])
            {
                // C: scan += 2, match++; unrolled 8-comparison `*++scan == *++match ... && scan < strend`.
                // This loop starts at scan0+3 and stops at the first differing byte; if all are equal it
                // ends exactly at strend (256 = 32·8). We find the same position with an 8-byte XOR + trailing_zeros.
                let mut s = strend;
                for j in 0..32 {
                    let o = 3 + 8 * j;
                    let a = u64::from_le_bytes(
                        w[scan0 + o..scan0 + o + 8].try_into().expect("8 bytes"),
                    );
                    let b = u64::from_le_bytes(w[m + o..m + o + 8].try_into().expect("8 bytes"));
                    let x = a ^ b;
                    if x != 0 {
                        s = scan0 + o + (x.trailing_zeros() / 8) as usize;
                        break;
                    }
                }
                let len = MAX_MATCH - (strend - s);
                if len > best_len {
                    self.match_start = cur_match;
                    best_len = len;
                    if len >= nice_match {
                        break;
                    }
                    scan_end1 = w[scan0 + best_len - 1];
                    scan_end = w[scan0 + best_len];
                }
            }
            cur_match = self.prev[cur_match & W_MASK] as usize;
            if cur_match <= limit {
                break;
            }
            chain_length -= 1;
            if chain_length == 0 {
                break;
            }
        }
        if best_len <= self.lookahead {
            best_len
        } else {
            self.lookahead
        }
    }

    /// FLUSH_BLOCK_ONLY
    fn flush_block_only(&mut self, last: bool, out: &mut Out) {
        let buf = if self.block_start >= 0 {
            Some((
                self.block_start as usize,
                (self.strstart as i64 - self.block_start) as usize,
            ))
        } else {
            None
        };
        let stored_len = (self.strstart as i64 - self.block_start) as usize;
        self.tr_flush_block(buf, stored_len, last);
        self.block_start = self.strstart as i64;
        self.flush_pending(out);
    }

    fn deflate_slow(&mut self, flush: i32, out: &mut Out) -> BlockState {
        loop {
            if self.lookahead < MIN_LOOKAHEAD {
                self.fill_window();
                if self.lookahead < MIN_LOOKAHEAD && flush == Z_NO_FLUSH {
                    return BlockState::NeedMore;
                }
                if self.lookahead == 0 {
                    break;
                }
            }
            let mut hash_head = 0;
            if self.lookahead >= MIN_MATCH {
                hash_head = self.insert_string(self.strstart);
            }
            self.prev_length = self.match_length;
            self.prev_match = self.match_start;
            self.match_length = MIN_MATCH - 1;
            if hash_head != 0
                && self.prev_length < MAX_LAZY
                && self.strstart - hash_head <= MAX_DIST
            {
                self.match_length = self.longest_match(hash_head);
                if self.match_length <= 5
                    && self.match_length == MIN_MATCH
                    && self.strstart - self.match_start > TOO_FAR
                {
                    self.match_length = MIN_MATCH - 1;
                }
            }
            if self.prev_length >= MIN_MATCH && self.match_length <= self.prev_length {
                let max_insert = self.strstart + self.lookahead - MIN_MATCH;
                let bflush = self.tally(
                    self.strstart - 1 - self.prev_match,
                    self.prev_length - MIN_MATCH,
                );
                self.lookahead -= self.prev_length - 1;
                self.prev_length -= 2;
                loop {
                    self.strstart += 1;
                    if self.strstart <= max_insert {
                        self.insert_string(self.strstart);
                    }
                    self.prev_length -= 1;
                    if self.prev_length == 0 {
                        break;
                    }
                }
                self.match_available = false;
                self.match_length = MIN_MATCH - 1;
                self.strstart += 1;
                if bflush {
                    self.flush_block_only(false, out);
                    if out.avail() == 0 {
                        return BlockState::NeedMore;
                    }
                }
            } else if self.match_available {
                let c = self.window[self.strstart - 1] as usize;
                let bflush = self.tally(0, c);
                if bflush {
                    self.flush_block_only(false, out);
                }
                self.strstart += 1;
                self.lookahead -= 1;
                if out.avail() == 0 {
                    return BlockState::NeedMore;
                }
            } else {
                self.match_available = true;
                self.strstart += 1;
                self.lookahead -= 1;
            }
        }
        if self.match_available {
            let c = self.window[self.strstart - 1] as usize;
            self.tally(0, c);
            self.match_available = false;
        }
        self.insert = if self.strstart < MIN_MATCH - 1 {
            self.strstart
        } else {
            MIN_MATCH - 1
        };
        if flush == Z_FINISH {
            self.flush_block_only(true, out);
            if out.avail() == 0 {
                return BlockState::FinishStarted;
            }
            return BlockState::FinishDone;
        }
        if self.sym_next != 0 {
            self.flush_block_only(false, out);
            if out.avail() == 0 {
                return BlockState::NeedMore;
            }
        }
        BlockState::BlockDone
    }

    fn flush_pending(&mut self, out: &mut Out) {
        self.bi_flush();
        let n = (self.pending.len() - self.pending_out).min(out.avail());
        if n == 0 {
            return;
        }
        out.buf
            .extend_from_slice(&self.pending[self.pending_out..self.pending_out + n]);
        self.pending_out += n;
        if self.pending_out == self.pending.len() {
            self.pending.clear();
            self.pending_out = 0;
        }
    }

    fn pending_len(&self) -> usize {
        self.pending.len() - self.pending_out
    }

    /// `deflate(strm, flush)`: `input` is fresh input (unconsumed input from the previous call is kept),
    /// `out` takes at most `out.cap` bytes.
    fn deflate(&mut self, flush: i32, out: &mut Out) {
        let rank = |f: i32| f * 2 - if f > 4 { 9 } else { 0 };
        let old_flush = self.last_flush;
        self.last_flush = flush;
        if self.pending_len() != 0 {
            self.flush_pending(out);
            if out.avail() == 0 {
                self.last_flush = -1;
                return;
            }
        } else if self.avail_in() == 0 && rank(flush) <= rank(old_flush) && flush != Z_FINISH {
            return; // Z_BUF_ERROR
        }
        if self.status == 2 && self.avail_in() != 0 {
            return;
        }
        if self.status == 0 {
            let mut header: u32 = (8 + ((W_BITS as u32 - 8) << 4)) << 8;
            header |= 2 << 6;
            header += 31 - (header % 31);
            self.put_byte((header >> 8) as u8);
            self.put_byte(header as u8);
            self.adler = 1;
            self.status = 1;
            self.flush_pending(out);
            if self.pending_len() != 0 {
                self.last_flush = -1;
                return;
            }
        }
        if self.avail_in() != 0 || self.lookahead != 0 || (flush != Z_NO_FLUSH && self.status != 2)
        {
            let bstate = self.deflate_slow(flush, out);
            if bstate == BlockState::FinishStarted || bstate == BlockState::FinishDone {
                self.status = 2;
            }
            if bstate == BlockState::NeedMore || bstate == BlockState::FinishStarted {
                if out.avail() == 0 {
                    self.last_flush = -1;
                }
                return;
            }
            if bstate == BlockState::BlockDone {
                self.stored_block(None, false);
                self.flush_pending(out);
                if out.avail() == 0 {
                    self.last_flush = -1;
                    return;
                }
            }
        }
        if flush != Z_FINISH || self.wrap <= 0 {
            return;
        }
        let a = self.adler;
        self.put_byte((a >> 24) as u8);
        self.put_byte((a >> 16) as u8);
        self.put_byte((a >> 8) as u8);
        self.put_byte(a as u8);
        self.flush_pending(out);
        self.wrap = -self.wrap;
    }
}

struct Out {
    buf: Vec<u8>,
    cap: usize,
}

impl Out {
    fn avail(&self) -> usize {
        self.cap - self.buf.len()
    }
}

fn adler32(adler: u32, buf: &[u8]) -> u32 {
    const BASE: u32 = 65521;
    let mut a = adler & 0xffff;
    let mut b = adler >> 16;
    for chunk in buf.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= BASE;
        b %= BASE;
    }
    (b << 16) | a
}

/// Leptonica `zlibCompress`: 32 KB input chunks, each `deflate` call with a 32 KB output buffer;
/// `Z_SYNC_FLUSH` until the last chunk, then `Z_FINISH`.
pub fn leptonica_compress(data: &[u8]) -> Vec<u8> {
    const BUF: usize = 32768;
    let mut d = Deflate::new();
    let mut result = Vec::with_capacity(data.len() / 2 + 64);
    let mut pos = 0usize;
    loop {
        if d.avail_in() == 0 {
            let k = (data.len() - pos).min(BUF);
            d.next_in = data[pos..pos + k].to_vec();
            d.in_pos = 0;
            pos += k;
        }
        let flush = if pos < data.len() {
            Z_SYNC_FLUSH
        } else {
            Z_FINISH
        };
        let mut out = Out {
            buf: Vec::with_capacity(BUF),
            cap: BUF,
        };
        d.deflate(flush, &mut out);
        result.extend_from_slice(&out.buf);
        if flush == Z_FINISH {
            break;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Comparison against vanilla zlib 1.2.12 outputs (`*.zv`, zcheck.sh / zc_vanilla)
    /// for the `ref/io/render/ztmp/*.bin` inputs.
    #[test]
    fn matches_vanilla_zlib() {
        let d = match std::env::var("TESSEROXIDE_ZLIB_REF") {
            Ok(v) => std::path::PathBuf::from(v),
            Err(_) => crate::testutil::ref_dir()
                .map(|r| r.join("io/render/ztmp"))
                .unwrap_or_default(),
        };
        let dir = std::path::Path::new(&d);
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut n = 0;
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("bin") {
                continue;
            }
            let Ok(want) = std::fs::read(p.with_extension("zv")) else {
                continue;
            };
            let got = leptonica_compress(&std::fs::read(&p).unwrap());
            let pos = got.iter().zip(&want).position(|(a, b)| a != b);
            assert!(
                got == want,
                "{}: size {} / {}, first diff {:?}",
                p.display(),
                got.len(),
                want.len(),
                pos
            );
            n += 1;
        }
        eprintln!("zlib: {n} files identical");
    }

    #[test]
    fn roundtrip() {
        let mut data = Vec::new();
        let mut x = 12345u32;
        for i in 0..200_000u32 {
            x = x.wrapping_mul(1103515245).wrapping_add(12345);
            data.push(if i % 7 < 4 {
                (x >> 16) as u8
            } else {
                b"abcabcabd"[(i % 9) as usize]
            });
        }
        for len in [0, 1, 2, 3, 100, 32768, 32769, 70000, 200_000] {
            let c = leptonica_compress(&data[..len]);
            let d = miniz_oxide::inflate::decompress_to_vec_zlib(&c).unwrap();
            assert_eq!(d, &data[..len], "len {len}");
        }
    }
}
