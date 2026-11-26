// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/ccutil/unicharset.cpp, src/ccutil/unicharmap.cpp
//   (C) Copyright 2006, Google Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! The part of UNICHARSET needed by the dictionary (Trie / user dictionary / pattern) side:
//! the `load_via_fgets` insertion logic (including old_style_included_), `CleanupString`, `encode_string`
//! (UNICHARMAP::minmatch + shortest-first DFS), `step`, `unichar_to_id`, `unichar_insert`,
//! character properties (alpha/lower/upper/digit/punct), direction and mirror.
use std::collections::{HashMap, HashSet};

/// `MAX_NUM_CLASSES` (matchdefs.h): the largest unicharset Tesseract 5.5.4 accepts
pub const MAX_NUM_CLASSES: i64 = i16::MAX as i64;
/// Start of Tesseract 5.5.4's duplicate-unichar message: `fprintf(stderr, "%s:%d unichar %d has a duplicate
/// or empty representation\n", __FILE__, __LINE__, id)`. `__FILE__` as in the Homebrew build of 5.5.4
/// (other builds may print a different path).
pub const DUP_UNICHAR_MSG_PREFIX: &str = "src/ccutil/unicharset.cpp:909 unichar ";

/// `stream >> std::hex >> properties` (`UNICHARSET::load_via_fgets`, unsigned int, classic locale) on one
/// whitespace-delimited token: an optional sign, an optional `0x`/`0X` prefix and the longest run of hex
/// digits. The extraction stops at the first other byte without failing, so the rest of the token is
/// what the following extractions read. Returns (value, bytes consumed); `None` = stream failure (no
/// digit, or a value that does not fit in 32 bits).
pub(crate) fn istream_hex_prefix(tok: &[u8]) -> Option<(u32, usize)> {
    let mut i = 0;
    let neg = match tok.first() {
        Some(b'-') => {
            i = 1;
            true
        }
        Some(b'+') => {
            i = 1;
            false
        }
        _ => false,
    };
    if tok.len() > i + 2
        && tok[i] == b'0'
        && (tok[i + 1] | 0x20) == b'x'
        && tok[i + 2].is_ascii_hexdigit()
    {
        i += 2;
    }
    let start = i;
    while i < tok.len() && tok[i].is_ascii_hexdigit() {
        i += 1;
    }
    if i == start {
        return None;
    }
    let v = u32::from_str_radix(std::str::from_utf8(&tok[start..i]).ok()?, 16).ok()?;
    Some((if neg { v.wrapping_neg() } else { v }, i))
}

pub const INVALID_UNICHAR_ID: i32 = -1;
/// UNICHAR_LEN (unichar.h)
pub const UNICHAR_LEN: usize = 30;

const ISALPHA: u32 = 0x1;
const ISLOWER: u32 = 0x2;
const ISUPPER: u32 = 0x4;
const ISDIGIT: u32 = 0x8;
const ISPUNCT: u32 = 0x10;
/// UNICHARSET::U_RIGHT_TO_LEFT / U_RIGHT_TO_LEFT_ARABIC
const U_RIGHT_TO_LEFT: i32 = 1;
const U_RIGHT_TO_LEFT_ARABIC: i32 = 13;

/// UNICHARSET::kCleanupMaps
const CLEANUP_MAPS: [(&str, &str); 3] = [("\u{0640}", ""), ("\u{fb01}", "fi"), ("\u{fb02}", "fl")];
/// UNICHARSET::kCustomLigatures (id_to_unichar_ext)
const CUSTOM_LIGATURES: [(&str, &str); 5] = [
    ("ct", "\u{E003}"),
    ("ſh", "\u{E006}"),
    ("ſi", "\u{E007}"),
    ("ſl", "\u{E008}"),
    ("ſſ", "\u{E009}"),
];

