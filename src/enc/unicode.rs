//! `unicode.c`: case folding, character types, property names, and the grapheme cluster and word
//! boundaries. User-defined properties are left out: nothing in the API scope defines one.

use alloc::boxed::Box;
use core::ops::Deref;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use super::tables::{
    code_ranges::*, ctype::UNICODE_ISO_8859_1_CTYPE_TABLE, egcb_data::EGCB_RANGES, fold_data::*,
    fold_keys::*, property_names as names, wb_data::WB_RANGES,
};
use super::{
    byte_at, onigenc_get_prev_char_head, CaseFoldCodeItems, Encoding, OnigCaseFoldCodeItem,
};
use crate::types::*;

fn ascii_only(flag: OnigCaseFoldType) -> bool {
    flag & ONIGENC_CASE_FOLD_ASCII_ONLY != 0
}

fn is_ascii(code: OnigCodePoint) -> bool {
    code < 0x80
}

/// `onigenc_unicode_unfold_key`: `(index, fold_len)` for a code point that has a case folding.
/// Uses C's O(1) gperf perfect hash table.
#[inline]
fn unfold_key(code: OnigCodePoint) -> Option<(usize, usize)> {
    let b0 = ((code >> 16) & 0xff) as usize;
    let b1 = ((code >> 8) & 0xff) as usize;
    let b2 = (code & 0xff) as usize;
    let key = usize::from(UNFOLD_ASSO[b2 + 35])
        + usize::from(UNFOLD_ASSO[b1 + 1])
        + usize::from(UNFOLD_ASSO[b0]);
    if let Some(&(gcode, index, fold_len)) = UNFOLD_WORDLIST.get(key) {
        if code == gcode && index >= 0 {
            return Some((index as usize, usize::from(fold_len)));
        }
    }
    None
}

/// `onigenc_unicode_fold1_key`: the `FOLDS1` entry whose folded code point is `code`.
#[inline]
pub(crate) fn onigenc_unicode_fold1_key(code: OnigCodePoint) -> Option<usize> {
    let b0 = ((code >> 16) & 0xff) as usize;
    let b1 = ((code >> 8) & 0xff) as usize;
    let b2 = (code & 0xff) as usize;
    let key =
        usize::from(FOLD1_ASSO[b2 + 3]) + usize::from(FOLD1_ASSO[b1]) + usize::from(FOLD1_ASSO[b0]);
    if let Some(&index) = FOLD1_WORDLIST.get(key) {
        if index >= 0 && UNICODE_FOLDS1[index as usize] == code {
            return Some(index as usize);
        }
    }
    None
}

/// `onigenc_unicode_fold2_key`: the `FOLDS2` entry whose folded code points are `[c0, c1]`.
#[inline]
fn fold2_key(c0: OnigCodePoint, c1: OnigCodePoint) -> Option<usize> {
    let key = usize::from(FOLD2_ASSO[(c1 & 0xff) as usize])
        + usize::from(FOLD2_ASSO[(c0 & 0xff) as usize]);
    if let Some(&index) = FOLD2_WORDLIST.get(key) {
        if index >= 0 {
            let i = index as usize;
            if UNICODE_FOLDS2[i] == c0 && UNICODE_FOLDS2[i + 1] == c1 {
                return Some(i);
            }
        }
    }
    None
}

/// `onigenc_unicode_fold3_key`: the `FOLDS3` entry whose folded code points are `[c0, c1, c2]`.
#[inline]
fn fold3_key(c0: OnigCodePoint, c1: OnigCodePoint, c2: OnigCodePoint) -> Option<usize> {
    let key = usize::from(FOLD3_ASSO[(c2 & 0xff) as usize])
        + usize::from(FOLD3_ASSO[(c1 & 0xff) as usize])
        + usize::from(FOLD3_ASSO[(c0 & 0xff) as usize]);
    if let Some(&index) = FOLD3_WORDLIST.get(key) {
        if index >= 0 {
            let i = index as usize;
            if UNICODE_FOLDS3[i] == c0 && UNICODE_FOLDS3[i + 1] == c1 && UNICODE_FOLDS3[i + 2] == c2
            {
                return Some(i);
            }
        }
    }
    None
}

/// Bitset of code points in `0..0x2000` that start any `UNICODE_FOLDS2` (or `UNICODE_FOLDS3`) entry.
const FOLDS2_START_LIMIT: u32 = 0x2000;
const FOLDS2_START_BITS: [u64; (FOLDS2_START_LIMIT / 64) as usize] = {
    let mut bits = [0u64; (FOLDS2_START_LIMIT / 64) as usize];
    let mut i = 0;
    while i < UNICODE_FOLDS2.len() {
        let c = UNICODE_FOLDS2[i];
        assert!(c < FOLDS2_START_LIMIT);
        bits[(c >> 6) as usize] |= 1u64 << (c & 63);
        i += 3 + UNICODE_FOLDS2[i + 2] as usize;
    }
    let mut j = 0;
    while j < UNICODE_FOLDS3.len() {
        let c = UNICODE_FOLDS3[j];
        assert!(c < FOLDS2_START_LIMIT);
        assert!(bits[(c >> 6) as usize] & (1u64 << (c & 63)) != 0);
        j += 4 + UNICODE_FOLDS3[j + 3] as usize;
    }
    bits
};

pub(crate) const FOLDS2_ASCII_START: u128 =
    (FOLDS2_START_BITS[0] as u128) | ((FOLDS2_START_BITS[1] as u128) << 64);

/// Static multi-byte range tables for the only non-ASCII case folds of ASCII letters:
/// `'s'` <-> `U+017F` (LATIN SMALL LETTER LONG S) and `'k'` <-> `U+212A` (KELVIN SIGN).
pub(crate) static FOLD_S_MB: [OnigCodePoint; 3] = [1, 0x017f, 0x017f];
pub(crate) static FOLD_K_MB: [OnigCodePoint; 3] = [1, 0x212a, 0x212a];
pub(crate) static FOLD_SK_MB: [OnigCodePoint; 5] = [2, 0x017f, 0x017f, 0x212a, 0x212a];

/// Whether an ASCII lowercase letter `c0` followed by raw byte `b1` may form a multi-char
/// Unicode case fold (`FOLDS2`/`FOLDS3`) or overlong UTF-8 sequence.
#[inline]
pub(crate) fn ascii_may_multi_fold(c0: u8, b1: u8) -> bool {
    (FOLDS2_ASCII_START & (1u128 << c0) != 0)
        && match b1 {
            // Non-ASCII byte may fold to ASCII (e.g. U+017F -> 's'), combine with c0,
            // or be an overlong UTF-8 encoding of an ASCII letter.
            b1 if b1 >= 0x80 => true,
            b1 if c0 == b'f' => matches!(b1 | 0x20, b'f' | b'i' | b'l'),
            b1 if c0 == b's' => matches!(b1 | 0x20, b's' | b't'),
            _ => false,
        }
}

#[inline]
fn can_start_fold2(c: OnigCodePoint) -> bool {
    c < FOLDS2_START_LIMIT && (FOLDS2_START_BITS[(c >> 6) as usize] & (1u64 << (c & 63)) != 0)
}

#[inline]
fn can_start_fold3(c: OnigCodePoint) -> bool {
    matches!(c, 0x66 | 0x3b1 | 0x3b7 | 0x3b9 | 0x3c5 | 0x3c9)
}

const _: () = {
    let mut j = 0;
    while j < UNICODE_FOLDS3.len() {
        let c = UNICODE_FOLDS3[j];
        assert!(matches!(c, 0x66 | 0x3b1 | 0x3b7 | 0x3b9 | 0x3c5 | 0x3c9));
        j += 4 + UNICODE_FOLDS3[j + 3] as usize;
    }
};

/// `FOLDSn_UNFOLDS(i)`: an entry is `n` folded code points, a count, then that many unfoldings.
fn unfolds(folds: &[u32], n: usize, i: usize) -> &[u32] {
    let num = folds[i + n] as usize;
    &folds[i + n + 1..i + n + 1 + num]
}

/// `FOLDS1_UNFOLDS`: the code points that fold to the entry at `i`.
pub(crate) fn folds1_unfolds(i: usize) -> &'static [OnigCodePoint] {
    unfolds(&UNICODE_FOLDS1, 1, i)
}

