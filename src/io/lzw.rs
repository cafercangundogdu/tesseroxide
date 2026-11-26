// Derived from libtiff 4.7.2 (https://libtiff.gitlab.io/libtiff/),
// libtiff license and the BSD-style notice of tif_lzw.c: libtiff/tif_lzw.c
//   Copyright (c) 1988-1997 Sam Leffler
//   Copyright (c) 1991-1997 Silicon Graphics, Inc.
//   Copyright (c) 2022 Even Rouault
//   Copyright (c) 1985, 1986 The Regents of the University of California.
//   All rights reserved.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 4.

//! TIFF LZW decoder: libtiff 4.7.2 `tif_lzw.c` semantics (`LZWDecode` + the old-style `LZWDecodeCompat`).
//!
//! [`decode`] decodes one whole strip (libtiff calls the decoder per scanline for `TIFFReadScanline` and once
//! per strip for `TIFFReadRGBAImage`; the outcome is the same because the decoder keeps its state between calls
//! and only fails where the strip data fails). Error behaviour is libtiff's:
//! - the code stream must start with CLEAR; a code that is not yet in the table, running out of bits before EOI
//!   ("not terminated with EOI") or an EOI before the output is full fails, and the rest of the output is zeroed
//!   (`LZWDecode`); the compat decoder leaves the rest untouched;
//! - the table can hold 4096 + 1024 entries without a CLEAR (`CSIZE`); one more entry wraps the free pointer and
//!   the next regular code fails.
//!
//! Fast path: instead of walking libtiff's prefix chains, every table entry records where its string already
//! appears in the output (the previous code's string followed by one byte), so a code is a single forward copy
//! (byte-identical result).

/// `CSIZE` (with `LZW_COMPAT`): MAXCODE(BITS_MAX) + 1024
const CSIZE: usize = 4095 + 1024;
const CODE_CLEAR: u32 = 256;
const CODE_EOI: u32 = 257;
const CODE_FIRST: i32 = 258;
const BITS_MIN: u32 = 9;
const BITS_MAX: u32 = 12;

/// libtiff `LZWPreDecode`: old-style (LSB-first, "compat") codes if the strip starts with 0x00 and an odd byte.
pub(super) fn is_compat(src: &[u8]) -> bool {
    src.len() >= 2 && src[0] == 0 && src[1] & 1 != 0
}

/// Decoding failed (libtiff returns 0). `out` holds what libtiff leaves there.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Fail;