/// The representation mapping of id_to_unichar_ext: the custom ligatures in the private use area
/// (U+E000..U+F8FF) are resolved from the kCustomLigatures table, the rest are returned as is.
pub fn ext_repr(s: &str) -> &str {
    if let Some(c) = s.chars().next()
        && ('\u{E000}'..='\u{F8FF}').contains(&c)
        && let Some((lig, _)) = CUSTOM_LIGATURES.iter().find(|(_, p)| *p == s)
    {
        return lig;
    }
    s
}

/// UNICHAR::utf8_step
pub fn utf8_step(b: u8) -> usize {
    match b {
        0x00..=0x7f => 1,
        0x80..=0xbf => 0,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 0,
    }
}

/// UNICHARSET::CleanupString
pub fn cleanup_string(s: &[u8]) -> Vec<u8> {
    let mut r = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() && s[i] != 0 {
        match CLEANUP_MAPS
            .iter()
            .find(|(k, _)| s[i..].starts_with(k.as_bytes()))
        {
            Some((k, v)) => {
                r.extend_from_slice(v.as_bytes());
                i += k.len();
            }
            None => {
                r.push(s[i]);
                i += 1;
            }
        }
    }
    r
}

#[derive(Clone, Debug)]
pub struct UnicharsetExt {
    /// id -> representation (byte string; id 0 = " ")
    pub reps: Vec<Vec<u8>>,
    props: Vec<u32>,
    direction: Vec<i32>,
    mirror: Vec<i32>,
    /// UNICHARMAP: representation -> id
    ids: HashMap<Vec<u8>, i32>,
    /// UNICHARMAP nodes: all prefixes of the registered representations (for minmatch)
    prefixes: HashSet<Vec<u8>>,
    old_style_included: bool,
}

impl UnicharsetExt {
    fn empty() -> Self {
        UnicharsetExt {
            reps: vec![],
            props: vec![],
            direction: vec![],
            mirror: vec![],
            ids: HashMap::new(),
            prefixes: HashSet::new(),
            old_style_included: false,
        }
    }

    /// UNICHARSET::load_via_fgets (only the fields needed for the dictionary).
    pub fn parse(text: &[u8]) -> Result<Self, String> {
        let mut us = Self::empty();
        let mut lines = text.split(|&b| b == b'\n');
        let first = lines.next().ok_or("empty unicharset")?;
        let n: i64 = String::from_utf8_lossy(first)
            .trim()
            .parse()
            .map_err(|_| "unicharset size")?;
        // 5.5.4: a size <= 0 is rejected; a size above MAX_NUM_CLASSES (legacy classifier arrays) too
        if n <= 0 {
            return Err(format!("unicharset size {n}"));
        }
        if n > MAX_NUM_CLASSES {
            return Err(format!(
                "Error: unicharset has {n} characters, more than MAX_NUM_CLASSES {MAX_NUM_CLASSES}"
            ));
        }
        let n = n as usize;
        for id in 0..n {
            let l = lines.next().ok_or("truncated unicharset")?;
            let mut toks: Vec<&[u8]> = l
                .split(|b| b.is_ascii_whitespace())
                .filter(|t| !t.is_empty())
                .collect();
            if toks.len() < 2 {
                return Err(format!("unicharset line {id}"));
            }
            let uni = toks[0];
            let (props, used) = istream_hex_prefix(toks[1]).ok_or("unicharset property")?;
            // the unread rest of the properties token is what the next extraction reads
            if used < toks[1].len() {
                let rest = &toks[1][used..];
                toks.insert(2, rest);
            }
            let num = |i: usize| -> Option<i64> {
                toks.get(i)
                    .and_then(|t| String::from_utf8_lossy(t).parse::<i64>().ok())
            };
            // Full form: "<uni> <props> a,b,c,d,e,f,g,h,i,j <script> <other_case> <direction> <mirror> [normed]"
            // Short forms: "<uni> <props> a,b,c,d <script> <other_case> <direction> <mirror>" or "<uni> <props> <script> [other_case]"
            let (mut direction, mut mirror) = (0i64, n as i64);
            // `stream >> min_bottom >> c1 ...` fails unless the field starts like a number (then every
            // comma form fails and only the script is read)
            if toks.len() > 2
                && toks[2].contains(&b',')
                && toks[2]
                    .first()
                    .is_some_and(|&b| b.is_ascii_digit() || b == b'-' || b == b'+')
            {
                let commas = toks[2].iter().filter(|&&b| b == b',').count();
                if (commas == 9 || commas == 3)
                    && toks.len() >= 7
                    && let (Some(d), Some(m)) = (num(5), num(6))
                {
                    direction = d;
                    mirror = m;
                }
            }
            if uni == b"NULL" {
                us.unichar_insert(b" ", false);
            } else {
                us.unichar_insert_backwards_compatible(uni);
            }
            // 5.5.4: a duplicate or empty representation makes the insert a no-op -> the file is rejected
            if us.reps.len() != id + 1 {
                return Err(format!(
                    "{DUP_UNICHAR_MSG_PREFIX}{id} has a duplicate or empty representation"
                ));
            }
            // set_* calls are made by id
            if us.props.len() <= id {
                us.props.resize(id + 1, 0);
                us.direction.resize(id + 1, 0);
                us.mirror.resize(id + 1, 0);
            }
            us.props[id] = props;
            us.direction[id] = direction as i32;
            us.mirror[id] = if mirror < n as i64 && mirror >= 0 {
                mirror as i32
            } else {
                id as i32
            };
        }
        Ok(us)
    }