pub(super) fn onigenc_unicode_mbc_case_fold(
    enc: Encoding,
    flag: OnigCaseFoldType,
    s: &[u8],
    pp: &mut usize,
    end: usize,
    fold: &mut [u8],
) -> usize {
    let p = *pp;
    let code = enc.mbc_to_code(s, p, end);
    let len = enc.mbc_enc_len(s, p);
    *pp += len;

    if !ascii_only(flag) || is_ascii(code) {
        if let Some((index, fold_len)) = unfold_key(code) {
            if fold_len == 1 {
                let c = UNICODE_FOLDS1[index];
                if !ascii_only(flag) || is_ascii(c) {
                    return enc.code_to_mbc(c, fold) as usize;
                }
            } else {
                let folds: &[u32] = if fold_len == 2 {
                    &UNICODE_FOLDS2
                } else {
                    &UNICODE_FOLDS3
                };
                let mut rlen = 0;
                for &c in &folds[index..index + fold_len] {
                    rlen += enc.code_to_mbc(c, &mut fold[rlen..]) as usize;
                }
                return rlen;
            }
        }
    }

    for (i, b) in fold[..len].iter_mut().enumerate() {
        *b = byte_at(s, p + i);
    }
    len
}

/// Calls `f` and returns from the enclosing function if it asks to stop.
macro_rules! call {
    ($f:ident, $from:expr, $to:expr) => {
        let r = $f($from, $to);
        if r != 0 {
            return r;
        }
    };
}

fn apply_case_fold1(
    flag: OnigCaseFoldType,
    ascii_keys_only: bool,
    from: usize,
    to: usize,
    f: &mut impl FnMut(OnigCodePoint, &[OnigCodePoint]) -> i32,
) -> i32 {
    let mut i = from;
    while i < to {
        let fold = UNICODE_FOLDS1[i];
        if (ascii_only(flag) || ascii_keys_only) && !is_ascii(fold) {
            break;
        }
        let list = unfolds(&UNICODE_FOLDS1, 1, i);
        for (j, &unfold) in list.iter().enumerate() {
            if ascii_only(flag) && !is_ascii(unfold) {
                continue;
            }
            call!(f, fold, &[unfold]);
            call!(f, unfold, &[fold]);
            for &unfold2 in &list[..j] {
                if ascii_only(flag) && !is_ascii(unfold2) {
                    continue;
                }
                call!(f, unfold, &[unfold2]);
                call!(f, unfold2, &[unfold]);
            }
        }
        i += 2 + list.len();
    }
    0
}

/// `apply_case_fold2` and `apply_case_fold3`, which differ only in `n`.
fn apply_case_fold_multi(
    folds: &[u32],
    n: usize,
    from: usize,
    to: usize,
    f: &mut impl FnMut(OnigCodePoint, &[OnigCodePoint]) -> i32,
) -> i32 {
    let mut i = from;
    while i < to {
        let fold = &folds[i..i + n];
        let list = unfolds(folds, n, i);
        for (j, &unfold) in list.iter().enumerate() {
            call!(f, unfold, fold);
            for &unfold2 in &list[..j] {
                call!(f, unfold, &[unfold2]);
                call!(f, unfold2, &[unfold]);
            }
        }
        i += n + 1 + list.len();
    }
    0
}

/// Returns the `UNICODE_FOLDS1` group start index for `code`, or `None` if `code` has no
/// single-character fold (or is excluded by `ONIGENC_CASE_FOLD_ASCII_ONLY`).
pub(crate) fn unicode_fold1_group(code: OnigCodePoint, flag: OnigCaseFoldType) -> Option<usize> {
    if ascii_only(flag) && !is_ascii(code) {
        return None;
    }
    let index = match unfold_key(code) {
        Some((index, 1)) => index,
        _ => onigenc_unicode_fold1_key(code)?,
    };
    if ascii_only(flag) && !is_ascii(UNICODE_FOLDS1[index]) {
        return None;
    }
    Some(index)
}

/// Replays `apply_case_fold1`'s exact `(from, to)` pair sequence for the single `UNICODE_FOLDS1`
/// equivalence group starting at `index`. Calling this on sorted, deduplicated group indices
/// preserves C's exact `add_code_range_to_buf` range-coalescing order.
pub(crate) fn unicode_fold1_apply_group(
    index: usize,
    flag: OnigCaseFoldType,
    mut f: impl FnMut(OnigCodePoint, OnigCodePoint),
) {
    let fold = UNICODE_FOLDS1[index];
    let list = unfolds(&UNICODE_FOLDS1, 1, index);
    for (j, &unfold) in list.iter().enumerate() {
        if ascii_only(flag) && !is_ascii(unfold) {
            continue;
        }
        f(fold, unfold);
        f(unfold, fold);
        for &unfold2 in &list[..j] {
            if ascii_only(flag) && !is_ascii(unfold2) {
                continue;
            }
            f(unfold, unfold2);
            f(unfold2, unfold);
        }
    }
}

/// Applies only `UNICODE_FOLDS2` and `UNICODE_FOLDS3` (multi-character case folds and their
/// mutual unfold pairs), in the exact order of `onigenc_unicode_apply_all_case_fold`.
pub(crate) fn onigenc_unicode_apply_multi_case_fold(
    flag: OnigCaseFoldType,
    f: &mut impl FnMut(OnigCodePoint, &[OnigCodePoint]) -> i32,
) -> i32 {
    if flag & INTERNAL_ONIGENC_CASE_FOLD_MULTI_CHAR == 0 {
        return 0;
    }
    let r = apply_case_fold_multi(&UNICODE_FOLDS2, 2, 0, FOLDS2_NORMAL_END_INDEX, f);
    if r != 0 {
        return r;
    }
    let r = apply_case_fold_multi(
        &UNICODE_FOLDS2,
        2,
        FOLDS2_NORMAL_END_INDEX,
        FOLDS2_END_INDEX,
        f,
    );
    if r != 0 {
        return r;
    }
    apply_case_fold_multi(&UNICODE_FOLDS3, 3, 0, FOLDS3_NORMAL_END_INDEX, f)
}

pub(super) fn onigenc_unicode_apply_all_case_fold(
    flag: OnigCaseFoldType,
    f: &mut impl FnMut(OnigCodePoint, &[OnigCodePoint]) -> i32,
) -> i32 {
    // The Turkic block is between the NORMAL_END and END indexes, and is applied as the rest is.
    let r = apply_case_fold1(flag, false, 0, FOLDS1_NORMAL_END_INDEX, f);
    if r != 0 {
        return r;
    }
    let r = apply_case_fold1(flag, false, FOLDS1_NORMAL_END_INDEX, FOLDS1_END_INDEX, f);
    if r != 0 {
        return r;
    }
    onigenc_unicode_apply_multi_case_fold(flag, f)
}

/// Appends to the items of `get_case_fold_codes_by_str`.
struct Items<'a> {
    items: &'a mut CaseFoldCodeItems,
    n: usize,
}

impl Items<'_> {
    fn push<const N: usize>(&mut self, byte_len: usize, codes: [OnigCodePoint; N]) {
        let mut code = [0; 3];
        code[..N].copy_from_slice(&codes);
        self.items[self.n] = OnigCaseFoldCodeItem {
            byte_len: byte_len as u8,
            code_len: N as u8,
            code,
        };
        self.n += 1;
    }
}

/// Each code point that can stand for `fold`: itself and its single-character unfoldings.
fn spellings(fold: OnigCodePoint) -> ([OnigCodePoint; 4], usize) {
    let mut cs = [fold, 0, 0, 0];
    let mut n = 1;
    if let Some(i) = onigenc_unicode_fold1_key(fold) {
        for &u in unfolds(&UNICODE_FOLDS1, 1, i) {
            cs[n] = u;
            n += 1;
        }
    }
    (cs, n)
}