/// Decodes a strip with new-style codes (`LZWDecode`) into `out` (its full length is requested).
pub(super) fn decode(src: &[u8], out: &mut [u8]) -> Result<(), Fail> {
    let occ = out.len();
    if occ == 0 {
        return Ok(());
    }
    // table: string position in the output and length per code (codes < 256 are single bytes)
    let mut pos = vec![0u32; CSIZE];
    let mut len = vec![0u32; CSIZE];
    let total_bits = src.len() as u64 * 8;
    let mut bitpos: u64 = 0;
    let mut nbits = BITS_MIN;
    let mut maxcode: i32 = (1 << BITS_MIN) - 2; // dec_maxcodep = codetab + nbitsmask - 1
    let mut free_ent: i32 = -1; // dec_free_entp = codetab - 1 (a CLEAR must come first)
    // previous code's string in the output (libtiff `oldcodep`)
    let (mut prev_pos, mut prev_len) = (0usize, 1usize);
    let mut op = 0usize;

    // next `nbits` bits, MSB first; None = fewer bits left than a code ("not terminated with EOI")
    let next = |bitpos: &mut u64, nbits: u32| -> Option<u32> {
        if *bitpos + nbits as u64 > total_bits {
            return None;
        }
        let byte = (*bitpos >> 3) as usize;
        let sh = (*bitpos & 7) as u32;
        let word = if byte + 4 <= src.len() {
            u32::from_be_bytes([src[byte], src[byte + 1], src[byte + 2], src[byte + 3]])
        } else {
            let mut b = [0u8; 4];
            b[..src.len() - byte].copy_from_slice(&src[byte..]);
            u32::from_be_bytes(b)
        };
        *bitpos += nbits as u64;
        Some((word << sh) >> (32 - nbits))
    };
    let fail = |out: &mut [u8], op: usize| -> Result<(), Fail> {
        out[op..].fill(0);
        Err(Fail)
    };

    loop {
        let Some(code) = next(&mut bitpos, nbits) else {
            return fail(out, op);
        };
        if code == CODE_CLEAR {
            free_ent = CODE_FIRST;
            nbits = BITS_MIN;
            maxcode = (1 << BITS_MIN) - 2;
            let code = loop {
                let Some(c) = next(&mut bitpos, nbits) else {
                    return fail(out, op);
                };
                if c != CODE_CLEAR {
                    break c;
                }
            };
            if code == CODE_EOI {
                break;
            }
            if code > CODE_EOI {
                return fail(out, op); // "Using code not yet in table"
            }
            out[op] = code as u8;
            (prev_pos, prev_len) = (op, 1);
            op += 1;
            if op == occ {
                return Ok(());
            }
            continue;
        }
        if code == CODE_EOI {
            break;
        }
        // a code past the free entry is not in the table yet ("Using code not yet in table"); the free entry
        // itself is the one being defined (KwKwK). Nothing is valid while the free pointer is wrapped.
        let ci = code as i32;
        if ci > free_ent || free_ent < 0 {
            return fail(out, op);
        }
        // new entry: previous string + first byte of this code's string (the byte after the previous string)
        let fe = free_ent as usize;
        pos[fe] = prev_pos as u32;
        len[fe] = prev_len as u32 + 1;
        free_ent += 1;
        if free_ent > maxcode {
            nbits = (nbits + 1).min(BITS_MAX);
            maxcode = (1 << nbits) - 2;
            if free_ent as usize >= CSIZE {
                free_ent = -1;
            }
        }
        if code < 256 {
            out[op] = code as u8;
            (prev_pos, prev_len) = (op, 1);
            op += 1;
        } else {
            let (p, l) = (pos[code as usize] as usize, len[code as usize] as usize);
            let n = l.min(occ - op);
            // The string is out[p..p + l]. Only the entry defined just now (KwKwK) is not complete yet: it ends with
            // its own first byte, one past the current output position.
            let kwkwk = p + l > op;
            if n <= 16 && op + 16 <= occ {
                // one 16-byte copy; the bytes past `n` are overwritten later (the output is sequential)
                let tmp: [u8; 16] = out[p..p + 16].try_into().unwrap();
                out[op..op + 16].copy_from_slice(&tmp);
            } else {
                let m = if kwkwk { n.min(l - 1) } else { n };
                out.copy_within(p..p + m, op);
            }
            if kwkwk && n == l {
                out[op + l - 1] = out[p];
            }
            (prev_pos, prev_len) = (op, l);
            op += n;
        }
        if op == occ {
            return Ok(());
        }
    }
    // EOI before the output is full: "Not enough data at scanline"
    if op < occ {
        return fail(out, op);
    }
    Ok(())
}