    pub fn len(&self) -> usize {
        self.reps.len()
    }
    pub fn is_empty(&self) -> bool {
        self.reps.is_empty()
    }
    #[inline]
    fn prop(&self, id: i32) -> u32 {
        if id >= 0 {
            self.props.get(id as usize).copied().unwrap_or(0)
        } else {
            0
        }
    }
    pub fn is_alpha(&self, id: i32) -> bool {
        self.prop(id) & ISALPHA != 0
    }
    pub fn is_lower(&self, id: i32) -> bool {
        self.prop(id) & ISLOWER != 0
    }
    pub fn is_upper(&self, id: i32) -> bool {
        self.prop(id) & ISUPPER != 0
    }
    pub fn is_digit(&self, id: i32) -> bool {
        self.prop(id) & ISDIGIT != 0
    }
    pub fn is_punctuation(&self, id: i32) -> bool {
        self.prop(id) & ISPUNCT != 0
    }
    pub fn mirror(&self, id: i32) -> i32 {
        self.mirror.get(id as usize).copied().unwrap_or(id)
    }
    /// UNICHARSET::get_direction (undefined id: 0 = U_LEFT_TO_RIGHT)
    pub fn direction(&self, id: i32) -> i32 {
        if id >= 0 {
            self.direction.get(id as usize).copied().unwrap_or(0)
        } else {
            0
        }
    }
    pub fn is_rtl(&self, id: i32) -> bool {
        let d = self.direction.get(id as usize).copied().unwrap_or(0);
        d == U_RIGHT_TO_LEFT || d == U_RIGHT_TO_LEFT_ARABIC
    }

    /// UNICHARSET::id_to_unichar_ext
    pub fn id_to_unichar_ext(&self, id: i32) -> &str {
        if id < 0 || id as usize >= self.reps.len() {
            return "";
        }
        ext_repr(std::str::from_utf8(&self.reps[id as usize]).unwrap_or(""))
    }

    /// UNICHARMAP::contains(str, length)
    fn contains(&self, s: &[u8]) -> bool {
        !s.is_empty() && s[0] != 0 && s.len() <= UNICHAR_LEN && self.ids.contains_key(s)
    }
    /// UNICHARMAP::minmatch
    fn minmatch(&self, s: &[u8]) -> usize {
        let mut i = 0;
        while i < s.len() && s[i] != 0 {
            if !self.prefixes.contains(&s[..=i]) {
                return 0;
            }
            if self.ids.contains_key(&s[..=i]) {
                return i + 1;
            }
            i += 1;
        }
        0
    }