pub(super) fn onigenc_unicode_get_case_fold_codes_by_str(
    enc: Encoding,
    flag: OnigCaseFoldType,
    s: &[u8],
    mut p: usize,
    end: usize,
    items: &mut CaseFoldCodeItems,
) -> usize {
    // Fast path for a raw ASCII byte at `p` (not overlong UTF-8, which has lead byte >= 0xc0).
    if p < end {
        if let Some(&b0) = s.get(p) {
            if b0 < 0x80 {
                if !b0.is_ascii_alphabetic() {
                    return 0;
                }
                let c0 = b0 | 0x20;
                let may_multi = flag & INTERNAL_ONIGENC_CASE_FOLD_MULTI_CHAR != 0
                    && p + 1 < end
                    && ascii_may_multi_fold(c0, byte_at(s, p + 1));
                if !may_multi {
                    items[0] = OnigCaseFoldCodeItem {
                        byte_len: 1,
                        code_len: 1,
                        code: [OnigCodePoint::from(b0 ^ 0x20), 0, 0],
                    };
                    if !ascii_only(flag) {
                        if c0 == b'k' {
                            items[1] = OnigCaseFoldCodeItem {
                                byte_len: 1,
                                code_len: 1,
                                code: [0x212a, 0, 0],
                            };
                            return 2;
                        }
                        if c0 == b's' {
                            items[1] = OnigCaseFoldCodeItem {
                                byte_len: 1,
                                code_len: 1,
                                code: [0x017f, 0, 0],
                            };
                            return 2;
                        }
                    }
                    return 1;
                }
            }
        }
    }

    let mut out = Items { items, n: 0 };
    let code = enc.mbc_to_code(s, p, end);
    if ascii_only(flag) && !is_ascii(code) {
        return 0;
    }
    let len = enc.mbc_enc_len(s, p);

    let mut orig_codes = [code, 0, 0];
    let mut lens = [len, 0, 0];
    p += len;

    let fold_of = |c: OnigCodePoint| match unfold_key(c) {
        Some((index, 1)) => UNICODE_FOLDS1[index],
        _ => c,
    };
    let buk1 = unfold_key(code);
    let c0 = match buk1 {
        Some((index, 1)) => UNICODE_FOLDS1[index],
        _ => code,
    };
    let mut codes = [c0, 0, 0];

    if flag & INTERNAL_ONIGENC_CASE_FOLD_MULTI_CHAR != 0 && p < end && can_start_fold2(c0) {
        orig_codes[1] = enc.mbc_to_code(s, p, end);
        let len = enc.mbc_enc_len(s, p);
        lens[1] = lens[0] + len;
        codes[1] = fold_of(orig_codes[1]);
        p += len;

        if p < end && can_start_fold3(c0) {
            orig_codes[2] = enc.mbc_to_code(s, p, end);
            let len = enc.mbc_enc_len(s, p);
            lens[2] = lens[1] + len;
            codes[2] = fold_of(orig_codes[2]);

            if let Some(index) = fold3_key(codes[0], codes[1], codes[2]) {
                for &u in unfolds(&UNICODE_FOLDS3, 3, index) {
                    out.push(lens[2], [u]);
                }
                let (cs0, n0) = spellings(UNICODE_FOLDS3[index]);
                let (cs1, n1) = spellings(UNICODE_FOLDS3[index + 1]);
                let (cs2, n2) = spellings(UNICODE_FOLDS3[index + 2]);
                for &a in &cs0[..n0] {
                    for &b in &cs1[..n1] {
                        for &c in &cs2[..n2] {
                            if [a, b, c] != orig_codes {
                                out.push(lens[2], [a, b, c]);
                            }
                        }
                    }
                }
                return out.n;
            }
        }

        if let Some(index) = fold2_key(codes[0], codes[1]) {
            for &u in unfolds(&UNICODE_FOLDS2, 2, index) {
                out.push(lens[1], [u]);
            }
            let (cs0, n0) = spellings(UNICODE_FOLDS2[index]);
            let (cs1, n1) = spellings(UNICODE_FOLDS2[index + 1]);
            for &a in &cs0[..n0] {
                for &b in &cs1[..n1] {
                    if a != orig_codes[0] || b != orig_codes[1] {
                        out.push(lens[1], [a, b]);
                    }
                }
            }
            return out.n;
        }
    }

    // fold1:
    match buk1 {
        Some((index, 1)) => {
            let fold = UNICODE_FOLDS1[index];
            if !ascii_only(flag) || is_ascii(fold) {
                out.push(lens[0], [fold]);
            }
            for &unfold in unfolds(&UNICODE_FOLDS1, 1, index) {
                if unfold != orig_codes[0] && (!ascii_only(flag) || is_ascii(unfold)) {
                    out.push(lens[0], [unfold]);
                }
            }
        }
        Some((index, fold_len)) => {
            if flag & INTERNAL_ONIGENC_CASE_FOLD_MULTI_CHAR == 0 {
                return out.n;
            }
            if fold_len == 2 {
                for &unfold in unfolds(&UNICODE_FOLDS2, 2, index) {
                    if unfold != orig_codes[0] {
                        out.push(lens[0], [unfold]);
                    }
                }
                let (cs0, n0) = spellings(UNICODE_FOLDS2[index]);
                let (cs1, n1) = spellings(UNICODE_FOLDS2[index + 1]);
                for &a in &cs0[..n0] {
                    for &b in &cs1[..n1] {
                        out.push(lens[0], [a, b]);
                    }
                }
            } else {
                for &unfold in unfolds(&UNICODE_FOLDS3, 3, index) {
                    if unfold != orig_codes[0] {
                        out.push(lens[0], [unfold]);
                    }
                }
                let (cs0, n0) = spellings(UNICODE_FOLDS3[index]);
                let (cs1, n1) = spellings(UNICODE_FOLDS3[index + 1]);
                let (cs2, n2) = spellings(UNICODE_FOLDS3[index + 2]);
                for &a in &cs0[..n0] {
                    for &b in &cs1[..n1] {
                        for &c in &cs2[..n2] {
                            out.push(lens[0], [a, b, c]);
                        }
                    }
                }
            }
        }
        None => {
            if let Some(index) = onigenc_unicode_fold1_key(orig_codes[0]) {
                for &u in unfolds(&UNICODE_FOLDS1, 1, index) {
                    if !ascii_only(flag) || is_ascii(u) {
                        out.push(lens[0], [u]);
                    }
                }
            }
        }
    }
    out.n
}

/// `onig_is_in_code_range` (from `regcomp.c`): `ranges` is `[n, from1, to1, ...]`, sorted.
#[inline]
pub fn onig_is_in_code_range(ranges: &[OnigCodePoint], code: OnigCodePoint) -> bool {
    let i = first_up_to(ranges, code);
    i < ranges[0] as usize && code >= ranges[1 + i * 2]
}

/// The first of `ranges` that does not end below `code`, or how many there are.
fn first_up_to(ranges: &[OnigCodePoint], code: OnigCodePoint) -> usize {
    let n = ranges[0] as usize;
    let Some((mut slice, _)) = ranges
        .get(1..1 + n * 2)
        .map(<[OnigCodePoint]>::as_chunks::<2>)
    else {
        return n;
    };
    let mut base = 0;
    while slice.len() > 1 {
        let half = slice.len() / 2;
        let (head, tail) = slice.split_at(half);
        let [first, ..] = tail else { break };
        let go_right = code > first[1];
        base += if go_right { half } else { 0 };
        slice = if go_right { tail } else { head };
    }
    if let Some(&[_, to]) = slice.first() {
        base + usize::from(code > to)
    } else {
        base
    }
}

/// The ranges of a class in a compiled program: `[n, from1, to1, ...]`, as
/// `onig_is_in_code_range` takes them.
///
/// It remembers in which range, or in the gap before which, the last code point was: text stays
/// in one script for a while, and then the next one is there too. That is only a hint; every
/// value of it is right, whichever thread it is from.
#[derive(Debug)]
pub enum Ranges {
    Static {
        ranges: &'static [OnigCodePoint],
        last: AtomicU32,
    },
    Owned {
        ranges: Box<[OnigCodePoint]>,
        last: AtomicU32,
    },
    /// Up to 2 code-point ranges `[n, from1, to1, from2, to2]` stored inline without heap
    /// allocation.
    Inline { len: u8, ranges: [OnigCodePoint; 5] },
}

