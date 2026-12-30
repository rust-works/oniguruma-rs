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
    byte_at, onigenc_get_prev_char_head, ApplyAllCaseFoldFunc, CaseFoldCodeItems, Encoding,
    OnigCaseFoldCodeItem,
};
use crate::types::*;

fn ascii_only(flag: OnigCaseFoldType) -> bool {
    flag & ONIGENC_CASE_FOLD_ASCII_ONLY != 0
}

fn is_ascii(code: OnigCodePoint) -> bool {
    code < 0x80
}

/// `onigenc_unicode_unfold_key`: `(index, fold_len)` for a code point that has a case folding.
fn unfold_key(code: OnigCodePoint) -> Option<(usize, usize)> {
    let i = UNFOLD_KEYS.binary_search_by_key(&code, |e| e.0).ok()?;
    let (_, index, fold_len) = UNFOLD_KEYS[i];
    Some((usize::from(index), usize::from(fold_len)))
}

/// `onigenc_unicode_fold{1,2,3}_key`: the entry of `folds` whose folded form is `codes`.
fn fold_key(keys: &[u16], folds: &[u32], codes: &[OnigCodePoint]) -> Option<usize> {
    let n = codes.len();
    let i = keys
        .binary_search_by(|&i| folds[usize::from(i)..usize::from(i) + n].cmp(codes))
        .ok()?;
    Some(usize::from(keys[i]))
}

/// `FOLDSn_UNFOLDS(i)`: an entry is `n` folded code points, a count, then that many unfoldings.
fn unfolds(folds: &[u32], n: usize, i: usize) -> &[u32] {
    let num = folds[i + n] as usize;
    &folds[i + n + 1..i + n + 1 + num]
}