    /// UNICHARSET::unichar_to_id(str, length)
    pub fn unichar_to_id(&self, s: &[u8]) -> i32 {
        if s.is_empty() || s.len() > UNICHAR_LEN {
            return INVALID_UNICHAR_ID;
        }
        let cleaned = if self.old_style_included {
            s.to_vec()
        } else {
            cleanup_string(s)
        };
        if self.contains(&cleaned) {
            self.ids[&cleaned]
        } else {
            INVALID_UNICHAR_ID
        }
    }

    /// UNICHARSET::encode_string (recursive, shortest match first DFS) + failed-position memo.
    ///
    /// The memo does not change the result: if a search starting at an `idx` completes (without encoding the whole string)
    /// the farthest position that search reached has already been recorded in `best_total` (`best_total` only increases); a same
    /// search from after `idx` visits the same positions, and since none of them is `> best_total` it cannot change the best
    /// encoding and cannot reach full success either, i.e. it is side-effect free and can be skipped. Tesseract's
    /// memo-less search is exponential on ambiguous unicharsets (fuzz: min/unicharset-{6,7,8}.bin); with this
    /// every position is opened at most once. `dead[i]`: the search from `i` completed and failed.
    #[allow(clippy::too_many_arguments)]
    fn encode_rec(
        &self,
        s: &[u8],
        idx: usize,
        enc: &mut Vec<i32>,
        lens: &mut Vec<u8>,
        best_total: &mut usize,
        best_enc: &mut Vec<i32>,
        best_lens: &mut Vec<u8>,
        dead: &mut [bool],
    ) {
        let n = s.len();
        if dead[idx] {
            return;
        }
        if idx > *best_total {
            *best_total = idx;
            best_enc.clone_from(enc);
            best_lens.clone_from(lens);
        }
        if idx == n {
            return;
        }
        let enc_index = enc.len();
        let mut length = self.minmatch(&s[idx..]);
        if length == 0 || idx + length > n {
            dead[idx] = true;
            return;
        }
        loop {
            if self.contains(&s[idx..idx + length]) {
                enc.push(self.ids[&s[idx..idx + length]]);
                lens.push(length as u8);
                self.encode_rec(
                    s,
                    idx + length,
                    enc,
                    lens,
                    best_total,
                    best_enc,
                    best_lens,
                    dead,
                );
                if *best_total == n {
                    return;
                }
                enc.truncate(enc_index);
                lens.truncate(enc_index);
            }
            let mut step = utf8_step(s.get(idx + length).copied().unwrap_or(0));
            if step == 0 {
                step = 1;
            }
            length += step;
            if !(length <= UNICHAR_LEN && idx + length <= n) {
                break;
            }
        }
        dead[idx] = true;
    }

    /// The original memo-less search (tests only: to prove equality with the memoized version).
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn encode_rec_plain(
        &self,
        s: &[u8],
        idx: usize,
        enc: &mut Vec<i32>,
        lens: &mut Vec<u8>,
        best_total: &mut usize,
        best_enc: &mut Vec<i32>,
        best_lens: &mut Vec<u8>,
        budget: &mut u64,
    ) -> bool {
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        let n = s.len();
        if idx > *best_total {
            *best_total = idx;
            best_enc.clone_from(enc);
            best_lens.clone_from(lens);
        }
        if idx == n {
            return true;
        }
        let enc_index = enc.len();
        let mut length = self.minmatch(&s[idx..]);
        if length == 0 || idx + length > n {
            return true;
        }
        loop {
            if self.contains(&s[idx..idx + length]) {
                enc.push(self.ids[&s[idx..idx + length]]);
                lens.push(length as u8);
                if !self.encode_rec_plain(
                    s,
                    idx + length,
                    enc,
                    lens,
                    best_total,
                    best_enc,
                    best_lens,
                    budget,
                ) {
                    return false;
                }
                if *best_total == n {
                    return true;
                }
                enc.truncate(enc_index);
                lens.truncate(enc_index);
            }
            let mut step = utf8_step(s.get(idx + length).copied().unwrap_or(0));
            if step == 0 {
                step = 1;
            }
            length += step;
            if !(length <= UNICHAR_LEN && idx + length <= n) {
                break;
            }
        }
        true
    }