const _: () = assert!(core::mem::size_of::<Ranges>() <= 24);

impl Ranges {
    #[inline]
    pub(crate) fn from_static(ranges: &'static [OnigCodePoint]) -> Self {
        Self::Static {
            ranges,
            last: AtomicU32::new(0),
        }
    }

    #[inline]
    pub(crate) fn from_inline(ranges: [OnigCodePoint; 5]) -> Self {
        let n = ranges[0] as usize;
        debug_assert!(n <= 2);
        Self::Inline {
            len: (1 + n * 2) as u8,
            ranges,
        }
    }

    #[inline]
    fn parts(&self) -> (&[OnigCodePoint], &AtomicU32) {
        match self {
            Self::Static { ranges, last } => (ranges, last),
            Self::Owned { ranges, last } => (ranges, last),
            Self::Inline { .. } => unreachable!(),
        }
    }

    #[inline]
    pub(crate) fn contains(&self, code: OnigCodePoint) -> bool {
        if let Self::Inline { ranges, .. } = self {
            let n = ranges[0];
            return (n >= 1 && code.wrapping_sub(ranges[1]) <= ranges[2] - ranges[1])
                || (n >= 2 && code.wrapping_sub(ranges[3]) <= ranges[4] - ranges[3]);
        }
        let (ranges, last) = self.parts();
        let data = &ranges[1..];
        let i = last.load(Relaxed) as usize;
        if let Some(&[from, to]) = data.get(i * 2..).and_then(|d| d.first_chunk()) {
            if code.wrapping_sub(from) <= to - from {
                return true;
            }
            if code < from && (i == 0 || code > data[i * 2 - 1]) {
                return false;
            }
        } else if data.last().is_none_or(|&max| code > max) {
            return false;
        }
        self.search(code)
    }

    /// The bytes from 0x80 on that a character of these can start with in UTF-8, as the upper half
    /// of a `BitSet`: also in a form that is longer than it has to be.
    pub(crate) fn lead_bytes(&self) -> [u32; 4] {
        /// All 53 UTF-8 lead bytes `0xc0..=0xf4` as bits `64..=116`.
        const ALL_UTF8_LEADS: u128 = ((1u128 << 53) - 1) << (0xc0 - 0x80);

        /// Characters with the same of these start with the same bytes in all forms, except that
        /// not all of them have the shorter ones. It does not go down from one to the next.
        fn block(code: OnigCodePoint) -> u32 {
            match code {
                0..0x800 => code >> 6,
                0x800..0x1_0000 => 0x20 + (code >> 12),
                _ => 0x40 + (code >> 18),
            }
        }

        let mut bytes = 0u128;
        let slice: &[OnigCodePoint] = self;
        let (mut ranges, _) = slice[1..].as_chunks::<2>();
        debug_assert!(slice[1..].is_sorted());
        debug_assert!(ranges.windows(2).all(|r| r[0][1] < r[1][0]));
        while let [r, rest @ ..] = ranges {
            // the first of those for 2, 3 and 4 bytes, how many there are, and what each stands for
            for (first, n, shift) in [(0xc0, 32, 6), (0xe0, 16, 12), (0xf0, 5, 18)] {
                let [from, to] = r.map(|code| code >> shift);
                let to = to.min(n - 1);
                if from <= to {
                    bytes |= u128::from((2u64 << to) - (1 << from)) << (first - 0x80);
                }
            }
            if bytes == ALL_UTF8_LEADS {
                break;
            }
            // those that end in the same block add nothing
            let done = block(r[1]);
            ranges = rest;
            while ranges.get(7).is_some_and(|r| block(r[1]) == done) {
                ranges = &ranges[8..];
            }
            while ranges.first().is_some_and(|r| block(r[1]) == done) {
                ranges = &ranges[1..];
            }
        }
        [0, 32, 64, 96].map(|shift| (bytes >> shift) as u32)
    }

    #[inline(never)]
    fn search(&self, code: OnigCodePoint) -> bool {
        let (ranges, last) = self.parts();
        let n = ranges[0] as usize;
        let i = first_up_to(ranges, code);
        last.store(i as u32, Relaxed);
        i < n && code >= ranges[1 + i * 2]
    }
}

impl From<&[OnigCodePoint]> for Ranges {
    fn from(ranges: &[OnigCodePoint]) -> Self {
        if ranges.len() <= 5
            && ranges
                .first()
                .is_some_and(|&n| n <= 2 && 1 + (n as usize) * 2 == ranges.len())
        {
            let mut buf = [0; 5];
            buf[..ranges.len()].copy_from_slice(ranges);
            return Self::Inline {
                len: ranges.len() as u8,
                ranges: buf,
            };
        }
        Self::Owned {
            ranges: ranges.into(),
            last: AtomicU32::new(0),
        }
    }
}

impl Deref for Ranges {
    type Target = [OnigCodePoint];

    #[inline]
    fn deref(&self) -> &[OnigCodePoint] {
        match self {
            Self::Static { ranges, .. } => ranges,
            Self::Owned { ranges, .. } => ranges,
            Self::Inline { len, ranges } => &ranges[..usize::from(*len)],
        }
    }
}

impl Clone for Ranges {
    fn clone(&self) -> Self {
        match self {
            Self::Static { ranges, .. } => Self::from_static(ranges),
            Self::Owned { ranges, .. } => Self::from(&ranges[..]),
            Self::Inline { len, ranges } => Self::Inline {
                len: *len,
                ranges: *ranges,
            },
        }
    }
}

impl PartialEq for Ranges {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for Ranges {}

const fn mb_tail_len(ranges: &[OnigCodePoint]) -> usize {
    let n = ranges[0] as usize;
    let mut i = 0;
    let mut out = 0;
    while i < n {
        if ranges[2 + i * 2] >= 0x80 {
            out += 1;
        }
        i += 1;
    }
    1 + out * 2
}

const fn mb_tail<const N: usize>(ranges: &[OnigCodePoint]) -> [OnigCodePoint; N] {
    let mut out = [0; N];
    let n = ranges[0] as usize;
    let mut i = 0;
    let mut k = 0;
    while i < n {
        let from = ranges[1 + i * 2];
        let to = ranges[2 + i * 2];
        if to >= 0x80 {
            out[1 + k * 2] = if from < 0x80 { 0x80 } else { from };
            out[2 + k * 2] = to;
            k += 1;
        }
        i += 1;
    }
    out[0] = k as OnigCodePoint;
    out
}

const DIGIT_MB_LEN: usize = mb_tail_len(CODE_RANGES[ONIGENC_CTYPE_DIGIT as usize]);
static DIGIT_MB: [OnigCodePoint; DIGIT_MB_LEN] = mb_tail(CODE_RANGES[ONIGENC_CTYPE_DIGIT as usize]);

const SPACE_MB_LEN: usize = mb_tail_len(CODE_RANGES[ONIGENC_CTYPE_SPACE as usize]);
static SPACE_MB: [OnigCodePoint; SPACE_MB_LEN] = mb_tail(CODE_RANGES[ONIGENC_CTYPE_SPACE as usize]);

/// Precomputed ASCII (`< 0x80`) bitsets for standard Unicode ctypes `0..=ONIGENC_MAX_STD_CTYPE`,
/// matching the `< 0x80` prefix of `CODE_RANGES[ctype]`.
pub(crate) const STD_CTYPE_ASCII_BS: [BitSet; ONIGENC_MAX_STD_CTYPE as usize + 1] = {
    let mut table = [[0u32; BITSET_REAL_SIZE]; ONIGENC_MAX_STD_CTYPE as usize + 1];
    let mut ctype = 0;
    while ctype <= ONIGENC_MAX_STD_CTYPE as usize {
        let mbr = CODE_RANGES[ctype];
        let n = mbr[0] as usize;
        let mut i = 0;
        while i < n {
            let from = mbr[1 + i * 2];
            let to = mbr[2 + i * 2];
            if from >= 0x80 {
                break;
            }
            let end = if to < 0x80 { to } else { 0x7f };
            let mut c = from;
            while c <= end {
                table[ctype][(c >> 5) as usize] |= 1u32 << (c & 31);
                c += 1;
            }
            i += 1;
        }
        ctype += 1;
    }
    table
};

/// Static `>= 0x80` multi-byte range table for a ctype, when one is available without allocation.
pub(crate) fn ctype_mb_static(ctype: OnigCtype) -> Option<&'static [OnigCodePoint]> {
    match ctype {
        ONIGENC_CTYPE_DIGIT => Some(&DIGIT_MB),
        ONIGENC_CTYPE_SPACE => Some(&SPACE_MB),
        _ => {
            let ranges = *CODE_RANGES.get(ctype as usize)?;
            (ranges[0] > 0 && ranges[1] >= 0x80).then_some(ranges)
        }
    }
}