/// `onigenc_unicode_fold1_key`: the `FOLDS1` entry whose folded code point is `code`.
pub(crate) fn onigenc_unicode_fold1_key(code: OnigCodePoint) -> Option<usize> {
    fold_key(&FOLD1_KEYS, &UNICODE_FOLDS1, &[code])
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
    from: usize,
    to: usize,
    f: &mut ApplyAllCaseFoldFunc<'_>,
) -> i32 {
    let mut i = from;
    while i < to {
        let fold = UNICODE_FOLDS1[i];
        if ascii_only(flag) && !is_ascii(fold) {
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
    f: &mut ApplyAllCaseFoldFunc<'_>,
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

pub(super) fn onigenc_unicode_apply_all_case_fold(
    flag: OnigCaseFoldType,
    f: &mut ApplyAllCaseFoldFunc<'_>,
) -> i32 {
    // The Turkic block is between the NORMAL_END and END indexes, and is applied as the rest is.
    let r = apply_case_fold1(flag, 0, FOLDS1_NORMAL_END_INDEX, f);
    if r != 0 {
        return r;
    }
    let r = apply_case_fold1(flag, FOLDS1_NORMAL_END_INDEX, FOLDS1_END_INDEX, f);
    if r != 0 {
        return r;
    }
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
            byte_len,
            code_len: N,
            code,
        };
        self.n += 1;
    }
}

/// Each code point that can stand for `fold`: itself and its single-character unfoldings.
fn spellings(fold: OnigCodePoint) -> ([OnigCodePoint; 4], usize) {
    let mut cs = [fold, 0, 0, 0];
    let mut n = 1;
    if let Some(i) = fold_key(&FOLD1_KEYS, &UNICODE_FOLDS1, &[fold]) {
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
    let mut codes = [fold_of(code), 0, 0];

    if flag & INTERNAL_ONIGENC_CASE_FOLD_MULTI_CHAR != 0 && p < end {
        orig_codes[1] = enc.mbc_to_code(s, p, end);
        let len = enc.mbc_enc_len(s, p);
        lens[1] = lens[0] + len;
        codes[1] = fold_of(orig_codes[1]);
        p += len;

        if p < end {
            orig_codes[2] = enc.mbc_to_code(s, p, end);
            let len = enc.mbc_enc_len(s, p);
            lens[2] = lens[1] + len;
            codes[2] = fold_of(orig_codes[2]);

            if let Some(index) = fold_key(&FOLD3_KEYS, &UNICODE_FOLDS3, &codes) {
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

        if let Some(index) = fold_key(&FOLD2_KEYS, &UNICODE_FOLDS2, &codes[..2]) {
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
            if let Some(index) = fold_key(&FOLD1_KEYS, &UNICODE_FOLDS1, &orig_codes[..1]) {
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
pub fn onig_is_in_code_range(ranges: &[OnigCodePoint], code: OnigCodePoint) -> bool {
    let i = first_up_to(ranges, code);
    i < ranges[0] as usize && code >= ranges[1 + i * 2]
}

/// The first of `ranges` that does not end below `code`, or how many there are.
fn first_up_to(ranges: &[OnigCodePoint], code: OnigCodePoint) -> usize {
    let data = &ranges[1..];
    let (mut low, mut high) = (0, ranges[0] as usize);
    while low < high {
        let x = (low + high) >> 1;
        if code > data[x * 2 + 1] {
            low = x + 1;
        } else {
            high = x;
        }
    }
    low
}

/// The ranges of a class in a compiled program: `[n, from1, to1, ...]`, as
/// `onig_is_in_code_range` takes them.
///
/// It remembers in which range, or in the gap before which, the last code point was: text stays
/// in one script for a while, and then the next one is there too. That is only a hint; every
/// value of it is right, whichever thread it is from.
#[derive(Debug)]
pub struct Ranges {
    ranges: Box<[OnigCodePoint]>,
    last: AtomicU32,
}

impl Ranges {
    #[inline]
    pub(crate) fn contains(&self, code: OnigCodePoint) -> bool {
        let data = &self.ranges[1..];
        let i = self.last.load(Relaxed) as usize;
        if let Some(&[from, to]) = data.get(i * 2..).and_then(|d| d.first_chunk()) {
            if code <= to && (i == 0 || code > data[i * 2 - 1]) {
                return code >= from;
            }
        }
        self.search(code)
    }

    /// The bytes from 0x80 on that a character of these can start with in UTF-8, as the upper half
    /// of a `BitSet`: also in a form that is longer than it has to be.
    pub(crate) fn lead_bytes(&self) -> [u32; 4] {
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
        let (mut ranges, _) = self.ranges[1..].as_chunks::<2>();
        debug_assert!(self.ranges[1..].is_sorted());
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
        let n = self.ranges[0] as usize;
        let i = first_up_to(&self.ranges, code);
        if i < n {
            self.last.store(i as u32, Relaxed);
        }
        i < n && code >= self.ranges[1 + i * 2]
    }
}

impl From<&[OnigCodePoint]> for Ranges {
    fn from(ranges: &[OnigCodePoint]) -> Self {
        Ranges {
            ranges: ranges.into(),
            last: AtomicU32::new(0),
        }
    }
}

impl Deref for Ranges {
    type Target = [OnigCodePoint];

    fn deref(&self) -> &[OnigCodePoint] {
        &self.ranges
    }
}

impl Clone for Ranges {
    fn clone(&self) -> Self {
        Ranges::from(&self.ranges[..])
    }
}

impl PartialEq for Ranges {
    fn eq(&self, other: &Self) -> bool {
        self.ranges == other.ranges
    }
}

impl Eq for Ranges {}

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

/// `onigenc_unicode_is_code_ctype` for `ONIGENC_CTYPE_WORD`, by a table where there is one.
#[inline]
/// `is_code_word` for 0x80 to 0xff, a bit for each.
pub(crate) fn words_below_256() -> [u32; 4] {
    let w = &WORD_BELOW_10000;
    [w[4], w[5], w[6], w[7]]
}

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
fn hash(name: &[u8]) -> usize {
    let asso = |i: usize| usize::from(names::ASSO_VALUES[i]);
    let len = name.len();
    let mut h = len;
    for at in [15, 11, 5, 4, 2, 1] {
        if len > at {
            h += asso(usize::from(name[at]));
        }
    }
    h += asso(usize::from(name[0]) + 2);
    h + asso(usize::from(name[len - 1]))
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
    if (name[0] ^ pool[0]) & !32 != 0 {
        return None;
    }
    for (i, &c) in name.iter().enumerate() {
        let (c1, c2) = (
            c.to_ascii_lowercase(),
            byte_at(pool, i).to_ascii_lowercase(),
        );
        if c1 != 0 && c1 == c2 {
            continue;
        }
        if c1 != c2 {
            return None;
        }
        break;
    }
    // C reads past the last name here; that is never taken as the terminator.
    (pool.get(len) == Some(&0)).then_some(OnigCtype::from(ctype))
}

pub(super) fn onigenc_unicode_property_name_to_ctype(
    enc: Encoding,
    s: &[u8],
    mut p: usize,
    end: usize,
) -> i32 {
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

fn wb_get_type(code: OnigCodePoint) -> WbType {
    static FIRST: Blocks = blocks(&WB_RANGES);
    range_type(&WB_RANGES, &FIRST, code).unwrap_or(WbType::Any)
}

fn is_wb_ignore_tail(t: WbType) -> bool {
    matches!(t, WbType::Extend | WbType::Format | WbType::ZWJ)
}

fn is_wb_ahletter(t: WbType) -> bool {
    matches!(t, WbType::ALetter | WbType::Hebrew_Letter)
}

fn is_wb_midnumletq(t: WbType) -> bool {
    matches!(t, WbType::MidNumLet | WbType::Single_Quote)
}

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
    let mut from = wb_get_type(enc.mbc_to_code(s, prev, end));
    let to = wb_get_type(cto);

    // short cut
    if from == Any && to == Any {
        return true;
    }
    // WB3: CR + LF
    if from == CR && to == LF {
        return false;
    }
    // WB3a: (Newline|CR|LF) /
    if matches!(from, Newline | CR | LF) {
        return true;
    }
    // WB3b: / (Newline|CR|LF)
    if matches!(to, Newline | CR | LF) {
        return true;
    }
    // WB3c: ZWJ + {Extended_Pictographic}
    if from == ZWJ && onigenc_unicode_is_code_ctype(cto, PROP_INDEX_EXTENDEDPICTOGRAPHIC) {
        return false;
    }
    // WB3d: WSegSpace + WSegSpace
    if from == WSegSpace && to == WSegSpace {
        return false;
    }
    // WB4: X (Extend|Format|ZWJ)* -> X
    if is_wb_ignore_tail(to) {
        return false;
    }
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
    if is_wb_ignore_tail(from) {
        from = back(&mut prev, from);
    }
    let next_is = |pred: &dyn Fn(WbType) -> bool| {
        wb_get_next_main_code(enc, s, p, end).is_some_and(|(_, t)| pred(t))
    };

    if is_wb_ahletter(from) {
        // WB5: AHLetter + AHLetter
        if is_wb_ahletter(to) {
            return false;
        }
        // WB6: AHLetter + (MidLetter | MidNumLetQ) AHLetter
        if (to == MidLetter || is_wb_midnumletq(to)) && next_is(&is_wb_ahletter) {
            return false;
        }
    }

    // WB7: AHLetter (MidLetter | MidNumLetQ) + AHLetter
    if (from == MidLetter || is_wb_midnumletq(from))
        && is_wb_ahletter(to)
        && is_wb_ahletter(back(&mut prev, Any))
    {
        return false;
    }

    if from == Hebrew_Letter {
        // WB7a: Hebrew_Letter + Single_Quote
        if to == Single_Quote {
            return false;
        }
        // WB7b: Hebrew_Letter + Double_Quote Hebrew_Letter
        if to == Double_Quote && next_is(&|t| t == Hebrew_Letter) {
            return false;
        }
    }

    // WB7c: Hebrew_Letter Double_Quote + Hebrew_Letter
    if from == Double_Quote && to == Hebrew_Letter && back(&mut prev, Any) == Hebrew_Letter {
        return false;
    }

    if to == Numeric {
        // WB8: Numeric + Numeric
        if from == Numeric {
            return false;
        }
        // WB9: AHLetter + Numeric
        if is_wb_ahletter(from) {
            return false;
        }
        // WB11: Numeric (MidNum | MidNumLetQ) + Numeric
        if (from == MidNum || is_wb_midnumletq(from)) && back(&mut prev, Any) == Numeric {
            return false;
        }
    }

    if from == Numeric {
        // WB10: Numeric + AHLetter
        if is_wb_ahletter(to) {
            return false;
        }
        // WB12: Numeric + (MidNum | MidNumLetQ) Numeric
        if (to == MidNum || is_wb_midnumletq(to)) && next_is(&|t| t == Numeric) {
            return false;
        }
    }

    // WB13: Katakana + Katakana
    if from == Katakana && to == Katakana {
        return false;
    }
    // WB13a: (AHLetter | Numeric | Katakana | ExtendNumLet) + ExtendNumLet
    if (is_wb_ahletter(from) || matches!(from, Numeric | Katakana | ExtendNumLet))
        && to == ExtendNumLet
    {
        return false;
    }
    // WB13b: ExtendNumLet + (AHLetter | Numeric | Katakana)
    if from == ExtendNumLet && (is_wb_ahletter(to) || matches!(to, Numeric | Katakana)) {
        return false;
    }

    // WB15: sot (RI RI)* RI + RI, WB16: [^RI] (RI RI)* RI + RI
    if from == Regional_Indicator && to == Regional_Indicator {
        let mut n = 0;
        let mut q = prev;
        while let Some(pp) = onigenc_get_prev_char_head(enc, s, start, q) {
            q = pp;
            if wb_get_type(enc.mbc_to_code(s, q, end)) != Regional_Indicator {
                break;
            }
            n += 1;
        }
        if n % 2 == 0 {
            return false;
        }
    }

    // WB999: Any / Any
    true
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

fn egcb_get_type(code: OnigCodePoint) -> EgcbType {
    static FIRST: Blocks = blocks(&EGCB_RANGES);
    range_type(&EGCB_RANGES, &FIRST, code).unwrap_or(EgcbType::Other)
}

enum EgcbBreak {
    NotBreak,
    Break,
    UndefGb11,
    UndefRiRi,
}

/// GB1 and GB2 are outside of this function.
fn unicode_egcb_is_break_2code(from_code: OnigCodePoint, to_code: OnigCodePoint) -> EgcbBreak {
    use EgcbBreak::*;
    use EgcbType as E;

    let from = egcb_get_type(from_code);
    let to = egcb_get_type(to_code);
    let is_control = |t| matches!(t, E::CR | E::LF | E::Control);

    // short cut
    if from == E::Other && to == E::Other {
        return Break;
    }
    // GB3
    if from == E::CR && to == E::LF {
        return NotBreak;
    }
    // GB4, GB5
    if is_control(from) || is_control(to) {
        return Break;
    }
    if from >= E::L && to >= E::L {
        // GB6
        if from == E::L && to != E::T {
            return NotBreak;
        }
        // GB7
        if matches!(from, E::LV | E::V) && matches!(to, E::V | E::T) {
            return NotBreak;
        }
        // GB8
        if to == E::T && matches!(from, E::LVT | E::T) {
            return NotBreak;
        }
        return Break;
    }
    // GB9, GB9a, GB9b
    if matches!(to, E::Extend | E::ZWJ | E::SpacingMark) || from == E::Prepend {
        return NotBreak;
    }
    // GB11
    if from == E::ZWJ {
        if onigenc_unicode_is_code_ctype(to_code, PROP_INDEX_EXTENDEDPICTOGRAPHIC) {
            return UndefGb11;
        }
        return Break;
    }
    // GB12, GB13
    if from == E::Regional_Indicator && to == E::Regional_Indicator {
        return UndefRiRi;
    }
    // GB999
    Break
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
}