    /// The memo-less version of `encode_string`; `None` if it does not finish within `budget` steps.
    #[cfg(test)]
    pub(crate) fn encode_string_plain(
        &self,
        s: &[u8],
        mut budget: u64,
    ) -> Option<(bool, Vec<i32>, Vec<u8>)> {
        let n = s.iter().position(|&b| b == 0).unwrap_or(s.len());
        let s = &s[..n];
        let (mut enc, mut lens, mut best_enc, mut best_lens) = (vec![], vec![], vec![], vec![]);
        let mut pos = 0usize;
        if !s.is_empty()
            && !self.encode_rec_plain(
                s,
                0,
                &mut enc,
                &mut lens,
                &mut pos,
                &mut best_enc,
                &mut best_lens,
                &mut budget,
            )
        {
            return None;
        }
        Some((pos == s.len(), best_enc, best_lens))
    }

    /// UNICHARSET::encode_string(str, give_up_on_failure=true, ...): (perfect or not, ids, byte lengths)
    pub fn encode_string(&self, s: &[u8]) -> (bool, Vec<i32>, Vec<u8>) {
        let n = s.iter().position(|&b| b == 0).unwrap_or(s.len());
        let s = &s[..n];
        let (mut enc, mut lens, mut best_enc, mut best_lens) = (vec![], vec![], vec![], vec![]);
        let mut pos = 0usize;
        if !s.is_empty() {
            let mut dead = vec![false; n + 1];
            self.encode_rec(
                s,
                0,
                &mut enc,
                &mut lens,
                &mut pos,
                &mut best_enc,
                &mut best_lens,
                &mut dead,
            );
        }
        (pos == s.len(), best_enc, best_lens)
    }

    /// UNICHARSET::encode_string(str, give_up_on_failure=false, ...): an unmatched UTF-8 character is
    /// skipped as INVALID_UNICHAR_ID and encoding continues.
    pub fn encode_string_lossy(&self, s: &[u8]) -> Vec<i32> {
        let n = s.iter().position(|&b| b == 0).unwrap_or(s.len());
        let s = &s[..n];
        let (mut enc, mut lens, mut best_enc, mut best_lens) = (vec![], vec![], vec![], vec![]);
        let mut pos = 0usize;
        // The failed-position memo is also valid across rounds: every failed position stays behind the farthest
        // position reached in that round (`pos`), and a new round starts beyond `pos`.
        let mut dead = vec![false; n + 1];
        while pos < n {
            self.encode_rec(
                s,
                pos,
                &mut enc,
                &mut lens,
                &mut pos,
                &mut best_enc,
                &mut best_lens,
                &mut dead,
            );
            if pos < n {
                let mut step = utf8_step(s[pos]);
                if step == 0 {
                    step = 1;
                }
                best_enc.push(INVALID_UNICHAR_ID);
                best_lens.push(step as u8);
                pos += step;
                enc.clone_from(&best_enc);
                lens.clone_from(&best_lens);
            }
        }
        best_enc
    }

    /// UNICHARSET::set_black_and_whitelist -> an `enabled` mask per unichar id.
    /// An empty whitelist leaves everything enabled; a blacklist disables; unblacklist re-enables.
    pub fn black_and_whitelist_mask(
        &self,
        blacklist: &str,
        whitelist: &str,
        unblacklist: &str,
    ) -> Vec<bool> {
        let def_enabled = whitelist.is_empty();
        let mut m = vec![def_enabled; self.len()];
        let mut apply = |list: &str, v: bool| {
            if list.is_empty() {
                return;
            }
            for id in self.encode_string_lossy(list.as_bytes()) {
                if id != INVALID_UNICHAR_ID && (id as usize) < m.len() {
                    m[id as usize] = v;
                }
            }
        };
        apply(whitelist, true);
        apply(blacklist, false);
        apply(unblacklist, true);
        m
    }