/// A bit for each code point below 0x10000: whether it is a `ONIGENC_CTYPE_WORD`.
static WORD_BELOW_10000: [u32; 2048] = {
    let ranges = CODE_RANGES[ONIGENC_CTYPE_WORD as usize];
    let mut bits = [0; 2048];
    let mut i = 0;
    while i < ranges[0] as usize {
        let (mut from, to) = (ranges[1 + i * 2] as usize, ranges[2 + i * 2] as usize);
        while from <= to && from < 0x10000 {
            if from % 32 == 0 && to - from >= 31 {
                bits[from / 32] = !0;
                from += 32;
            } else {
                bits[from / 32] |= 1 << (from % 32);
                from += 1;
            }
        }
        i += 1;
    }
    // as `onigenc_unicode_is_code_ctype`, for which these are not always what the ranges say
    let mut code = 0;
    while code < 256 {
        let bit = 1 << (code % 32);
        if UNICODE_ISO_8859_1_CTYPE_TABLE[code] & 1 << ONIGENC_CTYPE_WORD != 0 {
            bits[code / 32] |= bit;
        } else {
            bits[code / 32] &= !bit;
        }
        code += 1;
    }
    bits
};

/// `is_code_word` for 0x80 to 0xff, a bit for each.
pub(crate) fn words_below_256() -> [u32; 4] {
    let w = &WORD_BELOW_10000;
    [w[4], w[5], w[6], w[7]]
}

/// `onigenc_unicode_is_code_ctype` for `ONIGENC_CTYPE_WORD`, by a table where there is one.
pub(super) fn is_code_word(code: OnigCodePoint) -> bool {
    match WORD_BELOW_10000.get(code as usize / 32) {
        Some(bits) => bits & 1 << (code % 32) != 0,
        None => onigenc_unicode_is_code_ctype(code, ONIGENC_CTYPE_WORD),
    }
}

pub(super) fn onigenc_unicode_is_code_ctype(code: OnigCodePoint, ctype: OnigCtype) -> bool {
    if ctype <= ONIGENC_MAX_STD_CTYPE && code < 256 {
        return UNICODE_ISO_8859_1_CTYPE_TABLE[code as usize] & (1 << ctype) != 0;
    }
    match CODE_RANGES.get(ctype as usize) {
        Some(ranges) => onig_is_in_code_range(ranges, code),
        None => false,
    }
}

pub(super) fn onigenc_unicode_ctype_code_range(
    ctype: OnigCtype,
) -> Result<&'static [OnigCodePoint], i32> {
    CODE_RANGES
        .get(ctype as usize)
        .copied()
        .ok_or(ONIGERR_TYPE_BUG)
}

/// gperf's `hash`; `name` is ASCII and not empty.
#[inline]
fn hash(name: &[u8]) -> usize {
    let asso = |i: usize| usize::from(names::ASSO_VALUES[i]);
    let len = name.len();
    let mut h = len + asso(usize::from(name[0]) + 2) + asso(usize::from(name[len - 1]));
    if len > 1 {
        h += asso(usize::from(name[1]));
        if len > 2 {
            h += asso(usize::from(name[2]));
            if len > 4 {
                h += asso(usize::from(name[4]));
                if len > 5 {
                    h += asso(usize::from(name[5]));
                    if len > 11 {
                        h += asso(usize::from(name[11]));
                        if len > 15 {
                            h += asso(usize::from(name[15]));
                        }
                    }
                }
            }
        }
    }
    h
}

/// gperf's `unicode_lookup_property_name`: ASCII case is ignored. As in C, a NUL in `name` that
/// meets a NUL in the string pool ends the comparison there as a match.
fn unicode_lookup_property_name(name: &[u8]) -> Option<OnigCtype> {
    let len = name.len();
    if !(names::MIN_WORD_LENGTH..=names::MAX_WORD_LENGTH).contains(&len) {
        return None;
    }
    let key = hash(name);
    if key > names::MAX_HASH_VALUE {
        return None;
    }
    let (offset, ctype) = names::WORDLIST[key];
    let pool = &names::POOL[usize::try_from(offset).ok()?..];
    // C reads past the last name here; that is never taken as the terminator.
    if pool.get(len) != Some(&0) {
        return None;
    }
    if (name[0] ^ pool[0]) & !32 != 0 {
        return None;
    }
    // `names::POOL` is already lowercase ASCII.
    for (&c, &p) in name.iter().zip(&pool[..len]) {
        let c1 = c.to_ascii_lowercase();
        if c1 != p {
            return None;
        }
        if c1 == 0 {
            break;
        }
    }
    Some(OnigCtype::from(ctype))
}

pub(super) fn onigenc_unicode_property_name_to_ctype(
    enc: Encoding,
    s: &[u8],
    mut p: usize,
    end: usize,
) -> i32 {
    // Zero-copy fast path for plain ASCII names without separators. Bytes >= 0x80 fall back so
    // overlong UTF-8 sequences like [0xc0, 0x80] still decode as in C.
    if let Some(slice) = s.get(p..end) {
        if slice.len() < PROPERTY_NAME_MAX_SIZE
            && slice
                .iter()
                .all(|&b| b < 0x80 && b != b' ' && b != b'-' && b != b'_')
        {
            return match unicode_lookup_property_name(slice) {
                Some(ctype) => ctype as i32,
                None => ONIGERR_INVALID_CHAR_PROPERTY_NAME,
            };
        }
    }
    let mut buf = [0u8; PROPERTY_NAME_MAX_SIZE];
    let mut len = 0;
    while p < end {
        let code = enc.mbc_to_code(s, p, end);
        if code >= 0x80 {
            return ONIGERR_INVALID_CHAR_PROPERTY_NAME;
        }
        if code != u32::from(b' ') && code != u32::from(b'-') && code != u32::from(b'_') {
            buf[len] = code as u8;
            len += 1;
            if len >= PROPERTY_NAME_MAX_SIZE {
                return ONIGERR_INVALID_CHAR_PROPERTY_NAME;
            }
        }
        p += enc.mbc_enc_len(s, p);
    }
    match unicode_lookup_property_name(&buf[..len]) {
        Some(ctype) => ctype as i32,
        None => ONIGERR_INVALID_CHAR_PROPERTY_NAME,
    }
}

/// `enum WB_TYPE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(non_camel_case_types, clippy::upper_case_acronyms)]
pub(super) enum WbType {
    Any,
    ALetter,
    CR,
    Double_Quote,
    Extend,
    ExtendNumLet,
    Format,
    Hebrew_Letter,
    Katakana,
    LF,
    MidLetter,
    MidNum,
    MidNumLet,
    Newline,
    Numeric,
    Regional_Indicator,
    Single_Quote,
    WSegSpace,
    ZWJ,
}

/// How many blocks of 256 code points `Blocks` has: up to U+1FFFF, past which there are few ranges.
const BLOCKS: usize = 0x200;

/// For the start of each block, and for the end of the last, the first range that does not end
/// before it. It leaves little to search for: C goes through all the ranges.
type Blocks = [u16; BLOCKS + 1];

const fn blocks<T: Copy>(ranges: &[(u32, u32, T)]) -> Blocks {
    let mut first = [0; BLOCKS + 1];
    let (mut b, mut i) = (0, 0);
    while b <= BLOCKS {
        while i < ranges.len() && ranges[i].1 < (b << 8) as u32 {
            i += 1;
        }
        first[b] = i as u16;
        b += 1;
    }
    first
}