/// `LZWDecodeCompat` (old-style LSB-first codes, no early code-width change) for a whole strip. On failure the
/// part of `out` that was not written keeps its previous content (libtiff does not clear it).
pub(super) fn decode_compat(src: &[u8], out: &mut [u8]) -> Result<(), Fail> {
    // code table: next (-1 = NULL), length, value, firstchar (dec_codetab)
    let mut next = vec![-1i32; CSIZE];
    let mut length = vec![0u16; CSIZE];
    let mut value = vec![0u8; CSIZE];
    let mut first = vec![0u8; CSIZE];
    for c in 0..256 {
        length[c] = 1;
        value[c] = c as u8;
        first[c] = c as u8;
    }
    let occ0 = out.len();
    let mut occ = occ0;
    let mut op = 0usize;
    let mut bitsleft: u64 = src.len() as u64 * 8;
    let mut bp = 0usize;
    let mut nbits = BITS_MIN;
    let mut nbitsmask: u32 = (1 << BITS_MIN) - 1;
    let mut nextdata: u64 = 0;
    let mut nextbits: u32 = 0;
    let mut free_ent: i32 = -1;
    let mut maxcode: i32 = nbitsmask as i32 - 1;
    let mut old: i32 = 0;
    let byte = |i: usize| src.get(i).copied().unwrap_or(0) as u64;
    // NextCode + GetNextCodeCompat
    let mut next_code =
        |bp: &mut usize, nextdata: &mut u64, nextbits: &mut u32, nbits: u32, mask: u32| -> u32 {
            if bitsleft < nbits as u64 {
                return CODE_EOI; // "not terminated with EOI code" (warning)
            }
            *nextdata |= byte(*bp) << *nextbits;
            *bp += 1;
            *nextbits += 8;
            if *nextbits < nbits {
                *nextdata |= byte(*bp) << *nextbits;
                *bp += 1;
                *nextbits += 8;
            }
            let code = (*nextdata & mask as u64) as u32;
            *nextdata >>= nbits;
            *nextbits -= nbits;
            bitsleft -= nbits as u64;
            code
        };
    while occ > 0 {
        let mut code = next_code(&mut bp, &mut nextdata, &mut nextbits, nbits, nbitsmask);
        if code == CODE_EOI {
            break;
        }
        if code == CODE_CLEAR {
            loop {
                free_ent = CODE_FIRST;
                for i in CODE_FIRST as usize..CSIZE {
                    next[i] = -1;
                    length[i] = 0;
                    value[i] = 0;
                    first[i] = 0;
                }
                nbits = BITS_MIN;
                nbitsmask = (1 << BITS_MIN) - 1;
                maxcode = nbitsmask as i32;
                code = next_code(&mut bp, &mut nextdata, &mut nextbits, nbits, nbitsmask);
                if code != CODE_CLEAR {
                    break;
                }
            }
            if code == CODE_EOI {
                break;
            }
            if code > CODE_CLEAR {
                return Err(Fail); // "Corrupted LZW table"
            }
            out[op] = code as u8;
            op += 1;
            occ -= 1;
            old = code as i32;
            continue;
        }
        let c = code as usize;
        if free_ent < 0 || free_ent as usize >= CSIZE {
            return Err(Fail);
        }
        let fe = free_ent as usize;
        next[fe] = old;
        first[fe] = first[old as usize];
        length[fe] = length[old as usize].wrapping_add(1);
        value[fe] = if (c as i32) < free_ent {
            first[c]
        } else {
            first[fe]
        };
        free_ent += 1;
        if free_ent > maxcode {
            nbits = (nbits + 1).min(BITS_MAX);
            nbitsmask = (1 << nbits) - 1;
            maxcode = nbitsmask as i32;
        }
        old = c as i32;
        if code >= 256 {
            let l = length[c] as usize;
            if l == 0 {
                return Err(Fail); // "Wrong length of decoded string"
            }
            let mut cp = c as i32;
            if l > occ {
                // the part that fits (the string's first `occ` bytes)
                while length[cp as usize] as usize > occ {
                    cp = next[cp as usize];
                }
                let mut tp = op + occ;
                loop {
                    tp -= 1;
                    out[tp] = value[cp as usize];
                    cp = next[cp as usize];
                    occ -= 1;
                    if occ == 0 {
                        break;
                    }
                }
                break;
            }
            let mut tp = op + l;
            loop {
                tp -= 1;
                out[tp] = value[cp as usize];
                cp = next[cp as usize];
                if cp < 0 || tp <= op {
                    break;
                }
            }
            op += l;
            occ -= l;
        } else {
            out[op] = code as u8;
            op += 1;
            occ -= 1;
        }
    }
    if occ > 0 {
        return Err(Fail); // "Not enough data at scanline"
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TIFF LZW encoder for the tests (libtiff `LZWEncode` code-width / table-full rules).
    pub(crate) fn encode(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let (mut acc, mut n) = (0u64, 0u32);
        let mut put = |code: u32, nbits: u32, out: &mut Vec<u8>| {
            acc = (acc << nbits) | code as u64;
            n += nbits;
            while n >= 8 {
                n -= 8;
                out.push((acc >> n) as u8);
            }
        };
        let mut dict: std::collections::HashMap<(u32, u8), u32> = std::collections::HashMap::new();
        let mut free_ent = 258u32;
        let mut nbits = 9;
        put(256, nbits, &mut out);
        // after emitting a code an entry is added; full table -> CLEAR, else widen the codes
        let added = |free_ent: &mut u32,
                     nbits: &mut u32,
                     dict: &mut std::collections::HashMap<(u32, u8), u32>,
                     out: &mut Vec<u8>,
                     put: &mut dyn FnMut(u32, u32, &mut Vec<u8>)| {
            *free_ent += 1;
            if *free_ent == 4094 {
                put(256, *nbits, out);
                *nbits = 9;
                *free_ent = 258;
                dict.clear();
            } else if *free_ent > (1 << *nbits) - 1 {
                *nbits += 1;
            }
        };
        let mut cur: Option<u32> = None;
        for &b in data {
            match cur {
                None => cur = Some(b as u32),
                Some(c) => {
                    if let Some(&k) = dict.get(&(c, b)) {
                        cur = Some(k);
                    } else {
                        put(c, nbits, &mut out);
                        dict.insert((c, b), free_ent);
                        added(&mut free_ent, &mut nbits, &mut dict, &mut out, &mut put);
                        cur = Some(b as u32);
                    }
                }
            }
        }
        if let Some(c) = cur {
            put(c, nbits, &mut out);
            added(&mut free_ent, &mut nbits, &mut dict, &mut out, &mut put);
        }
        put(257, nbits, &mut out);
        if n > 0 {
            out.push((acc << (8 - n)) as u8);
        }
        out
    }

    fn rnd(st: &mut u64) -> u64 {
        *st ^= *st << 13;
        *st ^= *st >> 7;
        *st ^= *st << 17;
        *st
    }

    /// Valid streams: identical to the previous decoder (weezl with the TIFF size switch).
    #[test]
    fn matches_weezl_on_valid_streams() {
        let mut st = 0x1234_5678_9abc_def1u64;
        for case in 0..300 {
            let n = (rnd(&mut st) % 20000) as usize;
            let alphabet = 1 + (rnd(&mut st) % if case % 3 == 0 { 3 } else { 256 }) as u8 as u32;
            let data: Vec<u8> = (0..n)
                .map(|i| {
                    if case % 5 == 0 {
                        (i / 7) as u8
                    } else {
                        (rnd(&mut st) % alphabet as u64) as u8
                    }
                })
                .collect();
            let enc = encode(&data);
            let mut d = weezl::decode::Decoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8);
            let refd = d.decode(&enc).unwrap();
            assert_eq!(refd, data);
            let mut out = vec![0xaa; n];
            assert_eq!(decode(&enc, &mut out), Ok(()), "case {case}");
            assert_eq!(out, data, "case {case}");
            // shorter requests (partial last string) and longer requests (EOI too early)
            if n > 3 {
                let k = (rnd(&mut st) as usize) % n;
                let mut part = vec![0; k];
                assert_eq!(decode(&enc, &mut part), Ok(()));
                assert_eq!(part, data[..k]);
                let mut long = vec![0xaa; n + 5];
                assert_eq!(decode(&enc, &mut long), Err(Fail));
                assert_eq!(&long[..n], &data[..]);
                assert!(long[n..].iter().all(|&b| b == 0));
            }
        }
    }
}