    /// UNICHARSET::step
    pub fn step(&self, s: &[u8]) -> usize {
        let (_, enc, lens) = self.encode_string(s);
        if enc.is_empty() || enc[0] == INVALID_UNICHAR_ID {
            0
        } else {
            lens[0] as usize
        }
    }

    /// UNICHARSET::unichar_insert
    pub fn unichar_insert(&mut self, repr: &[u8], old_style: bool) {
        if old_style {
            self.old_style_included = true;
        }
        let cleaned = if self.old_style_included {
            repr.to_vec()
        } else {
            cleanup_string(repr)
        };
        if cleaned.is_empty() || self.contains(&cleaned) {
            return;
        }
        if !self.old_style_included && self.encode_string(&cleaned).0 {
            return;
        }
        let mut rep = cleaned;
        rep.truncate(UNICHAR_LEN);
        let id = self.reps.len() as i32;
        for i in 1..=rep.len() {
            self.prefixes.insert(rep[..i].to_vec());
        }
        self.ids.insert(rep.clone(), id);
        self.reps.push(rep);
        self.props.push(0);
        self.direction.push(0);
        self.mirror.push(id);
    }

    /// UNICHARSET::unichar_insert_backwards_compatible
    fn unichar_insert_backwards_compatible(&mut self, repr: &[u8]) {
        let cleaned = cleanup_string(repr);
        if cleaned != repr {
            self.unichar_insert(repr, true);
        } else {
            let old = self.len();
            self.unichar_insert(repr, false);
            if self.len() == old {
                self.unichar_insert(repr, true);
            }
        }
    }