/// The type of the range holding `code`, in a sorted list of ranges with its `blocks`.
#[inline]
fn range_type<T: Copy>(
    ranges: &[(u32, u32, T)],
    blocks: &Blocks,
    code: OnigCodePoint,
) -> Option<T> {
    let b = (code >> 8) as usize;
    let (low, high) = match blocks.get(b..b + 2) {
        Some(&[low, high]) => (usize::from(low), usize::from(high)),
        _ => (usize::from(blocks[BLOCKS]), ranges.len()),
    };
    let i = low + ranges[low..high].partition_point(|r| code > r.1);
    ranges.get(i).filter(|r| code >= r.0).map(|r| r.2)
}

const fn latin1_table<T: Copy>(ranges: &[(u32, u32, T)], default: T) -> [T; 256] {
    let mut table = [default; 256];
    let mut i = 0;
    while i < ranges.len() {
        let (from, to, val) = ranges[i];
        if from >= 256 {
            break;
        }
        let mut c = from;
        let end = if to < 255 { to } else { 255 };
        while c <= end {
            table[c as usize] = val;
            c += 1;
        }
        i += 1;
    }
    table
}

#[inline]
fn wb_get_type(code: OnigCodePoint) -> WbType {
    static LATIN1: [WbType; 256] = latin1_table(&WB_RANGES, WbType::Any);
    if code < 256 {
        return LATIN1[code as usize];
    }
    static FIRST: Blocks = blocks(&WB_RANGES);
    range_type(&WB_RANGES, &FIRST, code).unwrap_or(WbType::Any)
}

const fn is_wb_ignore_tail(t: WbType) -> bool {
    matches!(t, WbType::Extend | WbType::Format | WbType::ZWJ)
}

const fn is_wb_ahletter(t: WbType) -> bool {
    matches!(t, WbType::ALetter | WbType::Hebrew_Letter)
}

const fn is_wb_midnumletq(t: WbType) -> bool {
    matches!(t, WbType::MidNumLet | WbType::Single_Quote)
}

const WB_TYPES: [WbType; 19] = [
    WbType::Any,
    WbType::ALetter,
    WbType::CR,
    WbType::Double_Quote,
    WbType::Extend,
    WbType::ExtendNumLet,
    WbType::Format,
    WbType::Hebrew_Letter,
    WbType::Katakana,
    WbType::LF,
    WbType::MidLetter,
    WbType::MidNum,
    WbType::MidNumLet,
    WbType::Newline,
    WbType::Numeric,
    WbType::Regional_Indicator,
    WbType::Single_Quote,
    WbType::WSegSpace,
    WbType::ZWJ,
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum WbAction {
    Break,
    NotBreak,
    CheckZwj,
    SkipExtendLeft,
    NextAhLetter,
    PrevAhLetter,
    NextHebrew,
    PrevHebrew,
    NextNumeric,
    PrevNumeric,
    RiPair,
}

const fn wb_action(from: WbType, to: WbType) -> WbAction {
    use WbAction::*;
    use WbType as W;

    if matches!(from, W::Any) && matches!(to, W::Any) {
        return Break;
    }
    // WB3: CR + LF
    if matches!(from, W::CR) && matches!(to, W::LF) {
        return NotBreak;
    }
    // WB3a: (Newline|CR|LF) /
    if matches!(from, W::Newline | W::CR | W::LF) {
        return Break;
    }
    // WB3b: / (Newline|CR|LF)
    if matches!(to, W::Newline | W::CR | W::LF) {
        return Break;
    }
    // WB4 (right): X (Extend|Format|ZWJ)* -> X. Also subsumes WB3c when `to` is ignored.
    if is_wb_ignore_tail(to) {
        return NotBreak;
    }
    // WB3c: ZWJ + {Extended_Pictographic}, otherwise falls through to WB4 (left).
    if matches!(from, W::ZWJ) {
        return CheckZwj;
    }
    // WB3d: WSegSpace + WSegSpace
    if matches!(from, W::WSegSpace) && matches!(to, W::WSegSpace) {
        return NotBreak;
    }
    // WB4 (left): skip Extend|Format before `from`.
    if is_wb_ignore_tail(from) {
        return SkipExtendLeft;
    }
    if is_wb_ahletter(from) {
        // WB5: AHLetter + AHLetter
        if is_wb_ahletter(to) {
            return NotBreak;
        }
        // WB7a: Hebrew_Letter + Single_Quote (unconditional, subsumes WB6 for this pair)
        if matches!(from, W::Hebrew_Letter) && matches!(to, W::Single_Quote) {
            return NotBreak;
        }
        // WB6: AHLetter + (MidLetter | MidNumLetQ) AHLetter
        if matches!(to, W::MidLetter) || is_wb_midnumletq(to) {
            return NextAhLetter;
        }
    }
    // WB7: AHLetter (MidLetter | MidNumLetQ) + AHLetter
    if (matches!(from, W::MidLetter) || is_wb_midnumletq(from)) && is_wb_ahletter(to) {
        return PrevAhLetter;
    }
    // WB7b: Hebrew_Letter + Double_Quote Hebrew_Letter
    if matches!(from, W::Hebrew_Letter) && matches!(to, W::Double_Quote) {
        return NextHebrew;
    }
    // WB7c: Hebrew_Letter Double_Quote + Hebrew_Letter
    if matches!(from, W::Double_Quote) && matches!(to, W::Hebrew_Letter) {
        return PrevHebrew;
    }
    if matches!(to, W::Numeric) {
        // WB8: Numeric + Numeric; WB9: AHLetter + Numeric
        if matches!(from, W::Numeric) || is_wb_ahletter(from) {
            return NotBreak;
        }
        // WB11: Numeric (MidNum | MidNumLetQ) + Numeric
        if matches!(from, W::MidNum) || is_wb_midnumletq(from) {
            return PrevNumeric;
        }
    }
    if matches!(from, W::Numeric) {
        // WB10: Numeric + AHLetter
        if is_wb_ahletter(to) {
            return NotBreak;
        }
        // WB12: Numeric + (MidNum | MidNumLetQ) Numeric
        if matches!(to, W::MidNum) || is_wb_midnumletq(to) {
            return NextNumeric;
        }
    }
    // WB13: Katakana + Katakana
    if matches!(from, W::Katakana) && matches!(to, W::Katakana) {
        return NotBreak;
    }
    // WB13a: (AHLetter | Numeric | Katakana | ExtendNumLet) + ExtendNumLet
    if (is_wb_ahletter(from) || matches!(from, W::Numeric | W::Katakana | W::ExtendNumLet))
        && matches!(to, W::ExtendNumLet)
    {
        return NotBreak;
    }
    // WB13b: ExtendNumLet + (AHLetter | Numeric | Katakana)
    if matches!(from, W::ExtendNumLet)
        && (is_wb_ahletter(to) || matches!(to, W::Numeric | W::Katakana))
    {
        return NotBreak;
    }
    // WB15/WB16: RI + RI
    if matches!(from, W::Regional_Indicator) && matches!(to, W::Regional_Indicator) {
        return RiPair;
    }
    // WB999: Any / Any
    Break
}

static WB_TABLE: [[WbAction; 19]; 19] = {
    let mut t = [[WbAction::Break; 19]; 19];
    let mut i = 0;
    while i < 19 {
        let mut j = 0;
        while j < 19 {
            t[WB_TYPES[i] as usize][WB_TYPES[j] as usize] = wb_action(WB_TYPES[i], WB_TYPES[j]);
            j += 1;
        }
        i += 1;
    }
    t
};

fn wb_get_next_main_code(
    enc: Encoding,
    s: &[u8],
    mut p: usize,
    end: usize,
) -> Option<(OnigCodePoint, WbType)> {
    loop {
        p += enc.mbc_enc_len(s, p);
        if p >= end {
            return None;
        }
        let code = enc.mbc_to_code(s, p, end);
        let t = wb_get_type(code);
        if !is_wb_ignore_tail(t) {
            return Some((code, t));
        }
    }
}

/// Is there a word boundary at `p`? `prev` is the head of the character before it, if known.
pub fn onigenc_wb_is_break_position(
    enc: Encoding,
    s: &[u8],
    p: usize,
    prev: Option<usize>,
    start: usize,
    end: usize,
) -> bool {
    use WbType::*;

    // WB1: sot / Any, WB2: Any / eot
    if p == start || p == end {
        return true;
    }
    let Some(mut prev) = prev.or_else(|| onigenc_get_prev_char_head(enc, s, start, p)) else {
        return true;
    };

    let cto = enc.mbc_to_code(s, p, end);
    let from = wb_get_type(enc.mbc_to_code(s, prev, end));
    let to = wb_get_type(cto);

    // The type of the nearest character before `prev` that is not ignored; moves `prev` to it.
    let back = |prev: &mut usize, mut t: WbType| {
        while let Some(pp) = onigenc_get_prev_char_head(enc, s, start, *prev) {
            *prev = pp;
            t = wb_get_type(enc.mbc_to_code(s, pp, end));
            if !is_wb_ignore_tail(t) {
                break;
            }
        }
        t
    };

    let mut action = WB_TABLE[from as usize][to as usize];
    if matches!(action, WbAction::CheckZwj | WbAction::SkipExtendLeft) {
        if action == WbAction::CheckZwj
            && onigenc_unicode_is_code_ctype(cto, PROP_INDEX_EXTENDEDPICTOGRAPHIC)
        {
            return false;
        }
        let from2 = back(&mut prev, from);
        // WB3d (WSegSpace + WSegSpace) does not apply across Extend/Format/ZWJ.
        if is_wb_ignore_tail(from2) || from2 == WSegSpace {
            return true;
        }
        action = WB_TABLE[from2 as usize][to as usize];
    }

    match action {
        WbAction::Break | WbAction::CheckZwj | WbAction::SkipExtendLeft => true,
        WbAction::NotBreak => false,
        WbAction::NextAhLetter => {
            !wb_get_next_main_code(enc, s, p, end).is_some_and(|(_, t)| is_wb_ahletter(t))
        }
        WbAction::PrevAhLetter => !is_wb_ahletter(back(&mut prev, Any)),
        WbAction::NextHebrew => {
            !wb_get_next_main_code(enc, s, p, end).is_some_and(|(_, t)| t == Hebrew_Letter)
        }
        WbAction::PrevHebrew => back(&mut prev, Any) != Hebrew_Letter,
        WbAction::NextNumeric => {
            !wb_get_next_main_code(enc, s, p, end).is_some_and(|(_, t)| t == Numeric)
        }
        WbAction::PrevNumeric => back(&mut prev, Any) != Numeric,
        WbAction::RiPair => {
            let mut n = 0;
            let mut q = prev;
            while let Some(pp) = onigenc_get_prev_char_head(enc, s, start, q) {
                q = pp;
                if wb_get_type(enc.mbc_to_code(s, q, end)) != Regional_Indicator {
                    break;
                }
                n += 1;
            }
            n % 2 != 0
        }
    }
}

/// `enum EGCB_TYPE`; the order matters to the range tests below.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[allow(non_camel_case_types, clippy::upper_case_acronyms)]
pub(super) enum EgcbType {
    Other,
    CR,
    LF,
    Control,
    Extend,
    Prepend,
    Regional_Indicator,
    SpacingMark,
    ZWJ,
    L,
    LV,
    LVT,
    T,
    V,
}

#[inline]
fn egcb_get_type(code: OnigCodePoint) -> EgcbType {
    static LATIN1: [EgcbType; 256] = latin1_table(&EGCB_RANGES, EgcbType::Other);
    if code < 256 {
        return LATIN1[code as usize];
    }
    static FIRST: Blocks = blocks(&EGCB_RANGES);
    range_type(&EGCB_RANGES, &FIRST, code).unwrap_or(EgcbType::Other)
}

enum EgcbBreak {
    NotBreak,
    Break,
    UndefGb11,
    UndefRiRi,
}

#[derive(Clone, Copy)]
enum EgcbAction {
    NotBreak,
    Break,
    CheckGb11,
    UndefRiRi,
}

const EGCB_TYPES: [EgcbType; 14] = [
    EgcbType::Other,
    EgcbType::CR,
    EgcbType::LF,
    EgcbType::Control,
    EgcbType::Extend,
    EgcbType::Prepend,
    EgcbType::Regional_Indicator,
    EgcbType::SpacingMark,
    EgcbType::ZWJ,
    EgcbType::L,
    EgcbType::LV,
    EgcbType::LVT,
    EgcbType::T,
    EgcbType::V,
];

const fn egcb_action(from: EgcbType, to: EgcbType) -> EgcbAction {
    use EgcbAction::*;
    use EgcbType as E;

    if matches!(from, E::Other) && matches!(to, E::Other) {
        return Break;
    }
    // GB3
    if matches!(from, E::CR) && matches!(to, E::LF) {
        return NotBreak;
    }
    // GB4, GB5
    if matches!(from, E::CR | E::LF | E::Control) || matches!(to, E::CR | E::LF | E::Control) {
        return Break;
    }
    if (from as u8) >= (E::L as u8) && (to as u8) >= (E::L as u8) {
        // GB6
        if matches!(from, E::L) && !matches!(to, E::T) {
            return NotBreak;
        }
        // GB7
        if matches!(from, E::LV | E::V) && matches!(to, E::V | E::T) {
            return NotBreak;
        }
        // GB8
        if matches!(to, E::T) && matches!(from, E::LVT | E::T) {
            return NotBreak;
        }
        return Break;
    }
    // GB9, GB9a, GB9b
    if matches!(to, E::Extend | E::ZWJ | E::SpacingMark) || matches!(from, E::Prepend) {
        return NotBreak;
    }
    // GB11
    if matches!(from, E::ZWJ) {
        return CheckGb11;
    }
    // GB12, GB13
    if matches!(from, E::Regional_Indicator) && matches!(to, E::Regional_Indicator) {
        return UndefRiRi;
    }
    // GB999
    Break
}

static EGCB_TABLE: [[EgcbAction; 14]; 14] = {
    let mut t = [[EgcbAction::Break; 14]; 14];
    let mut i = 0;
    while i < 14 {
        let mut j = 0;
        while j < 14 {
            t[EGCB_TYPES[i] as usize][EGCB_TYPES[j] as usize] =
                egcb_action(EGCB_TYPES[i], EGCB_TYPES[j]);
            j += 1;
        }
        i += 1;
    }
    t
};

/// GB1 and GB2 are outside of this function.
#[inline]
fn unicode_egcb_is_break_2code(from_code: OnigCodePoint, to_code: OnigCodePoint) -> EgcbBreak {
    let from = egcb_get_type(from_code);
    let to = egcb_get_type(to_code);
    match EGCB_TABLE[from as usize][to as usize] {
        EgcbAction::NotBreak => EgcbBreak::NotBreak,
        EgcbAction::Break => EgcbBreak::Break,
        EgcbAction::CheckGb11 => {
            if onigenc_unicode_is_code_ctype(to_code, PROP_INDEX_EXTENDEDPICTOGRAPHIC) {
                EgcbBreak::UndefGb11
            } else {
                EgcbBreak::Break
            }
        }
        EgcbAction::UndefRiRi => EgcbBreak::UndefRiRi,
    }
}

/// Is there a grapheme cluster boundary at `p`? `prev` is the head of the character before it,
/// if known.
pub fn onigenc_egcb_is_break_position(
    enc: Encoding,
    s: &[u8],
    p: usize,
    prev: Option<usize>,
    start: usize,
    end: usize,
) -> bool {
    // GB1 and GB2
    if p == start || p == end {
        return true;
    }
    let Some(mut prev) = prev.or_else(|| onigenc_get_prev_char_head(enc, s, start, p)) else {
        return true;
    };

    let from = enc.mbc_to_code(s, prev, end);
    let to = enc.mbc_to_code(s, p, end);

    if !enc.is_unicode_encoding() {
        return from != 0x0d || to != 0x0a;
    }

    match unicode_egcb_is_break_2code(from, to) {
        EgcbBreak::NotBreak => false,
        EgcbBreak::Break => true,
        EgcbBreak::UndefGb11 => {
            while let Some(pp) = onigenc_get_prev_char_head(enc, s, start, prev) {
                prev = pp;
                let from = enc.mbc_to_code(s, prev, end);
                if onigenc_unicode_is_code_ctype(from, PROP_INDEX_EXTENDEDPICTOGRAPHIC) {
                    return false;
                }
                if egcb_get_type(from) != EgcbType::Extend {
                    break;
                }
            }
            true
        }
        EgcbBreak::UndefRiRi => {
            let mut n = 0;
            while let Some(pp) = onigenc_get_prev_char_head(enc, s, start, prev) {
                prev = pp;
                if egcb_get_type(enc.mbc_to_code(s, prev, end)) != EgcbType::Regional_Indicator {
                    break;
                }
                n += 1;
            }
            n % 2 != 0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_that_of_all<T: Copy + PartialEq + core::fmt::Debug>(ranges: &[(u32, u32, T)]) {
        let first = blocks(ranges);
        let all = |code| {
            let mut holds = ranges.iter().filter(|r| (r.0..=r.1).contains(&code));
            holds.next().map(|r| r.2)
        };
        let ends = ranges.iter().step_by(if cfg!(miri) { 97 } else { 1 });
        let starts = (0..=BLOCKS as u32 + 1).step_by(if cfg!(miri) { 64 } else { 1 });
        for code in ends
            .flat_map(|r| [r.0, r.1])
            .chain(starts.map(|b| b << 8))
            .chain([0x10ffff, u32::MAX - 1])
        {
            for code in [code.saturating_sub(1), code, code + 1] {
                assert_eq!(range_type(ranges, &first, code), all(code), "{code:x}");
            }
        }
    }

    #[test]
    fn the_blocks_lead_to_the_range() {
        is_that_of_all(&EGCB_RANGES);
        is_that_of_all(&WB_RANGES);
    }

    #[test]
    fn latin1_tables_match_ranges() {
        let wb_blocks = blocks(&WB_RANGES);
        let egcb_blocks = blocks(&EGCB_RANGES);
        for code in 0..256u32 {
            assert_eq!(
                wb_get_type(code),
                range_type(&WB_RANGES, &wb_blocks, code).unwrap_or(WbType::Any),
                "wb {code:#x}"
            );
            assert_eq!(
                egcb_get_type(code),
                range_type(&EGCB_RANGES, &egcb_blocks, code).unwrap_or(EgcbType::Other),
                "egcb {code:#x}"
            );
        }
    }

    #[test]
    fn gperf_fold_and_unfold_tables_are_exact() {
        // Every entry in UNICODE_FOLDS{1,2,3} must round-trip through fold{1,2,3}_key and unfold_key.
        let mut expected_unfold = alloc::collections::BTreeMap::new();
        let mut i = 0;
        while i < UNICODE_FOLDS1.len() {
            let fold = UNICODE_FOLDS1[i];
            assert_eq!(onigenc_unicode_fold1_key(fold), Some(i), "fold1 {fold:#x}");
            let list = unfolds(&UNICODE_FOLDS1, 1, i);
            for &u in list {
                expected_unfold.insert(u, (i, 1usize));
            }
            i += 2 + list.len();
        }
        let mut i = 0;
        while i < UNICODE_FOLDS2.len() {
            let (c0, c1) = (UNICODE_FOLDS2[i], UNICODE_FOLDS2[i + 1]);
            assert_eq!(fold2_key(c0, c1), Some(i), "fold2 {c0:#x} {c1:#x}");
            assert!(can_start_fold2(c0));
            let list = unfolds(&UNICODE_FOLDS2, 2, i);
            for &u in list {
                expected_unfold.insert(u, (i, 2usize));
            }
            i += 3 + list.len();
        }
        let mut i = 0;
        while i < UNICODE_FOLDS3.len() {
            let (c0, c1, c2) = (
                UNICODE_FOLDS3[i],
                UNICODE_FOLDS3[i + 1],
                UNICODE_FOLDS3[i + 2],
            );
            assert_eq!(
                fold3_key(c0, c1, c2),
                Some(i),
                "fold3 {c0:#x} {c1:#x} {c2:#x}"
            );
            assert!(can_start_fold2(c0));
            assert!(can_start_fold3(c0));
            let list = unfolds(&UNICODE_FOLDS3, 3, i);
            for &u in list {
                expected_unfold.insert(u, (i, 3usize));
            }
            i += 4 + list.len();
        }
        let limit = if cfg!(miri) { 0x400 } else { 0x11_0000 };
        for code in (0..limit).chain([0x0100_0041, u32::MAX]) {
            assert_eq!(
                unfold_key(code),
                expected_unfold.get(&code).copied(),
                "unfold {code:#x}"
            );
        }
    }

    #[test]
    fn wb_table_handles_wsegspace_across_extend_and_zwj() {
        // WSegSpace + WSegSpace => no break (WB3d)
        let s = b"  ";
        assert!(!onigenc_wb_is_break_position(
            Encoding::Utf8,
            s,
            1,
            None,
            0,
            s.len()
        ));
        // WSegSpace + Extend + WSegSpace => break (WB3d does NOT apply across Extend!)
        let s = " \u{0301} ".as_bytes();
        assert!(!onigenc_wb_is_break_position(
            Encoding::Utf8,
            s,
            1,
            None,
            0,
            s.len()
        ));
        assert!(onigenc_wb_is_break_position(
            Encoding::Utf8,
            s,
            3,
            None,
            0,
            s.len()
        ));
        // ZWJ + Extended_Pictographic => no break (WB3c)
        let s = "\u{200d}\u{1f469}".as_bytes();
        assert!(!onigenc_wb_is_break_position(
            Encoding::Utf8,
            s,
            3,
            None,
            0,
            s.len()
        ));
        // Hebrew_Letter + Single_Quote => no break (WB7a)
        let s = "\u{05d0}'".as_bytes();
        assert!(!onigenc_wb_is_break_position(
            Encoding::Utf8,
            s,
            2,
            None,
            0,
            s.len()
        ));
    }

    #[test]
    fn std_ctype_ascii_bs_and_fold1_equivalents_match_tables() {
        for ctype in 0..=ONIGENC_MAX_STD_CTYPE {
            let mbr = CODE_RANGES[ctype as usize];
            for code in 0..128u32 {
                assert_eq!(
                    bitset_at(&STD_CTYPE_ASCII_BS[ctype as usize], code),
                    onig_is_in_code_range(mbr, code),
                    "ctype {ctype} code {code:#x}"
                );
            }
            assert_eq!(STD_CTYPE_ASCII_BS[ctype as usize][4..], [0; 4]);
        }

        // Verify `unicode_fold1_equivalents` matches `apply_case_fold1` for every entry in FOLDS1.
        let mut expected =
            alloc::collections::BTreeMap::<u32, alloc::collections::BTreeSet<u32>>::new();
        apply_case_fold1(0, false, 0, FOLDS1_NORMAL_END_INDEX, &mut |from, to| {
            expected.entry(from).or_default().insert(to[0]);
            0
        });
        apply_case_fold1(
            0,
            false,
            FOLDS1_NORMAL_END_INDEX,
            FOLDS1_END_INDEX,
            &mut |from, to| {
                expected.entry(from).or_default().insert(to[0]);
                0
            },
        );
        for (&code, want) in &expected {
            let mut got = alloc::collections::BTreeSet::new();
            if let Some(idx) = unicode_fold1_group(code, 0) {
                unicode_fold1_apply_group(idx, 0, |from, to| {
                    if from == code {
                        got.insert(to);
                    }
                });
            }
            assert_eq!(&got, want, "fold1 equivalents for {code:#x}");
        }
    }

    #[test]
    fn ranges_contains_caches_past_the_end() {
        let list = [3, 0x100, 0x1ff, 0x300, 0x3ff, 0x500, 0x5ff];
        let ranges = Ranges::from(&list[..]);
        // Repeated queries past the max (`0x5ff`) hit the cached `i == n` fast-reject path.
        assert!(!ranges.contains(0x4e00));
        assert!(!ranges.contains(0x9fff));
        assert!(!ranges.contains(0x1f600));
        // Transition back inside, before, and past again.
        assert!(ranges.contains(0x5ff));
        assert!(!ranges.contains(0x600));
        assert!(!ranges.contains(0x0080));
        assert!(ranges.contains(0x100));
        assert!(!ranges.contains(u32::MAX));
    }
}