    /// WERD_CHOICE(const char*, const UNICHARSET&): CleanupString + encode_string; an empty word if it fails.
    pub fn encode_word(&self, s: &[u8]) -> Vec<i32> {
        let cleaned = cleanup_string(s);
        let (ok, enc, _) = self.encode_string(&cleaned);
        if ok { enc } else { vec![] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn us(lines: &[&str]) -> UnicharsetExt {
        let mut t = format!("{}\n", lines.len() + 1);
        t.push_str("NULL 0 Common 0\n");
        for l in lines {
            t.push_str(l);
            t.push('\n');
        }
        UnicharsetExt::parse(t.as_bytes()).unwrap()
    }
    #[test]
    fn parse_rejects_like_5_5_4() {
        let e = UnicharsetExt::parse(b"3\nNULL 0 Common 0\na 3 Latin 1\na 3 Latin 2\n")
            .err()
            .unwrap();
        assert_eq!(
            e,
            "src/ccutil/unicharset.cpp:909 unichar 2 has a duplicate or empty representation"
        );
        let e = UnicharsetExt::parse(b"40000\nNULL 0 Common 0\n")
            .err()
            .unwrap();
        assert_eq!(
            e,
            "Error: unicharset has 40000 characters, more than MAX_NUM_CLASSES 32767"
        );
        assert!(UnicharsetExt::parse(b"0\n").is_err());
        assert!(UnicharsetExt::parse(b"-2\n").is_err());
        assert!(crate::model::tesseract_load_message(&e).is_some());
    }
    /// `stream >> std::hex >> properties` stops at garbage inside the token (a random-mutation case:
    /// `E 5\xa80,255,...`): properties 5, every comma form fails, the rest is read as the script, and
    /// direction/mirror keep their defaults.
    #[test]
    fn parse_properties_like_istream() {
        assert_eq!(istream_hex_prefix(b"5\xa80,255"), Some((5, 1)));
        assert_eq!(istream_hex_prefix(b"0x1f"), Some((0x1f, 4)));
        assert_eq!(istream_hex_prefix(b"-1"), Some((u32::MAX, 2)));
        assert_eq!(istream_hex_prefix(b"\xa85"), None);
        assert_eq!(istream_hex_prefix(b"123456789"), None);
        let t = b"3\nNULL 0 Common 0\nE 5\xa80,255,0,255,0,0,0,0,0,0 Latin 1 1 2 E\nF 3 0,255,0,255,0,0,0,0,0,0 Latin 2 1 1 F\n";
        let u = UnicharsetExt::parse(t).unwrap();
        assert_eq!(u.len(), 3);
        assert!(u.is_alpha(1) && !u.is_lower(1) && u.is_upper(1));
        assert_eq!((u.direction(1), u.mirror(1)), (0, 1));
        assert_eq!((u.direction(2), u.mirror(2)), (1, 1));
        let m = crate::model::Unicharset::parse(&String::from_utf8_lossy(t)).unwrap();
        assert_eq!(
            m.scripts().collect::<Vec<_>>(),
            ["Common", "\u{fffd}0,255,0,255,0,0,0,0,0,0", "Latin"]
        );
    }
    #[test]
    fn encode_shortest_first() {
        let u = us(&[
            "a 3 0,255,0,255,0,0,0,0,0,0 Latin 1 0 1 a",
            "b 3 0,255,0,255,0,0,0,0,0,0 Latin 2 0 2 b",
            "ab 3 0,255,0,255,0,0,0,0,0,0 Latin 3 0 3 ab",
        ]);
        // "ab" is added through the old_style path because it can be encoded as a+b at registration time
        assert_eq!(u.len(), 4);
        assert!(u.old_style_included);
        let (ok, enc, lens) = u.encode_string(b"abab");
        assert!(ok);
        assert_eq!(enc, vec![1, 2, 1, 2]);
        assert_eq!(lens, vec![1, 1, 1, 1]);
        let (ok, enc, _) = u.encode_string(b"abx");
        assert!(!ok);
        assert_eq!(enc, vec![1, 2]);
        assert_eq!(u.step(b"xa"), 0);
        assert_eq!(u.unichar_to_id(b"ab"), 3);
        assert!(u.is_alpha(1) && u.is_lower(1) && !u.is_digit(1));
    }
    #[test]
    fn lossy_and_whitelist() {
        let u = us(&[
            "a 3 0,255,0,255,0,0,0,0,0,0 Latin 1 0 1 a",
            "b 3 0,255,0,255,0,0,0,0,0,0 Latin 2 0 2 b",
        ]);
        assert_eq!(
            u.encode_string_lossy("axbé".as_bytes()),
            vec![1, INVALID_UNICHAR_ID, 2, INVALID_UNICHAR_ID]
        );
        assert_eq!(u.black_and_whitelist_mask("", "", ""), vec![true; 3]);
        assert_eq!(
            u.black_and_whitelist_mask("", "b", ""),
            vec![false, false, true]
        );
        assert_eq!(
            u.black_and_whitelist_mask("ab", "", "a"),
            vec![true, true, false]
        );
    }
    #[test]
    fn cleanup() {
        assert_eq!(
            cleanup_string("\u{fb01}x\u{0640}".as_bytes()),
            b"fix".to_vec()
        );
    }

    /// Deterministic LCG (for the tests).
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    /// The memo-less version of `encode_string_lossy` (the Tesseract loop as is).
    fn lossy_plain(u: &UnicharsetExt, s: &[u8], mut budget: u64) -> Option<Vec<i32>> {
        let n = s.len();
        let (mut enc, mut lens, mut best_enc, mut best_lens) = (vec![], vec![], vec![], vec![]);
        let mut pos = 0usize;
        while pos < n {
            if !u.encode_rec_plain(
                s,
                pos,
                &mut enc,
                &mut lens,
                &mut pos,
                &mut best_enc,
                &mut best_lens,
                &mut budget,
            ) {
                return None;
            }
            if pos < n {
                let step = utf8_step(s[pos]).max(1);
                best_enc.push(INVALID_UNICHAR_ID);
                best_lens.push(step as u8);
                pos += step;
                enc.clone_from(&best_enc);
                lens.clone_from(&best_lens);
            }
        }
        Some(best_enc)
    }

    /// The memoized and memo-less searches give the same result (not compared if the memo-less one exceeds its budget).
    fn check_same(u: &UnicharsetExt, s: &[u8]) -> bool {
        let lossy = lossy_plain(u, s, 2_000_000);
        if let Some(l) = &lossy {
            assert_eq!(
                &u.encode_string_lossy(s),
                l,
                "{:?}",
                String::from_utf8_lossy(s)
            );
        }
        match u.encode_string_plain(s, 2_000_000) {
            Some(plain) => {
                assert_eq!(
                    u.encode_string(s),
                    plain,
                    "{:?}",
                    String::from_utf8_lossy(s)
                );
                lossy.is_some()
            }
            None => false,
        }
    }

    /// Random strings over ambiguous, fake unicharsets (a, aa, aaa, ... and prefixes with b).
    #[test]
    fn encode_memo_equals_plain_ambiguous() {
        let mut r = Lcg(7);
        let mut compared = 0;
        for round in 0..200 {
            let alphabet = [b'a', b'b', b'c'];
            let mut lines = vec![];
            for _ in 0..(3 + r.below(12)) {
                let len = 1 + r.below(5);
                let rep: String = (0..len)
                    .map(|_| alphabet[r.below(if round % 2 == 0 { 2 } else { 3 })] as char)
                    .collect();
                // duplicate representations make Tesseract 5.5.4 (and `parse`) reject the unicharset
                let line = format!("{rep} 0");
                if !lines.contains(&line) {
                    lines.push(line);
                }
            }
            let refs: Vec<&str> = lines.iter().map(|s| s.as_str()).collect();
            let u = us(&refs);
            for _ in 0..30 {
                let len = r.below(40);
                let s: Vec<u8> = (0..len).map(|_| alphabet[r.below(3)]).collect();
                compared += check_same(&u, &s) as usize;
            }
        }
        assert!(compared > 5000, "{compared}");
        // like min/unicharset-7: repetition of a single character and only even-length inputs -> exponential
        let u = us(&["[[ 0", "[[[[ 0", "[[[[[[ 0"]);
        let s = vec![b'['; 2001];
        let (ok, enc, _) = u.encode_string(&s);
        assert!(!ok);
        assert_eq!(enc.len(), 1000);
        assert_eq!(u.encode_string_lossy(&s).len(), 1001);
    }

    /// LSTM unicharsets of real models (TESSEROXIDE_QA/tessdata/{fast,best}, including script/): for strings built
    /// from the representations and random bytes, memoized result = memo-less result.
    #[test]
    fn encode_memo_equals_plain_real_unicharsets() {
        let Ok(qa) = std::env::var("TESSEROXIDE_QA") else {
            eprintln!("TESSEROXIDE_QA not set, skipped");
            return;
        };
        let mut files = vec![];
        for kind in ["fast", "best"] {
            for sub in ["", "script"] {
                let d = std::path::Path::new(&qa)
                    .join("tessdata")
                    .join(kind)
                    .join(sub);
                if let Ok(rd) = std::fs::read_dir(&d) {
                    files.extend(
                        rd.filter_map(|e| e.ok())
                            .map(|e| e.path())
                            .filter(|p| p.extension().is_some_and(|x| x == "traineddata")),
                    );
                }
            }
        }
        files.sort();
        let mut r = Lcg(11);
        let (mut models, mut compared) = (0, 0);
        for f in &files {
            let Ok(bytes) = std::fs::read(f) else {
                continue;
            };
            let Ok(comps) = crate::model::split_traineddata(&bytes) else {
                continue;
            };
            let Some(Some(us_bytes)) = comps.get(crate::model::TESSDATA_LSTM_UNICHARSET) else {
                continue;
            };
            let u = UnicharsetExt::parse(us_bytes).unwrap();
            models += 1;
            for _ in 0..300 {
                let mut s = vec![];
                for _ in 0..(1 + r.below(12)) {
                    if r.below(10) == 0 {
                        s.push(r.below(256) as u8);
                    } else {
                        s.extend_from_slice(&u.reps[r.below(u.len())]);
                    }
                }
                if s.contains(&0) {
                    continue;
                }
                compared += check_same(&u, &s) as usize;
            }
        }
        eprintln!("{models} models, {compared} strings compared");
        assert!(models > 0);
    }
}
