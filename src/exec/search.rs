//! `onig_search_with_param`: where a match can start, found with the optimization info, and
//! `match_at` at each such place.

use super::one_pass::{self, Bounds, Light, More};
use super::stack::INVALID;
use super::vm::{match_at, ptr_num, MatchArg, Now};
use super::{lengthen, MatchParam, Region, RegionRef, INLINE_MEM};
use crate::compile::{First, Literal, Mode, OnePass, OptimizeType, Regex, SHORT};
use crate::enc::{
    onigenc_get_prev_char_head, onigenc_get_right_adjust_char_head, onigenc_step_back, Encoding,
};
use crate::simd;
use crate::types::*;
use alloc::vec::Vec;
use core::cell::Cell;

fn slow_search(
    enc: Encoding,
    target: &[u8],
    str: &[u8],
    text: usize,
    text_range: usize,
) -> Option<usize> {
    let end = (str.len() as isize - (target.len() as isize - 1)).min(text_range as isize);
    let mut s = text;
    while (s as isize) < end {
        if str[s..].starts_with(target) {
            return Some(s);
        }
        s += enc.mbc_enc_len(str, s);
    }
    None
}

/// What C's `slow_search_backward` finds: the last character head at `text_start` or before it,
/// not before `text` (nor `adjust_text` after the first step), where `target` is.
///
/// Not C's algorithm, which steps back one character at a time. In UTF-8, `left_adjust_char_head`
/// skips only continuation bytes (`0x80..=0xbf`) above `adjust_text`, so any match whose first
/// byte is a lead byte is already a character head; one starting with a continuation byte can
/// only be at `text_start` or `adjust_text`.
fn slow_search_backward(
    enc: Encoding,
    target: &[u8],
    pair: (u8, u8),
    str: &[u8],
    text: usize,
    adjust_text: usize,
    text_start: usize,
) -> Option<usize> {
    let max_s = str.len().checked_sub(target.len())?;
    let mut s = if max_s > text_start {
        text_start
    } else {
        enc.left_adjust_char_head(str, adjust_text, max_s)
    };
    if s < text {
        return None;
    }
    // Check `s` first: when `max_s > text_start`, `text_start` is not left-adjusted and may be a
    // continuation byte or before `adjust_text`.
    if simd::starts_with(&str[s..], target) {
        return Some(s);
    }
    s = onigenc_get_prev_char_head(enc, str, adjust_text, s)?;
    if s < text {
        return None;
    }
    let low = text.max(adjust_text);
    if enc == Encoding::Utf8 && target[0] & 0xc0 == 0x80 {
        return (low == adjust_text && simd::starts_with(&str[adjust_text..], target))
            .then_some(adjust_text);
    }
    let places = s - low + 1;
    let hay = &str[low..s + target.len()];
    let at = if places <= WORD {
        rfind_exact_near(target, hay, places)?
    } else if let (&[c], Some(near)) = (target, hay.last_chunk()) {
        // it often is one of the last few bytes
        match last_of(u64::from_le_bytes(*near), c) {
            Some(at) => hay.len() - WORD + at,
            None => simd::rfind_exact(target, pair, &hay[..hay.len() - WORD])?,
        }
    } else {
        simd::rfind_exact(target, pair, hay)?
    };
    Some(low + at)
}

/// Whether `target` ends at `p` of `str`.
#[inline]
fn ends_at(str: &[u8], p: usize, target: &[u8]) -> bool {
    p + 1 >= target.len() && str.get(p + 1 - target.len()..=p) == Some(target)
}

fn sunday_quick_search_step_forward(
    reg: &Regex,
    target: &[u8],
    str: &[u8],
    text: usize,
    text_range: usize,
) -> Option<usize> {
    let text_end = str.len() as isize;
    let tlen1 = target.len() - 1;
    let mut end = text_range as isize;
    if tlen1 as isize > text_end - end {
        end = text_end - tlen1 as isize;
    }
    let (map, map_offset) = reg.map();
    let map_offset = map_offset as usize;
    let last = target[tlen1];
    let mut s = text;
    while (s as isize) < end {
        let se = s + tlen1;
        if str[se] == last && ends_at(str, se, target) {
            return Some(s);
        }
        if se + map_offset >= str.len() {
            break;
        }
        let next = s + usize::from(map[usize::from(str[se + map_offset])]);
        if (next as isize) < end {
            s = onigenc_get_right_adjust_char_head(reg.enc, str, s, next);
        } else {
            break;
        }
    }
    None
}

/// What `sunday_quick_search` finds: the first place at `text` or after it and before
/// `text_range` where `target` is.
///
/// Not C's algorithm, which looks up how far to skip a place at a time. This looks for two bytes
/// of `target` at many places at once, and compares the rest where both are.
#[inline]
fn find_exact(
    target: &[u8],
    pair: (u8, u8),
    str: &[u8],
    text: usize,
    text_range: usize,
) -> Option<usize> {
    let places = str
        .len()
        .checked_sub(target.len() - 1)?
        .min(text_range)
        .checked_sub(text)?;
    let hay = &str[text..text + places + target.len() - 1];
    let at = if places <= WORD {
        find_exact_near(target, hay, places)?
    } else if let (&[c], Some(near)) = (target, hay.first_chunk()) {
        // it often is one of the next
        match first_of(u64::from_le_bytes(*near), c) {
            Some(at) => at,
            None => simd::find_exact(target, pair, hay)?,
        }
    } else {
        simd::find_exact(target, pair, hay)?
    };
    Some(text + at)
}

/// The same where `\z` or `\Z` comes after it, for a search from `start`.
fn find_at_end(reg: &Regex, str: &[u8], start: usize) -> Option<usize> {
    let has_newline = reg.literal == Literal::AtLastLine && str.last() == Some(&b'\n');
    // It has no newline, so this is the one place.
    let end = str.len() - usize::from(has_newline);
    let at = end.checked_sub(reg.exact.len())?;
    let is_there = at >= start && simd::starts_with(&str[at..], &reg.exact);
    // A string can start inside of a character, where `end_buf` does not.
    let is_head = || at == start || onigenc_get_right_adjust_char_head(reg.enc, str, 0, at) == at;
    (is_there && is_head()).then_some(at)
}

/// A search from `start` to the end for a single `takes_one` character followed by `\z` or `\Z`,
/// when the trailing bytes are ASCII (or ASCII encoding). Returns `Err(())` to fall back to the
/// general path when non-ASCII or potentially malformed UTF-8 bytes sit near the end.
#[inline]
fn find_char_at_end(reg: &Regex, str: &[u8], start: usize) -> Result<Option<(usize, usize)>, ()> {
    let end = str.len();
    if start >= end {
        return Ok(None);
    }
    let semi = reg.literal == Literal::CharAtLastLine;
    let has_newline = semi && str[end - 1] == b'\n';
    let last = end - usize::from(has_newline);
    if reg.enc != Encoding::Ascii && !str[last.saturating_sub(6).max(start)..end].is_ascii() {
        return Err(());
    }
    if last >= 1 {
        let p = last - 1;
        if p >= start {
            if let Some(e) = one_pass::step_one(&reg.ops[0], reg.enc, str, p) {
                if e == last {
                    return Ok(Some((p, last)));
                }
            }
        }
    }
    if has_newline {
        let p = end - 1;
        if let Some(e) = one_pass::step_one(&reg.ops[0], reg.enc, str, p) {
            if e == end {
                return Ok(Some((p, end)));
            }
        }
    }
    Ok(None)
}

const WORD: usize = 8;

/// The first of the bytes of `word` that is `c`.
#[inline(always)]
fn first_of(word: u64, c: u8) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;

    let x = word ^ (LO * u64::from(c));
    // the bits above the first can be wrong
    let zeros = x.wrapping_sub(LO) & !x & LO << 7;
    (zeros != 0).then(|| zeros.trailing_zeros() as usize / 8)
}

/// `find_exact` where there are no more than 8 places, the first `places` of `hay`, and no byte
/// after what the last one needs.
///
/// Most searches of short subjects come here: it has no loop unless there is something to find.
#[inline]
fn find_exact_near(target: &[u8], hay: &[u8], places: usize) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;

    if places == 0 {
        return None;
    }
    let tail = target.len() - 1;
    // The bytes at the 8 places, and those where the last byte of `target` would be, each in a
    // word; what is past the last place is no matter.
    let (heads, tails) = match (hay.first_chunk(), hay.last_chunk()) {
        (Some(a), Some(b)) => (
            u64::from_le_bytes(*a),
            u64::from_le_bytes(*b) >> ((WORD - places) * 8),
        ),
        _ => {
            let w = short_word(hay);
            (w, w >> (tail * 8))
        }
    };
    let x = (heads ^ (LO * u64::from(target[0]))) | (tails ^ (LO * u64::from(target[tail])));
    // The lowest bit set is that of the first place where both bytes are, and those above it can
    // be wrong.
    let mut m = x.wrapping_sub(LO) & !x & (LO << 7) & (u64::MAX >> ((WORD - places) * 8));
    while m != 0 {
        let p = m.trailing_zeros() as usize / 8;
        if simd::starts_with(&hay[p..], target) {
            return Some(p);
        }
        m &= m - 1;
    }
    None
}

/// The last of the bytes of `word` that is `c`.
#[inline(always)]
fn last_of(word: u64, c: u8) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = LO << 7;

    let x = word ^ (LO * u64::from(c));
    let zeros = !(((x & !HI).wrapping_add(!HI)) | x) & HI;
    (zeros != 0).then(|| zeros.ilog2() as usize / 8)
}

/// `rfind_exact` where there are no more than 8 places, the first `places` of `hay`, and no byte
/// after what the last one needs.
#[inline]
fn rfind_exact_near(target: &[u8], hay: &[u8], places: usize) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = LO << 7;

    if places == 0 {
        return None;
    }
    let tail = target.len() - 1;
    let (heads, tails) = match (hay.first_chunk(), hay.last_chunk()) {
        (Some(a), Some(b)) => (
            u64::from_le_bytes(*a),
            u64::from_le_bytes(*b) >> ((WORD - places) * 8),
        ),
        _ => {
            let w = short_word(hay);
            (w, w >> (tail * 8))
        }
    };
    let x = (heads ^ (LO * u64::from(target[0]))) | (tails ^ (LO * u64::from(target[tail])));
    let mut m = !(((x & !HI).wrapping_add(!HI)) | x) & HI & (u64::MAX >> ((WORD - places) * 8));
    while m != 0 {
        let bit = m.ilog2() as usize;
        let p = bit / 8;
        if simd::starts_with(&hay[p..], target) {
            return Some(p);
        }
        m &= !(1u64 << bit);
    }
    None
}

/// Fewer than 8 bytes, the first one lowest, and zeros above them.
#[inline]
fn short_word(b: &[u8]) -> u64 {
    if let (Some(lo), Some(hi)) = (b.first_chunk(), b.last_chunk()) {
        let (lo, hi) = (u32::from_le_bytes(*lo), u32::from_le_bytes(*hi));
        u64::from(lo) | u64::from(hi) << ((b.len() - 4) * 8)
    } else {
        // 1 to 3 bytes: the first, the middle and the last one are all of them
        let n = b.len();
        if n == 0 {
            return 0;
        }
        u64::from(b[0]) | u64::from(b[n / 2]) << (n / 2 * 8) | u64::from(b[n - 1]) << ((n - 1) * 8)
    }
}

/// The first character at `text` or after it and before `text_range` whose first byte is in the
/// map.
///
/// C looks at one character after another. This does so for a few, and then looks for the next
/// byte of the map wherever it is, and checks that C would have come by there: it steps over the
/// length that a lead byte announces, whatever follows, so in text that is not valid UTF-8 a
/// byte of the map can be inside a character.
fn map_search(reg: &Regex, str: &[u8], text: usize, text_range: usize) -> Option<usize> {
    /// As many as it takes for `simd::find` to be worth the call.
    const NEAR: usize = 4;

    let (enc, map) = (reg.enc, &reg.map_set);
    let range = text_range.min(str.len());
    let mut s = text;
    loop {
        for _ in 0..NEAR {
            if s >= range {
                return None;
            }
            if bitset_at(map, u32::from(str[s])) {
                return Some(s);
            }
            s += enc.mbc_enc_len(str, s);
        }
        let p = s + simd::find(map, str.get(s..range)?)?;
        s = char_head_from(enc, str, s, p);
        if s == p {
            return Some(p);
        }
    }
}

/// The first character at `text` or after it and before `text_range` where `teddy` matches,
/// stepping over characters as C does so that in malformed UTF-8 a match inside a character is
/// skipped.
pub(crate) fn teddy_search(
    reg: &Regex,
    teddy: &simd::Teddy,
    str: &[u8],
    text: usize,
    text_range: usize,
) -> Option<usize> {
    const NEAR: usize = 4;

    let enc = reg.enc;
    let k = teddy.len();
    let limit = str.len().checked_sub(k - 1)?.min(text_range);
    let mut s = text;
    loop {
        for _ in 0..NEAR {
            if s >= limit {
                return None;
            }
            if bitset_at(&reg.map_set, u32::from(str[s])) && teddy.matches_at(&str[s..]) {
                return Some(s);
            }
            s += enc.mbc_enc_len(str, s);
        }
        let places = limit.checked_sub(s)?;
        if places == 0 {
            return None;
        }
        let hay = &str[s..s + places + k - 1];
        let p = s + simd::find_teddy(teddy, hay)?;
        s = char_head_from(enc, str, s, p);
        if s == p {
            if bitset_at(&reg.map_set, u32::from(str[p])) {
                return Some(p);
            }
            s += enc.mbc_enc_len(str, s);
        }
    }
}

/// Where going from character to character from `s`, which is not above `p`, first gets to `p`
/// or past it.
#[inline(always)]
fn char_head_from(enc: Encoding, str: &[u8], s: usize, p: usize) -> usize {
    if enc == Encoding::Ascii {
        return p;
    }
    let n = p - s;
    let over = (n >= 1 && matches!(str[p - 1], 0xc0..=0xf4))
        || (n >= 2 && matches!(str[p - 2], 0xe0..=0xf4))
        || (n >= 3 && matches!(str[p - 3], 0xf0..=0xf4));
    if !over {
        return p;
    }
    char_head_from_slow(str, s, p)
}

#[cold]
#[inline(never)]
fn char_head_from_slow(str: &[u8], s: usize, p: usize) -> usize {
    // Back to a place that no byte before it reaches over: the way from `s` goes through it.
    let mut q = p;
    while let Some(over) =
        (s.max(q.saturating_sub(3))..q).find(|&i| i + Encoding::Utf8.mbc_enc_len(str, i) > q)
    {
        q = over;
    }
    while q < p {
        q += Encoding::Utf8.mbc_enc_len(str, q);
    }
    q
}

/// The last character head at `text_start` or before it, not before `text` (nor `adjust_text`
/// after the first step), whose first byte is in the map.
///
/// C looks at one character after another. This does so for a few, and then looks for the last
/// byte of the map with `simd::rfind`. In UTF-8, `left_adjust_char_head` skips only continuation
/// bytes (`0x80..=0xbf`) above `adjust_text`, so clearing those bits in the map finds the exact
/// last visited character head in one scan, with `adjust_text` checked last if needed.
fn map_search_backward(
    enc: Encoding,
    map: &BitSet,
    str: &[u8],
    text: usize,
    adjust_text: usize,
    text_start: usize,
) -> Option<usize> {
    /// As many as it takes for `simd::rfind` to be worth the call.
    const NEAR: usize = 4;

    let mut s = text_start;
    for _ in 0..NEAR {
        if s < text {
            return None;
        }
        if bitset_at(map, u32::from(str.get(s).copied().unwrap_or(0))) {
            return Some(s);
        }
        s = onigenc_get_prev_char_head(enc, str, adjust_text, s)?;
    }
    while s >= str.len() {
        if s < text {
            return None;
        }
        if bitset_at(map, 0) {
            return Some(s);
        }
        s = onigenc_get_prev_char_head(enc, str, adjust_text, s)?;
    }
    if s < text {
        return None;
    }
    let low = text.max(adjust_text);
    let hay = &str[low..=s];
    match enc {
        Encoding::Ascii => simd::rfind(map, hay).map(|i| low + i),
        Encoding::Utf8 => {
            if map[4] | map[5] == 0 {
                return simd::rfind(map, hay).map(|i| low + i);
            }
            let mut lead_map = *map;
            lead_map[4] = 0;
            lead_map[5] = 0;
            if let Some(i) = simd::rfind(&lead_map, hay) {
                return Some(low + i);
            }
            (low == adjust_text && bitset_at(map, u32::from(str[adjust_text])))
                .then_some(adjust_text)
        }
    }
}

/// The range of start positions around the next place the optimization found. `low` means
/// nothing when `dist_max` is infinite.
#[derive(Clone, Copy)]
struct LowHigh {
    low: usize,
    high: usize,
}

fn forward_search(
    reg: &Regex,
    str: &[u8],
    start: usize,
    range: usize,
    use_teddy: bool,
) -> Option<LowHigh> {
    let enc = reg.enc;
    let end = str.len();
    let dist_min = reg.dist_min as usize;
    let mut pprev = None;

    let mut p = start;
    if reg.dist_min != 0 {
        if end as i64 - p as i64 <= i64::from(reg.dist_min) {
            return None;
        }
        if enc.is_singlebyte() {
            p += dist_min;
        } else {
            let q = p + dist_min;
            while p < q {
                p += enc.mbc_enc_len(str, p);
            }
        }
    }

    loop {
        let found = match reg.optimize {
            OptimizeType::Str => slow_search(enc, &reg.exact, str, p, range),
            OptimizeType::StrFast => find_exact(&reg.exact, reg.exact_pair, str, p, range),
            OptimizeType::StrFastStepForward => {
                sunday_quick_search_step_forward(reg, &reg.exact, str, p, range)
            }
            OptimizeType::Map => match if use_teddy {
                reg.teddy.as_deref()
            } else {
                None
            } {
                Some(teddy) => teddy_search(reg, teddy, str, p, range),
                None => map_search(reg, str, p, range),
            },
            OptimizeType::None => Some(p),
        };
        p = found.filter(|&p| p < range)?;

        let retry_gate = if p as i64 - (start as i64) < i64::from(reg.dist_min) {
            true
        } else {
            match reg.sub_anchor {
                ANCR_BEGIN_LINE => {
                    p != 0
                        && !onigenc_get_prev_char_head(enc, str, pprev.unwrap_or(0), p)
                            .is_some_and(|prev| enc.is_mbc_newline(str, prev, end))
                }
                ANCR_END_LINE => p != end && !enc.is_mbc_newline(str, p, end),
                _ => false,
            }
        };
        if !retry_gate {
            break;
        }
        pprev = Some(p);
        p += enc.mbc_enc_len(str, p);
    }

    Some(starts_of(reg, str, start, p))
}

/// Where a match starts, from `start` on, for which the optimization has found `p`.
#[inline]
fn starts_of(reg: &Regex, str: &[u8], start: usize, p: usize) -> LowHigh {
    let mut r = LowHigh { low: 0, high: 0 };
    if reg.dist_max == 0 {
        r.low = p;
        r.high = p;
    } else {
        if reg.dist_max != INFINITE_LEN {
            let dist_max = reg.dist_max as usize;
            if p < dist_max {
                r.low = 0;
            } else {
                r.low = p - dist_max;
                if r.low > start {
                    r.low = onigenc_get_right_adjust_char_head(reg.enc, str, start, r.low);
                }
            }
        }
        // no need to adjust `high`, which is only a range check
        r.high = p.saturating_sub(reg.dist_min as usize);
    }
    r
}

fn backward_search(
    reg: &Regex,
    str: &[u8],
    s: usize,
    range: usize,
    adjrange: usize,
) -> Option<LowHigh> {
    let enc = reg.enc;
    let end = str.len();
    let mut p = s;

    loop {
        p = match reg.optimize {
            OptimizeType::Map => map_search_backward(enc, &reg.map_set, str, range, adjrange, p)?,
            OptimizeType::None => p,
            _ => slow_search_backward(enc, &reg.exact, reg.exact_pair, str, range, adjrange, p)?,
        };

        match reg.sub_anchor {
            ANCR_BEGIN_LINE => {
                if p != 0 {
                    if let Some(prev) = onigenc_get_prev_char_head(enc, str, 0, p) {
                        if !enc.is_mbc_newline(str, prev, end) {
                            p = prev;
                            continue;
                        }
                    }
                }
            }
            ANCR_END_LINE if p != end && !enc.is_mbc_newline(str, p, end) => {
                p = onigenc_get_prev_char_head(enc, str, adjrange, p)?;
                continue;
            }
            _ => {}
        }
        break;
    }

    let mut r = LowHigh { low: 0, high: 0 };
    if reg.dist_max != INFINITE_LEN {
        r.low = p.saturating_sub(reg.dist_max as usize);
        r.high = if reg.dist_min != 0 {
            p.saturating_sub(reg.dist_min as usize)
        } else {
            p
        };
        r.high = onigenc_get_right_adjust_char_head(enc, str, adjrange, r.high);
    }
    Some(r)
}

/// Minimum number of capture groups to defer `Region::clear()` into `search_deferred`.
/// Below this threshold, eager clearing is cheaper than the deferred-clear dispatch and guard,
/// keeping `onig_search_with_param` free of `DeferredRegion` / `Drop` and atomic loads.
const DEFER_CLEAR_MIN_GROUPS: i32 = 8;

/// Abstraction over an eagerly cleared `Region` (`ClearedRegion`, no `Drop`) and a deferred-clear
/// `Region` (`DeferredRegion`, cleared on drop or fallback if `one_pass` did not overwrite every
/// slot). Monomorphizing `search_body` over this trait keeps `onig_search_with_param` completely
/// free of `Drop` glue and `needs_clear` branches when `reg.num_mem < DEFER_CLEAR_MIN_GROUPS`.
trait SearchRegion<'a, 'r> {
    const DEFERRED: bool;

    fn clear_and_get(&mut self) -> Option<&mut RegionRef<'r>>;
    fn get_unchecked(&mut self) -> Option<&mut RegionRef<'r>>;
    fn mark_all_written(&mut self);
    fn into_cleared(self) -> Option<&'a mut RegionRef<'r>>;
}

#[repr(transparent)]
struct ClearedRegion<'a, 'r>(Option<&'a mut RegionRef<'r>>);

impl<'a, 'r> SearchRegion<'a, 'r> for ClearedRegion<'a, 'r> {
    const DEFERRED: bool = false;

    #[inline(always)]
    fn clear_and_get(&mut self) -> Option<&mut RegionRef<'r>> {
        self.0.as_deref_mut()
    }

    #[inline(always)]
    fn get_unchecked(&mut self) -> Option<&mut RegionRef<'r>> {
        self.0.as_deref_mut()
    }

    #[inline(always)]
    fn mark_all_written(&mut self) {}

    #[inline(always)]
    fn into_cleared(self) -> Option<&'a mut RegionRef<'r>> {
        self.0
    }
}

/// A `RegionRef` whose `clear()` was deferred because `one_pass` with `all_groups_set()` may
/// overwrite every slot `0..=num_mem` on match. Dropping while still deferred clears it, so no
/// early return, mismatch, error, or fallback path can ever expose stale spans.
struct DeferredRegion<'a, 'r> {
    region: Option<&'a mut RegionRef<'r>>,
    needs_clear: bool,
}

impl<'a, 'r> DeferredRegion<'a, 'r> {
    #[inline(always)]
    fn new(region: &'a mut RegionRef<'r>) -> Self {
        Self {
            region: Some(region),
            needs_clear: true,
        }
    }

    #[cold]
    #[inline(never)]
    fn clear_slow(&mut self) {
        if let Some(r) = self.region.as_deref_mut() {
            r.clear();
        }
        self.needs_clear = false;
    }
}

impl<'a, 'r> SearchRegion<'a, 'r> for DeferredRegion<'a, 'r> {
    const DEFERRED: bool = true;

    /// Ensures the region is cleared to `ONIG_REGION_NOTPOS` before returning it.
    #[inline(always)]
    fn clear_and_get(&mut self) -> Option<&mut RegionRef<'r>> {
        if self.needs_clear {
            self.clear_slow();
            self.needs_clear = false;
        }
        self.region.as_deref_mut()
    }

    /// Returns the region without clearing (caller must overwrite all `0..=num_mem` slots and call
    /// `mark_all_written`).
    #[inline(always)]
    fn get_unchecked(&mut self) -> Option<&mut RegionRef<'r>> {
        self.region.as_deref_mut()
    }

    #[inline(always)]
    fn mark_all_written(&mut self) {
        self.needs_clear = false;
    }

    /// Ensures the region is cleared and moves it out for a handoff (`general_search` or retry).
    #[inline(always)]
    fn into_cleared(mut self) -> Option<&'a mut RegionRef<'r>> {
        if self.needs_clear {
            self.clear_slow();
            self.needs_clear = false;
        }
        self.region.take()
    }
}

impl Drop for DeferredRegion<'_, '_> {
    #[inline(always)]
    fn drop(&mut self) {
        if self.needs_clear {
            self.clear_slow();
        }
    }
}

/// `onig_search_with_param`: searches `str` for a match starting at `start` or after it, up to
/// `range`; or before it, if `range` is not above `start`. Returns where the match starts,
/// `ONIG_MISMATCH` as `None`, or an error code.
///
/// Positions past the end of `str` find nothing.
pub fn onig_search_with_param(
    reg: &Regex,
    str: &[u8],
    start: usize,
    range: usize,
    region: Option<&mut Region>,
    option: OnigOptionType,
    mp: &mut MatchParam,
) -> Result<Option<usize>, i32> {
    mp.adjust(reg)?;

    const CHECKS: OnigOptionType = ONIG_OPTION_POSIX_REGION | ONIG_OPTION_CHECK_VALIDITY_OF_STRING;
    if option & ONIG_OPTION_POSIX_REGION != 0 {
        return Err(ONIGERR_INVALID_ARGUMENT);
    }
    let mut region_ref;
    let region = if let Some(r) = region {
        if reg.num_mem >= DEFER_CLEAR_MIN_GROUPS {
            if let Some(res) = try_search_deferred(reg, str, start, range, r, option, mp) {
                return res;
            }
        }
        r.resize_clear(reg.num_mem as usize + 1)?;
        region_ref = RegionRef::from_region(r);
        Some(&mut region_ref)
    } else {
        None
    };
    if start > str.len() || range > str.len() {
        return Ok(None);
    }
    if option & CHECKS != 0 && !reg.enc.is_valid_mbc_string(str, 0, str.len()) {
        return Err(ONIGERR_INVALID_WIDE_CHAR_VALUE);
    }
    search_body(reg, str, start, range, ClearedRegion(region), option, mp)
}

/// Fast path for [`Regex::search_in`](crate::Regex::search_in) with an inline, pre-cleared
/// [`RegionRef`], `ONIG_OPTION_NONE`, `range == str.len()`, and `mp.adjust(reg)` already run.
#[inline]
pub(crate) fn onig_search_inline(
    reg: &Regex,
    str: &[u8],
    start: usize,
    region: &mut RegionRef<'_>,
    mp: &mut MatchParam,
) -> Result<Option<usize>, i32> {
    if start > str.len() {
        return Ok(None);
    }
    search_body(
        reg,
        str,
        start,
        str.len(),
        ClearedRegion(Some(region)),
        ONIG_OPTION_NONE,
        mp,
    )
}

/// Retry entry point used by `search_body` when a cold short search warms up `one_pass` and
/// retries with an already-allocated [`RegionRef`].
#[cold]
#[inline(never)]
fn onig_search_retry(
    reg: &Regex,
    str: &[u8],
    start: usize,
    range: usize,
    region: Option<&mut RegionRef<'_>>,
    option: OnigOptionType,
    mp: &mut MatchParam,
) -> Result<Option<usize>, i32> {
    mp.adjust(reg)?;

    const CHECKS: OnigOptionType = ONIG_OPTION_POSIX_REGION | ONIG_OPTION_CHECK_VALIDITY_OF_STRING;
    if option & ONIG_OPTION_POSIX_REGION != 0 {
        return Err(ONIGERR_INVALID_ARGUMENT);
    }
    if start > str.len() || range > str.len() {
        return Ok(None);
    }
    if option & CHECKS != 0 && !reg.enc.is_valid_mbc_string(str, 0, str.len()) {
        return Err(ONIGERR_INVALID_WIDE_CHAR_VALUE);
    }
    search_body(reg, str, start, range, ClearedRegion(region), option, mp)
}

/// Deferred-clear search path for patterns with at least `DEFER_CLEAR_MIN_GROUPS` capture groups
/// that may satisfy `OnePass::all_groups_set()`. Kept out-of-line so `onig_search_with_param`
/// only checks `reg.num_mem >= DEFER_CLEAR_MIN_GROUPS` and emits no `Drop` glue, `mp.guess` load,
/// or atomic load for `< DEFER_CLEAR_MIN_GROUPS` patterns.
#[inline(never)]
fn try_search_deferred(
    reg: &Regex,
    str: &[u8],
    start: usize,
    range: usize,
    region: &mut Region,
    option: OnigOptionType,
    mp: &mut MatchParam,
) -> Option<Result<Option<usize>, i32>> {
    if option != ONIG_OPTION_NONE
        || start > str.len()
        || range != str.len()
        || mp.guess.is_disabled()
        || !reg.might_set_all_groups()
    {
        return None;
    }
    if let Err(e) = region.ensure_len(reg.num_mem as usize + 1) {
        return Some(Err(e));
    }
    let mut region_ref = RegionRef::from_region(region);
    let region = DeferredRegion::new(&mut region_ref);
    Some(search_body(
        reg,
        str,
        start,
        range,
        region,
        ONIG_OPTION_NONE,
        mp,
    ))
}

/// Fast path for non-string `Literal` variants (bare buffer anchors and single-char-at-end).
/// Outlined so `search_body` stays compact while `Anywhere`/`AtEnd`/`AtLastLine` stay inline.
#[inline(never)]
fn search_other_literal(
    reg: &Regex,
    str: &[u8],
    start: usize,
    range: usize,
    region: Option<&mut RegionRef<'_>>,
) -> Option<Result<Option<usize>, i32>> {
    match reg.literal {
        Literal::BeginBuf => {
            let found = (start == 0).then_some(0);
            debug_assert!(
                [Ok(found), Err(ONIGERR_MEMORY)]
                    .contains(&search_by_attempts(reg, str, start, range)),
                "from {start}"
            );
            if let (Some(s), Some(region)) = (found, region) {
                region.beg[0] = s as isize;
                region.end[0] = s as isize;
            }
            Some(Ok(found))
        }
        Literal::EndBuf => {
            let s = str.len();
            debug_assert!(
                [Ok(Some(s)), Err(ONIGERR_MEMORY)]
                    .contains(&search_by_attempts(reg, str, start, range)),
                "from {start}"
            );
            if let Some(region) = region {
                region.beg[0] = s as isize;
                region.end[0] = s as isize;
            }
            Some(Ok(Some(s)))
        }
        Literal::SemiEndBuf => {
            let is_cut = str.last().is_some_and(|c| matches!(c, 0x80..=0xbf));
            if is_cut {
                return None;
            }
            let s = if start < str.len() && str.last() == Some(&b'\n') {
                str.len() - 1
            } else {
                str.len()
            };
            debug_assert!(
                [Ok(Some(s)), Err(ONIGERR_MEMORY)]
                    .contains(&search_by_attempts(reg, str, start, range)),
                "from {start}"
            );
            if let Some(region) = region {
                region.beg[0] = s as isize;
                region.end[0] = s as isize;
            }
            Some(Ok(Some(s)))
        }
        Literal::CharAtEnd | Literal::CharAtLastLine => {
            let found = find_char_at_end(reg, str, start).ok()?;
            debug_assert!(
                [Ok(found.map(|(s, _)| s)), Err(ONIGERR_MEMORY)]
                    .contains(&search_by_attempts(reg, str, start, range)),
                "from {start}"
            );
            if let Some((s, e)) = found {
                if let Some(region) = region {
                    region.beg[0] = s as isize;
                    region.end[0] = e as isize;
                }
                Some(Ok(Some(s)))
            } else {
                Some(Ok(None))
            }
        }
        _ => None,
    }
}

/// Checks `reg.finds_start()` (`StrFast` or `Map`/Teddy) at the single anchored start `start`.
#[inline(always)]
fn anchored_start_ok(reg: &Regex, str: &[u8], start: usize, exact_c: bool) -> bool {
    if reg.optimize == OptimizeType::StrFast {
        simd::starts_with(&str[start..], &reg.exact)
    } else {
        bitset_at(&reg.map_set, u32::from(str[start]))
            && (exact_c
                || reg.teddy.as_deref().is_none_or(|teddy| {
                    str.len() - start >= teddy.len() && teddy.matches_at(&str[start..])
                }))
    }
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(debug_assertions), inline(always))]
fn search_body<'a, 'r: 'a, R: SearchRegion<'a, 'r>>(
    reg: &Regex,
    str: &[u8],
    start: usize,
    range: usize,
    mut region: R,
    option: OnigOptionType,
    mp: &mut MatchParam,
) -> Result<Option<usize>, i32> {
    if !R::DEFERRED
        && reg.literal != Literal::No
        && option == ONIG_OPTION_NONE
        && range == str.len()
        && !mp.guess.is_disabled()
    {
        if matches!(
            reg.literal,
            Literal::Anywhere | Literal::AtEnd | Literal::AtLastLine
        ) {
            // Before what is left of a character after a newline, C looks for the string as well,
            // and can make an attempt that fails, which leaves its stack.
            let is_cut = reg.literal == Literal::AtLastLine
                && str.last().is_some_and(|c| matches!(c, 0x80..=0xbf));
            if !is_cut {
                // Where the string is, is the match: `match_at` would only compare it again. At
                // the end, where C searches backward, there is no room for it.
                let found = if reg.literal == Literal::Anywhere {
                    find_exact(&reg.exact, reg.exact_pair, str, start, range)
                } else {
                    find_at_end(reg, str, start)
                };
                debug_assert!(
                    // which can be without memory
                    [Ok(found), Err(ONIGERR_MEMORY)]
                        .contains(&search_by_attempts(reg, str, start, range)),
                    "from {start}"
                );
                if let Some(s) = found {
                    if let Some(region) = region.clear_and_get() {
                        region.beg[0] = s as isize;
                        region.end[0] = (s + reg.exact.len()) as isize;
                    }
                }
                return Ok(found);
            }
        } else if let Some(res) =
            search_other_literal(reg, str, start, range, region.clear_and_get())
        {
            return res;
        }
    }

    // Where a string is needed that is not there, C makes no attempt, and nothing is changed by the
    // search. That is all there is to many.
    let mut looked = None;
    if reg.optimize == OptimizeType::StrFast
        && reg.anchor & PLACED == 0
        && (reg.dist_min | reg.dist_max) != 0
        && range == str.len()
        && range > start
    {
        // `dist_min` counts characters, so this looks at no fewer places than `forward_search`
        let from = start.saturating_add(reg.dist_min as usize);
        let p = match find_exact(&reg.exact, reg.exact_pair, str, from, range) {
            Some(p) => p,
            None => return Ok(None),
        };
        if reg.sub_anchor == 0 && str[start..from].is_ascii() {
            looked = Some(starts_of(reg, str, start, p));
        }
    }

    const BEGIN: u32 = ANCR_BEGIN_BUF | ANCR_BEGIN_POSITION;
    // whether there is a place to start at, and no other
    let is_at_begin = reg.anchor & BEGIN != 0 && range > start;
    if is_at_begin {
        if start != 0 && reg.anchor & ANCR_BEGIN_POSITION == 0 {
            return Ok(None);
        }
        if reg.optimize != OptimizeType::None {
            if ((str.len() - start) as i64) < i64::from(reg.threshold_len) {
                return Ok(None);
            }
            if reg.finds_start() && !anchored_start_ok(reg, str, start, mp.guess.is_disabled()) {
                return Ok(None);
            }
        }
    }

    let orig_start = start;
    let orig_range = range;
    let data_range = if range > start { range } else { str.len() };
    let is_plain = option == ONIG_OPTION_NONE && data_range == str.len() && !mp.guess.is_disabled();
    let was_cold = is_plain && reg.is_one_pass_new();
    let mut one_pass = if is_plain && mp.guess.is_light(reg) {
        reg.one_pass(str.len())
    } else {
        None
    };
    // Defer `look_for_first` in speculative pre-checks on the short search that just paid for
    // `look_for_one_pass` so both one-time analyses do not pile up on search #3.
    let can_look_first = !was_cold || str.len() > SHORT;
    // Where only the one at the start of the text can match, the attempt can as well be made
    // directly instead of running optimization pre-checks first, unless it could go back and try
    // more. Not if what is needed may not be where C looks for it: C does not find such a match,
    // and an attempt does.
    if let (Some(way), true) = (one_pass, is_at_begin) {
        if !way.can_lack() && way.mode() < Mode::ALL {
            if reg.has_looked_for_first() && can_start_at(reg, mp, &str[start..]) == Some(false) {
                return Ok(None);
            }
            let area = Area {
                from: start,
                start,
                range: start + 1,
                data_range,
                places: None,
            };
            let at = Some(start);
            if let Ok(found) = light_first(reg, str, &area, &mut region, mp, way, at, Then::Stop) {
                // Only return a limit error early if no optimization pre-check could rule out the
                // attempt altogether (C would return `Ok(None)` without attempting).
                if found.is_ok() || reg.optimize == OptimizeType::None {
                    debug_assert!(
                        !matches!(found, Ok(Some(_))) || is_attempted(reg, str, start, start + 1),
                        "C makes no attempt at {start}"
                    );
                    return found;
                }
            }
            one_pass = None;
        }
    }
    let simple = match one_pass {
        Some(way) if !is_at_begin && way.is_simple() && start < range => Some(way),
        _ => None,
    };
    if let Some(way) = simple {
        // most searches, and nothing of what follows is of use to them
        if !R::DEFERRED && way.is_one_char() {
            if let Ok(found) = find_one_char(reg, str, start, range) {
                let Some((s, e)) = found else {
                    return Ok(None);
                };
                if let Some(region) = region.clear_and_get() {
                    region.beg[0] = s as isize;
                    region.end[0] = e as isize;
                }
                return Ok(Some(s));
            }
        }
        let mut area = Area {
            from: start,
            start,
            range,
            data_range,
            places: None,
        };
        let mut then = Then::Go;
        let at = if reg.optimize != OptimizeType::None {
            if ((str.len() - start) as i64) < i64::from(reg.threshold_len) {
                return Ok(None);
            }
            let Some(p) = find_start(reg, str, start, range, true) else {
                return Ok(None);
            };
            area.places = Some(LowHigh { low: p, high: p });
            p
        } else {
            // An attempt at the start of a short text is less than to look for it.
            let first = if reg.has_looked_for_first() || str.len() - start > SHORT {
                reg.first_of_attempts()
            } else {
                None
            };
            match first {
                Some(first) if !first.of_line && !first.is_at(&str[start..]) => {
                    let at = next_start(&first, reg.enc, str, start, range);
                    if at >= range {
                        then = Then::Stop;
                    }
                    if at > range {
                        return Ok(None);
                    }
                    at
                }
                _ => start,
            }
        };
        area.start = at;
        return match light_first(reg, str, &area, &mut region, mp, way, Some(at), then) {
            Ok(found) => found,
            Err(left_at) => {
                area.start = start;
                general_search(
                    reg,
                    str,
                    &area,
                    region.into_cleared(),
                    option,
                    mp,
                    is_plain,
                    left_at,
                )
            }
        };
    }
    if let Some(way) = one_pass {
        if way.is_to_end() && start < range {
            if let Some(found) = light_to_end(reg, str, start, &mut region, mp, way) {
                return found;
            }
        }
    }
    // Where there may be a match right at the start, to see that is less than to look where the
    // optimization finds the first. If there is one, it does find it. If there is none, it was for
    // nothing, and more than all that C does where the optimization finds nothing.
    if let (OptimizeType::Map, Some(way)) = (reg.optimize, one_pass) {
        if reg.anchor == 0
            && start < range
            // see above
            && !way.can_lack()
            && reg.dist_max != INFINITE_LEN
            && reg.options & ONIG_OPTION_FIND_LONGEST == 0
            && (str.len() - start) as i64 >= i64::from(reg.threshold_len)
            && can_look_first
            && can_start_at(reg, mp, &str[start..]) == Some(true)
            && mp.guess.is_good()
        {
            // else it may not, in text that is not well-formed
            let past = start
                .saturating_add(reg.dist_max as usize)
                .saturating_add(4);
            if str[start..past.min(str.len())].is_ascii() {
                let area = Area {
                    from: start,
                    start,
                    range,
                    data_range,
                    places: None,
                };
                let at = Some(start);
                let found = light_first(reg, str, &area, &mut region, mp, way, at, Then::Forget);
                mp.guess.was(found.is_ok());
                if let Ok(found) = found {
                    debug_assert!(
                        !matches!(found, Ok(Some(_))) || is_attempted(reg, str, start, range),
                        "C makes no attempt at {start}"
                    );
                    return found;
                }
            }
        }
    }
    if let Some(way) = one_pass {
        if way.is_near() && start < range {
            // so no anchor, and all of `str`
            if ((str.len() - start) as i64) < i64::from(reg.threshold_len) {
                return Ok(None);
            }
            let is_plain_map =
                reg.optimize == OptimizeType::Map && reg.dist_min == 0 && reg.sub_anchor == 0;
            let places = if let Some(places) = looked {
                places
            } else if is_plain_map {
                // all of `forward_search` that there is for it
                let found = match reg.teddy.as_deref() {
                    Some(teddy) => teddy_search(reg, teddy, str, start, str.len()),
                    None => map_search(reg, str, start, str.len()),
                };
                match found {
                    Some(p) => starts_of(reg, str, start, p),
                    None => return Ok(None),
                }
            } else {
                match forward_search(reg, str, start, str.len(), true) {
                    Some(places) => places,
                    None => return Ok(None),
                }
            };
            let area = Area {
                from: start,
                start,
                range,
                data_range,
                places: Some(places),
            };
            let at = start.max(places.low);
            let at = if at <= places.high { Some(at) } else { None };
            return match light_first(reg, str, &area, &mut region, mp, way, at, Then::Go) {
                Ok(found) => found,
                Err(left_at) => general_search(
                    reg,
                    str,
                    &area,
                    region.into_cleared(),
                    option,
                    mp,
                    is_plain,
                    left_at,
                ),
            };
        }
    }

    let mut near = UNKNOWN;
    if is_at_begin
        && reg.optimize == OptimizeType::StrFast
        && reg.dist_max == 0
        // it is more after a back reference to a group that cannot match, and C finds nothing
        && reg.dist_min == 0
        && reg.sub_anchor == 0
        && range == str.len()
    {
        // there is one place for it
        if !simd::starts_with(&str[start..], &reg.exact) {
            return Ok(None);
        }
        looked = Some(LowHigh {
            low: start,
            high: start,
        });
    } else if reg.anchor & PLACED != 0
        && range == str.len()
        && range > start
        && reg.optimize != OptimizeType::None
        && (if is_at_begin {
            reg.dist_max
        } else {
            reg.anc_dist_max
        }) <= FEW
    {
        near = find_near(reg, str, start);
        if near == NONE {
            return Ok(None);
        }
    }

    let from = start;
    let anchored = if is_at_begin {
        Anchored::Range(start, start + 1)
    } else if str.is_empty() {
        Anchored::Empty
    } else if reg.anchor == 0 {
        Anchored::Range(start, range)
    } else {
        apply_anchor(reg, str, start, range)
    };
    // What a search that comes to no attempt leaves is what it was given.
    let (start, range) = match anchored {
        Anchored::Mismatch => return Ok(None),
        Anchored::Empty if reg.threshold_len != 0 => return Ok(None),
        Anchored::Empty => (0, 0),
        Anchored::Range(start, range) => (start, range),
    };
    let has_optimize = range > start && reg.optimize != OptimizeType::None;
    // also for a backward search of one place, after `end_buf`
    if range >= start
        && reg.optimize != OptimizeType::None
        && ((str.len() - start) as i64) < i64::from(reg.threshold_len)
    {
        return Ok(None);
    }

    let mut area = Area {
        from,
        start,
        range,
        data_range,
        places: None,
    };
    let use_teddy = !mp.guess.is_disabled();
    // Where something is needed that is not there, C makes no attempt either.
    if has_optimize {
        // what `find_near` has found is the first from here as well
        let first = start.saturating_add(reg.dist_min as usize);
        if (first..search_range(reg, str, range)).contains(&near)
            && reg.sub_anchor == 0
            && str[start..first].is_ascii()
        {
            looked = Some(starts_of(reg, str, start, near));
            debug_assert!(
                looked.map(|p| (p.low, p.high))
                    == first_places(reg, str, start, range, use_teddy).map(|p| (p.low, p.high)),
                "from {start}"
            );
        }
        area.places = match looked {
            None => first_places(reg, str, start, range, use_teddy),
            looked => looked,
        };
        if area.places.is_none() {
            return Ok(None);
        }
    }

    // Where the attempts start that are not known to fail.
    let mut left_at = 0;
    if let Some(way) = one_pass {
        // At the end there is only one. C searches backward for it, up to after the character at
        // `from`. Only what goes back from the end could tell that, unless it is cut off there and
        // so ends after the text.
        let only_end = start == range
            && start == str.len()
            && (str.is_empty()
                || reg.optimize == OptimizeType::None
                    && (from == start
                        || !way.can_lack() && from + reg.enc.mbc_enc_len(str, from) <= start));
        if start < range || only_end {
            // Where the first attempt is, which mostly is the only one. Only if there is none
            // where the optimization has found something, there may not be any.
            let at = match area.places {
                Some(places) if reg.dist_max != INFINITE_LEN => {
                    Some(start.max(places.low)).filter(|&s| s <= places.high)
                }
                _ => Some(start),
            };
            match light_first(
                reg,
                str,
                &area,
                &mut region,
                mp,
                way,
                at,
                if only_end { Then::Stop } else { Then::Go },
            ) {
                Ok(found) => return found,
                Err(s) => left_at = s,
            }
        }
    }

    let res = general_search(
        reg,
        str,
        &area,
        region.clear_and_get(),
        option,
        mp,
        is_plain,
        left_at,
    );
    // If a cold short-text search skipped `one_pass` and hit a limit in `match_at`, warm up
    // `one_pass` and retry once so the first search is consistent with warmed searches.
    if let Err(
        code @ (ONIGERR_MATCH_STACK_LIMIT_OVER
        | ONIGERR_RETRY_LIMIT_IN_MATCH_OVER
        | ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER),
    ) = res
    {
        if was_cold && one_pass.is_none() {
            reg.warm_up_one_pass();
            if let Some(way) = reg.one_pass(usize::MAX) {
                if code == ONIGERR_MATCH_STACK_LIMIT_OVER
                    || way.mode() < Mode::ALL
                    || reg.known_from().is_some()
                {
                    let mut region = region.into_cleared();
                    if let Some(r) = region.as_deref_mut() {
                        r.clear();
                    }
                    return onig_search_retry(reg, str, orig_start, orig_range, region, option, mp);
                }
            }
        }
    }
    res
}

/// A search as C makes it, with no short way: to check those, in debug builds. For a pattern that is
/// only a string.
fn search_by_attempts(
    reg: &Regex,
    str: &[u8],
    from: usize,
    range: usize,
) -> Result<Option<usize>, i32> {
    let data_range = if range > from { range } else { str.len() };
    let anchored = if str.is_empty() {
        Anchored::Empty
    } else if reg.anchor == 0 {
        Anchored::Range(from, range)
    } else {
        apply_anchor(reg, str, from, range)
    };
    let (start, range) = match anchored {
        Anchored::Mismatch => return Ok(None),
        Anchored::Empty => {
            if reg.threshold_len != 0 {
                return Ok(None);
            }
            (0, 0)
        }
        Anchored::Range(start, range) => (start, range),
    };
    if !str.is_empty()
        && range >= start
        && ((str.len() - start) as i64) < i64::from(reg.threshold_len)
    {
        return Ok(None);
    }
    let mut places = None;
    if !str.is_empty() && range > start {
        places = first_places(reg, str, start, range, false);
        if places.is_none() {
            return Ok(None);
        }
    }
    let area = Area {
        from,
        start,
        range,
        data_range,
        places,
    };
    let mut mp = MatchParam::new();
    general_search(reg, str, &area, None, ONIG_OPTION_NONE, &mut mp, false, 0)
}

/// The anchors that narrow where a search can start.
const PLACED: u32 =
    ANCR_BEGIN_BUF | ANCR_BEGIN_POSITION | ANCR_END_BUF | ANCR_SEMI_END_BUF | ANCR_ANYCHAR_INF_ML;

/// For `find_near`: more bytes are not few.
const FEW: u32 = 16;

/// Instead of a place: it has not been looked for, or there is none.
const UNKNOWN: usize = usize::MAX - 1;
const NONE: usize = usize::MAX;

/// Where what the optimization looks for is in the few bytes where it would have to be for a match
/// from `start` to the end of `str`, with an anchor. If there is none, C makes no attempt.
///
/// `UNKNOWN` says nothing: `apply_anchor` and `first_places` are what C does.
#[inline(never)]
fn find_near(reg: &Regex, str: &[u8], start: usize) -> usize {
    let end = str.len();
    let (from, to) = if reg.anchor & (ANCR_BEGIN_BUF | ANCR_BEGIN_POSITION) != 0 {
        (start, (start + 1).saturating_add(reg.dist_max as usize))
    } else if reg.anchor & (ANCR_END_BUF | ANCR_SEMI_END_BUF) != 0 {
        let (min, max) = (reg.anc_dist_min as usize, reg.anc_dist_max as usize);
        // as in `apply_anchor`, where a newline has with it what is left of a character after it
        let last = match str.last() {
            _ if reg.anchor & ANCR_END_BUF != 0 => end,
            Some(b'\n') => end - 1,
            Some(c) if c & 0xc0 == 0x80 => match onigenc_step_back(reg.enc, str, 0, end, 1) {
                Some(p) if reg.enc.is_mbc_newline(str, p, end) => p,
                _ => end,
            },
            _ => end,
        };
        let from = last.saturating_sub(max);
        // `end_buf` goes on to the next character, and may then have no place left but the end,
        // where C searches backward and does make an attempt
        if max == 0 || from > start && str[from] & 0xc0 == 0x80 {
            return UNKNOWN;
        }
        let from = from.max(start);
        if min > end - from {
            return UNKNOWN;
        }
        (from, end)
    } else {
        return UNKNOWN;
    };
    // `dist_min` counts characters, so these are no fewer places than those of `forward_search`
    let (from, to) = (from.saturating_add(reg.dist_min as usize), to.min(end));
    if to > from.saturating_add(FEW as usize) {
        return UNKNOWN;
    }
    match reg.optimize {
        OptimizeType::StrFast => {
            find_exact(&reg.exact, reg.exact_pair, str, from, to).unwrap_or(NONE)
        }
        OptimizeType::Map => {
            let is_there = |t: &[u8]| t.iter().any(|&c| bitset_at(&reg.map_set, u32::from(c)));
            if str.get(from..to).is_some_and(is_there) {
                UNKNOWN
            } else {
                NONE
            }
        }
        _ => UNKNOWN,
    }
}

/// A search from `start` to the end, for `OnePass::is_to_end`: what `apply_anchor` and `first_places`
/// make of it, but for `None` where that is not as simple as this.
#[inline(never)]
fn light_to_end<'a, 'r, R: SearchRegion<'a, 'r>>(
    reg: &Regex,
    str: &[u8],
    start: usize,
    region: &mut R,
    mp: &mut MatchParam,
    way: OnePass,
) -> Option<Result<Option<usize>, i32>> {
    let end = str.len();
    let mut last = end;
    if reg.anchor & ANCR_END_BUF == 0 {
        match str.last()? {
            b'\n' if end > 1 => last -= 1,
            // or what is left of a character after a newline
            b'\n' | 0x80..=0xbf => return None,
            _ => {}
        }
    }
    let (min, max) = (reg.anc_dist_min as usize, reg.anc_dist_max as usize);
    let mut range = end;
    if min > 1 {
        range = match end.checked_sub(min) {
            Some(n) => n + 1,
            None => return Some(Ok(None)),
        };
    }
    let mut from = start;
    if reg.anc_dist_max != INFINITE_LEN && last - start > max {
        from = last - max;
        // it goes on to the next character
        if matches!(str.get(from), None | Some(0x80..=0xbf)) {
            return None;
        }
    }
    if from == range {
        return None;
    }
    if from > range || ((end - from) as i64) < i64::from(reg.threshold_len) {
        return Some(Ok(None));
    }
    let mut area = Area {
        from: start,
        start: from,
        range,
        data_range: end,
        places: None,
    };
    let Some(at) = find_start(reg, str, from, range, true) else {
        return Some(Ok(None));
    };
    area.places = Some(LowHigh { low: at, high: at });
    let then = if at + 1 == range {
        Then::Stop
    } else {
        Then::Go
    };
    debug_assert!(
        match apply_anchor(reg, str, start, end) {
            Anchored::Range(s, e) => (s, e) == (area.start, range),
            _ => false,
        },
        "from {start}"
    );
    let found = light_first(reg, str, &area, region, mp, way, Some(at), then);
    Some(match found {
        Ok(found) => found,
        Err(left_at) => general_search(
            reg,
            str,
            &area,
            region.clear_and_get(),
            ONIG_OPTION_NONE,
            mp,
            true,
            left_at,
        ),
    })
}

/// What comes after the first attempt of `light_first`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Then {
    /// The others.
    Go,
    /// None: it is the only one.
    Stop,
    /// If it fails, it is as if it had not been made.
    Forget,
}

/// A search in a short text that takes so many attempts and backtracks with `match_at` is enough for the
/// next one to look for the light matcher. Without that it is the third, or the second from 128 bytes on
/// (`Found::MIN_STEP`): what is found out about the
/// pattern costs about as much as two cheap searches, and many patterns are not used for more than that.
const WARM_WORK: u64 = 50;

/// If the light matcher leaves a search no further on than this, it has been of no use.
const NEAR: usize = 32;

/// A search with the light matcher, whose first attempt is at `at`. Or before which place all attempts are known to fail, if it is one for
/// `general_search`.
#[allow(clippy::too_many_arguments)]
// a frame for each of its callers is too much without optimization
#[cfg_attr(not(debug_assertions), inline(always))]
fn light_first<'a, 'r, R: SearchRegion<'a, 'r>>(
    reg: &Regex,
    str: &[u8],
    area: &Area,
    region: &mut R,
    mp: &mut MatchParam,
    way: OnePass,
    at: Option<usize>,
    then: Then,
) -> Result<Result<Option<usize>, i32>, usize> {
    let ptr_num = ptr_num(reg);
    let first_cap = mp.stack.first_cap(ptr_num);
    let bounds = Bounds::new(
        first_cap,
        mp.match_stack_limit,
        mp.retry_limit_in_match,
        mp.retry_limit_in_search,
        area.from,
    );
    let way = if bounds.has_to_count(str.len()) {
        way.with_all()
    } else {
        way
    };
    let n = reg.num_mem as usize + 1;
    let mem: &mut [[usize; 2]] = if n <= INLINE_MEM {
        &mut mp.inline_mem[..n]
    } else {
        if !has_room_for(&mut mp.mem, n) {
            return Err(0);
        }
        &mut mp.mem[..n]
    };
    let mut light = Light::new(reg, str, mem, &mut mp.light, bounds);
    let run = light.attempt(way);
    let first = at.map(|s| run(&mut light, s, None));
    let (mut r, mut s) = match (first, at) {
        (Some(r), Some(s)) if r >= 0 => (r, s),
        _ if then == Then::Forget => return Err(0),
        (Some(mut r), Some(s)) if then == Then::Stop => {
            if r == one_pass::OFTEN {
                (r, _) = light.remember(s);
            }
            (r, s)
        }
        (Some(r), Some(s)) if r != ONIG_MISMATCH as isize && r != one_pass::OFTEN => (r, s),
        (Some(_), Some(s))
            if (way.mode() == Mode::SOME
                // else an attempt that goes on by itself is quicker
                || way.mode() == Mode::NONE
                    && (reg.optimize == OptimizeType::StrFast || reg.teddy.is_some()))
                && reg.finds_start()
                && s < area.range =>
        {
            light_more_starts(&mut light, run, s, area.range, true)
        }
        _ => light_search(&mut light, way, run, first, area, true),
    };
    let is_longest = reg.options & ONIG_OPTION_FIND_LONGEST != 0;
    if r == one_pass::LEFT {
        if light.left_often || at.is_some_and(|at| s.saturating_sub(at) <= NEAR) {
            mp.guess.light_left_it(reg);
        }
        return Err(if is_longest { 0 } else { s });
    }
    if r < ONIG_MISMATCH as isize {
        return Ok(Err(r as i32));
    }
    if is_longest {
        (r, s) = light.best;
    }
    if r == ONIG_MISMATCH as isize {
        return Ok(Ok(None));
    }
    let keep = light.keep;
    if R::DEFERRED && way.all_groups_set() {
        if let Some(region) = region.get_unchecked() {
            put_match_all(region, mem, keep, s, r);
        }
        region.mark_all_written();
    } else if let Some(region) = region.clear_and_get() {
        let out_mem = if is_longest && n > 1 {
            mp.light.best_mem(n)
        } else {
            &*mem
        };
        put_match(region, out_mem, keep, s, r);
    }
    Ok(Ok(Some(s)))
}

/// A match of the light matcher at `s`, of `r` bytes.
#[inline(always)]
fn put_match(region: &mut RegionRef<'_>, mem: &[[usize; 2]], keep: usize, s: usize, r: isize) {
    region.beg[0] = if keep == INVALID { s } else { keep } as isize;
    region.end[0] = s as isize + r;
    if mem.len() > 1 {
        one_pass::put_groups(region, mem);
    }
}

/// A match of the light matcher at `s`, of `r` bytes, when `all_groups_set()` guarantees every
/// group `1..=num_mem` was set in `mem`.
#[inline(always)]
fn put_match_all(region: &mut RegionRef<'_>, mem: &[[usize; 2]], keep: usize, s: usize, r: isize) {
    debug_assert_eq!(keep, INVALID);
    region.beg[0] = if keep == INVALID { s } else { keep } as isize;
    region.end[0] = s as isize + r;
    one_pass::put_groups_all(region, mem);
}

/// `match_at` initializes these; they only have to be long enough. False if there is no memory.
#[inline(always)]
fn has_room_for(mem: &mut Vec<[usize; 2]>, n: usize) -> bool {
    mem.len() >= n || lengthen(mem, n)
}

/// Whether an attempt at the start of `str` can come to anything, if that is known.
#[inline(always)]
fn can_start_at(reg: &Regex, _mp: &MatchParam, str: &[u8]) -> Option<bool> {
    reg.first_of_attempts().map(|first| first.is_at(str))
}

/// A search with `match_at`, from where the light matcher has left it.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn general_search(
    reg: &Regex,
    str: &[u8],
    area: &Area,
    region: Option<&mut RegionRef<'_>>,
    option: OnigOptionType,
    mp: &mut MatchParam,
    is_plain: bool,
    // where the attempts start that are not known to fail
    left_at: usize,
) -> Result<Option<usize>, i32> {
    let exact_c = mp.guess.is_disabled();
    let use_teddy = !exact_c;
    let num_regs = reg.num_mem as usize + 1;
    let mem: &mut [[usize; 2]] = if num_regs <= INLINE_MEM {
        &mut mp.inline_mem[..num_regs]
    } else {
        if !has_room_for(&mut mp.mem, num_regs) {
            return search_without_memory(reg, str, area, region, use_teddy);
        }
        &mut mp.mem[..num_regs]
    };
    let can_skip = is_plain;
    let mut msa = MatchArg {
        reg,
        str,
        options: option | reg.options,
        region: region.map(RegionRef::reborrow),
        start: area.from,
        stack: &mut mp.stack,
        callout_data: &mut mp.callout_data,
        match_at_call_counter: 0,
        match_stack_limit: mp.match_stack_limit,
        retry_limit_in_match: mp.retry_limit_in_match,
        retry_limit_in_search: mp.retry_limit_in_search,
        retry_limit_in_search_counter: 0,
        best_len: ONIG_MISMATCH as isize,
        best_s: 0,
        mem,
        now: Now::default(),
    };

    msa.stack.search_start(ptr_num(reg), left_at > 0, exact_c);
    let found = if str.is_empty() {
        msa.start = 0;
        let r = match_at(&mut msa, 0, 0);
        finish(&mut msa, r, 0)
    } else {
        // Under ADR-0006, skipped attempts and attempts already handled by `one_pass` do not need
        // to simulate C's `alloca`-to-kept-160 stack transition (which would make a later
        // `match_at` attempt hit `-15` sooner than C).
        let mut first = None;
        let next = |s, limit| match first
            .get_or_insert_with(|| can_skip.then(|| reg.first_of_attempts()).flatten())
        {
            Some(first) => next_start(first, reg.enc, str, s, limit),
            None => s,
        };
        // what this search can still cost before the next one is to have the light matcher
        let mut cheap = if is_plain && str.len() <= SHORT && reg.is_one_pass_new() {
            WARM_WORK
        } else {
            0
        };
        let (r, s) = search_loop(reg, str, area, use_teddy, next, |upper, s, _| {
            if s < left_at {
                return (ONIG_MISMATCH as isize, s);
            }
            let r = match_at(&mut msa, upper, s);
            if cheap != 0 {
                let left = msa.now.backtracks_left;
                let backtracks = msa.retry_limit_in_match.wrapping_sub(left);
                cheap = cheap.saturating_sub(backtracks.saturating_add(1));
                if cheap == 0 {
                    reg.warm_up_one_pass();
                }
            }
            (r, s)
        });
        finish(&mut msa, r, s)
    };

    // Do not downgrade a fresh Scratch into a kept-160 stack after a partial `one_pass` handoff
    // where `one_pass` handled the earlier attempts that might have grown C's stack past 160.
    if left_at == 0 || msa.stack.cap > INIT_MATCH_STACK_SIZE {
        msa.stack.search_end(ptr_num(reg));
    }
    match found {
        Ok(Some(s)) => Ok(Some(s)),
        other => {
            // Without FIND_NOT_EMPTY a failed search leaves the region as `match_at` did.
            if reg.options & ONIG_OPTION_FIND_NOT_EMPTY != 0 {
                if let Some(mut region) = msa.region {
                    region.clear();
                }
            }
            other
        }
    }
}

/// `general_search` without memory for the groups. C's are on the stack, or in one piece with its own,
/// which it gets with the first attempt: so it is an error if there is one. Nothing else is changed.
#[cold]
#[inline(never)]
fn search_without_memory(
    reg: &Regex,
    str: &[u8],
    area: &Area,
    region: Option<&mut RegionRef<'_>>,
    use_teddy: bool,
) -> Result<Option<usize>, i32> {
    let is_attempted = str.is_empty() || {
        let attempt = |_, s, _| (ONIGERR_MEMORY as isize, s);
        search_loop(reg, str, area, use_teddy, |s, _| s, attempt).0 != ONIG_MISMATCH as isize
    };
    if let (true, Some(region)) = (reg.options & ONIG_OPTION_FIND_NOT_EMPTY != 0, region) {
        region.clear();
    }
    if is_attempted {
        Err(ONIGERR_MEMORY)
    } else {
        Ok(None)
    }
}

/// The end of a search: `r` is what the last `match_at` returned and `s` where it was tried.
fn finish(msa: &mut MatchArg<'_>, r: isize, s: usize) -> Result<Option<usize>, i32> {
    if r >= 0 {
        return Ok(Some(s));
    }
    if r != ONIG_MISMATCH as isize {
        return Err(r as i32);
    }
    if msa.reg.options & ONIG_OPTION_FIND_LONGEST != 0 && msa.best_len >= 0 {
        return Ok(Some(msa.best_s));
    }
    Ok(None)
}

enum Anchored {
    Mismatch,
    /// The subject is empty.
    Empty,
    /// The `start` and `range` the anchors leave.
    Range(usize, usize),
}

/// What the anchors of the pattern, which has some, say about where a match can start in `str`,
/// which is not empty.
fn apply_anchor(reg: &Regex, str: &[u8], start: usize, range: usize) -> Anchored {
    use Anchored::{Mismatch, Range};

    let end = str.len();
    let enc = reg.enc;
    let forward = range > start;
    let begin_position = Range(start, if forward { start + 1 } else { start });

    if reg.anchor & ANCR_BEGIN_POSITION != 0 {
        // search start-position only
        begin_position
    } else if reg.anchor & ANCR_BEGIN_BUF != 0 {
        // search str-position only
        if forward {
            if start != 0 {
                Mismatch
            } else {
                Range(start, 1)
            }
        } else if range == 0 {
            Range(0, 0)
        } else {
            Mismatch
        }
    } else if reg.anchor & ANCR_END_BUF != 0 {
        end_buf(reg, str, start, range, end)
    } else if reg.anchor & ANCR_SEMI_END_BUF != 0 {
        match onigenc_step_back(enc, str, 0, end, 1) {
            Some(pre_end) if enc.is_mbc_newline(str, pre_end, end) => {
                if pre_end > 0 && start <= pre_end {
                    end_buf(reg, str, start, range, pre_end)
                } else {
                    Range(start, range)
                }
            }
            _ => end_buf(reg, str, start, range, end),
        }
    } else if reg.anchor & ANCR_ANYCHAR_INF_ML != 0 && forward {
        begin_position
    } else {
        Range(start, range)
    }
}

/// The `(SEMI_)END_BUF` cases of `apply_anchor`.
#[inline(never)]
fn end_buf(
    reg: &Regex,
    str: &[u8],
    mut start: usize,
    mut range: usize,
    min_semi_end: usize,
) -> Anchored {
    use Anchored::{Mismatch, Range};

    let (enc, end) = (reg.enc, str.len());
    let forward = range > start;
    let dmin = i64::from(reg.anc_dist_min);
    let dmax = i64::from(reg.anc_dist_max);
    let (min_semi_end, max_semi_end) = (min_semi_end as i64, str.len() as i64);
    if max_semi_end < dmin {
        return Mismatch;
    }
    if forward {
        if reg.anc_dist_max != INFINITE_LEN && min_semi_end - start as i64 > dmax {
            start = (min_semi_end - dmax) as usize;
            if start < end {
                start = onigenc_get_right_adjust_char_head(enc, str, 0, start);
            }
        }
        if max_semi_end - (range as i64 - 1) < dmin {
            if max_semi_end + 1 < dmin {
                return Mismatch;
            }
            range = (max_semi_end - dmin + 1) as usize;
        }
        if start > range {
            return Mismatch;
        }
        // With `start == range` an empty match at the end is found by searching backward.
    } else {
        if reg.anc_dist_max != INFINITE_LEN && min_semi_end - range as i64 > dmax {
            range = (min_semi_end - dmax) as usize;
        }
        if max_semi_end - (start as i64) < dmin {
            if max_semi_end < dmin {
                return Mismatch;
            }
            start = enc.left_adjust_char_head(str, 0, (max_semi_end - dmin) as usize);
        }
        if range > start {
            return Mismatch;
        }
    }
    Range(start, range)
}

/// The first place from `s` on where an attempt can come to anything, or one that is not before
/// `range`. Both are the starts of characters.
#[inline]
fn next_start(first: &First<'_>, enc: Encoding, str: &[u8], mut s: usize, range: usize) -> usize {
    if first.of_line {
        return next_start_of_line(first, enc, str, s, range);
    }
    while s < range && !first.is_at(&str[s..]) {
        s = if str[s] < 0x80 {
            // by itself, as most text is only that, and it takes less
            let p = next_ascii_start(first, str, s + 1, range);
            // but for the last byte it has been looked at
            if p >= range || str[p] < 0x80 && p + 1 < str.len() {
                return p;
            }
            p
        } else {
            next_start_after(first, enc, str, s + enc.mbc_enc_len(str, s), range)
        };
    }
    s
}

/// A place from `s` on, or `range`, before which there are only ASCII characters where no attempt
/// can come to anything.
fn next_ascii_start(first: &First<'_>, str: &[u8], s: usize, range: usize) -> usize {
    const NEAR: usize = 8;

    let near = range.min(s + NEAR);
    for p in s..near {
        if str[p] >= 0x80 || first.is_at(&str[p..]) {
            return p;
        }
    }
    if near == range {
        return range;
    }
    let mut set = first.set(0);
    set[4..].fill(!0);
    // with the byte after the last place, if there is one
    let hay = &str[near..str.len().min(range + 1)];
    near + simd::find_pair(&set, &first.set(1), hay).unwrap_or(hay.len() - 1)
}

/// Where the character at `s` ends, without a call for an ASCII one.
#[inline(always)]
fn after(enc: Encoding, str: &[u8], s: usize) -> usize {
    if str[s] < 0x80 {
        s + 1
    } else {
        s + enc.mbc_enc_len(str, s)
    }
}

/// `next_start` for `First::of_line`.
fn next_start_of_line(
    first: &First<'_>,
    enc: Encoding,
    str: &[u8],
    mut s: usize,
    range: usize,
) -> usize {
    while s < range {
        let before = onigenc_get_prev_char_head(enc, str, 0, s);
        let is_start = before.is_none_or(|p| enc.is_mbc_newline(str, p, str.len()));
        if is_start && first.is_at(&str[s..]) {
            break;
        }
        if matches!(str[s], 0x80..0xc0) {
            // the character before a place after this may start before it
            s += enc.mbc_enc_len(str, s);
            continue;
        }
        let newline = simd::find_byte(b'\n', &str[s..range]);
        let p = newline.map_or(range, |i| s + i);
        s = char_head_from(enc, str, s, p);
        if s == p && newline.is_some() {
            s += 1;
        }
    }
    s
}

/// `next_start` in text with characters that are not ASCII: a few of them one after another, and
/// then the next place with the bytes for it wherever it is, if going from character to character
/// gets there, as in `map_search`.
fn next_start_after(
    first: &First<'_>,
    enc: Encoding,
    str: &[u8],
    mut s: usize,
    range: usize,
) -> usize {
    /// As many as it takes for `simd::find_pair` to be worth the call.
    const NEAR: usize = 8;

    let mut sets = None;
    loop {
        for _ in 0..NEAR {
            if s >= range || first.is_at(&str[s..]) {
                return s;
            }
            s = after(enc, str, s);
        }
        if s >= range {
            return s;
        }
        let (a, b) = sets.get_or_insert_with(|| (first.set(0), first.set(1)));
        // with the byte after the last place, if there is one
        let hay = &str[s..str.len().min(range + 1)];
        let found = simd::find_pair(a, b, hay);
        let p = s + found.unwrap_or(hay.len() - 1);
        s = char_head_from(enc, str, s, p);
        if s == p && found.is_some() {
            return p;
        }
    }
}

/// Where `search_loop` looks.
struct Area {
    /// Where the search started, before what the anchors made of that.
    from: usize,
    start: usize,
    range: usize,
    data_range: usize,
    /// `first_places`, for a forward search with an optimization.
    places: Option<LowHigh>,
}

/// The first place from `s` on that can be the start of a match, if `finds_start`.
#[inline(always)]
fn find_start(reg: &Regex, str: &[u8], s: usize, range: usize, use_teddy: bool) -> Option<usize> {
    if reg.optimize == OptimizeType::StrFast {
        find_exact(&reg.exact, reg.exact_pair, str, s, range)
    } else if let Some(teddy) = if use_teddy {
        reg.teddy.as_deref()
    } else {
        None
    } {
        teddy_search(reg, teddy, str, s, range)
    } else {
        map_search(reg, str, s, range)
    }
}

/// A search of a program that is one operation that takes a character, whose one attempt that
/// counts is at the first place that the optimization finds, or that `First` has. `Err` if that
/// fails, or is not known to leave nothing.
#[inline(never)]
fn find_one_char(
    reg: &Regex,
    str: &[u8],
    start: usize,
    range: usize,
) -> Result<Option<(usize, usize)>, ()> {
    let step = |s| one_pass::step_one(&reg.ops[0], reg.enc, str, s).map(|e| (s, e));
    let found = if reg.optimize != OptimizeType::None {
        match find_start(reg, str, start, range, true) {
            Some(s) => Some(step(s).ok_or(())?),
            None => return Ok(None),
        }
    } else if let Some(found) = step(start) {
        Some(found)
    } else {
        let first = reg.first_of_attempts().ok_or(())?;
        let s = next_start(&first, reg.enc, str, start, range);
        // at the end there is no character
        if s < range {
            Some(step(s).ok_or(())?)
        } else {
            None
        }
    };
    Ok(found)
}

/// How far `forward_search` looks.
#[inline]
fn search_range(reg: &Regex, str: &[u8], range: usize) -> usize {
    if reg.dist_max == 0 {
        range
    } else if reg.dist_max == INFINITE_LEN || str.len() - range < reg.dist_max as usize {
        str.len()
    } else {
        range + reg.dist_max as usize
    }
}

/// The first places that the optimization finds for a forward search, if any.
#[inline(always)]
fn first_places(
    reg: &Regex,
    str: &[u8],
    start: usize,
    range: usize,
    use_teddy: bool,
) -> Option<LowHigh> {
    if reg.finds_start() {
        find_start(reg, str, start, range, use_teddy).map(|p| LowHigh { low: p, high: p })
    } else {
        forward_search(reg, str, start, search_range(reg, str, range), use_teddy)
    }
}

/// Whether the optimization lets C make an attempt at `start`, for a forward search from there: to
/// check, in debug builds, what has not looked before it made one.
fn is_attempted(reg: &Regex, str: &[u8], start: usize, range: usize) -> bool {
    reg.optimize == OptimizeType::None
        || (str.len() - start) as i64 >= i64::from(reg.threshold_len)
            && first_places(reg, str, start, range, true).is_some_and(|places| {
                reg.dist_max == INFINITE_LEN || (places.low..=places.high).contains(&start)
            })
}

/// `search_loop` where the optimization finds the starts, with `light`, of less than `Mode::ALL`, after
/// the attempt at `s` has failed.
#[inline(never)]
fn light_more_starts(
    light: &mut Light<'_>,
    run: one_pass::Attempt,
    mut s: usize,
    range: usize,
    can_skip: bool,
) -> (isize, usize) {
    const MISMATCH: isize = ONIG_MISMATCH as isize;

    let (reg, str) = light.subject();
    let starts = if can_skip
        && !(reg.optimize == OptimizeType::StrFast
            && reg.exact.len() >= 2
            && reg.anchor & !(ANCR_END_BUF | ANCR_SEMI_END_BUF) == 0)
    {
        reg.first_of_attempts()
    } else {
        None
    };
    loop {
        s += reg.enc.mbc_enc_len(str, s);
        if s >= range {
            return (MISMATCH, 0);
        }
        if reg.optimize == OptimizeType::Map {
            // two bytes tell more than the map; Teddy already checks 2-3 bytes
            if let Some(first) = &starts {
                if reg.teddy.is_none() || first.of_line {
                    s = next_start(first, reg.enc, str, s, range);
                    if s >= range {
                        return (MISMATCH, 0);
                    }
                }
            }
        }
        match find_start(reg, str, s, range, true) {
            Some(p) => s = p,
            None => return (MISMATCH, 0),
        }
        let is_start = match &starts {
            Some(first) if first.of_line => next_start(first, reg.enc, str, s, s + 1) == s,
            Some(first) => first.is_at(&str[s..]),
            None => true,
        };
        if is_start {
            let r = run(light, s, None);
            if r != MISMATCH {
                return (r, s);
            }
        }
    }
}

/// `search_loop` with `light`, whose first attempt has been made and came to `first`.
#[inline(never)]
fn light_search(
    light: &mut Light<'_>,
    way: OnePass,
    mut run: one_pass::Attempt,
    mut first: Option<isize>,
    area: &Area,
    can_skip: bool,
) -> (isize, usize) {
    let (reg, str) = light.subject();
    let starts = if can_skip
        && !(reg.finds_start()
            && reg.optimize == OptimizeType::StrFast
            && reg.exact.len() >= 2
            && reg.anchor & !(ANCR_END_BUF | ANCR_SEMI_END_BUF) == 0)
    {
        reg.first_of_attempts()
    } else {
        None
    };
    /// More than this is more than it saves.
    const MOST: u32 = 8;
    const MANY: u32 = 4;
    if way.mode() == Mode::SOME {
        // which none goes on in: without all that is for it below
        let next = |s, limit| match &starts {
            Some(first) => next_start(first, reg.enc, str, s, limit),
            None => s,
        };
        return search_loop(reg, str, area, true, next, |_, s, _| {
            let mut r = match first.take() {
                Some(r) => r,
                None => run(light, s, None),
            };
            if r == one_pass::OFTEN {
                (r, run) = light.remember(s);
            }
            (r, s)
        });
    }
    let is_by_map = reg.optimize == OptimizeType::Map
        && reg.teddy.is_none()
        && reg.sub_anchor == 0
        && reg.dist_max != INFINITE_LEN
        && reg.dist_min <= MOST
        && area.start < area.range;
    let more = More {
        at: Cell::new(0),
        until: Cell::new(0),
        until_by_map: if is_by_map { area.range } else { 0 },
        starts: starts.as_ref(),
    };
    let next = |s, limit| match &starts {
        Some(first) => next_start(first, reg.enc, str, s, limit),
        None => s,
    };
    // how many attempts there have been in a row, each at the character after the one before, and
    // where that was
    let mut n = if is_by_map || !reg.finds_start() {
        0
    } else {
        // none of them would go on
        MANY
    };
    let mut before = usize::MAX;
    search_loop(reg, str, area, true, next, |_, s, until| {
        more.at.set(s);
        more.until.set(until);
        let mut r = match first.take() {
            Some(r) => r,
            None => {
                if n < MANY {
                    let is_next = s.wrapping_sub(before) <= reg.enc.max_enc_len();
                    n = if is_next { n + 1 } else { 0 };
                    before = s;
                    if n == MANY {
                        // there may well be more of them
                        run = light.attempt_more(way).unwrap_or(run);
                    }
                }
                run(light, s, Some(&more))
            }
        };
        if r == one_pass::OFTEN {
            n = MANY;
            (r, run) = light.remember(more.at.get());
        }
        (r, more.at.get())
    })
}

/// The positions that a match is tried at by `attempt`, of the right range and the position.
/// Returns its first answer that is not a mismatch, and where.
#[inline(always)]
fn search_loop(
    reg: &Regex,
    str: &[u8],
    area: &Area,
    use_teddy: bool,
    // The first place from one on where an attempt is of use, or none before a limit. They are the
    // starts of characters. Asked after an attempt has failed, in a forward search.
    mut next: impl FnMut(usize, usize) -> usize,
    // It may go on by itself with the places after the one it is given, up to the last argument.
    // It returns where it was last.
    mut attempt: impl FnMut(usize, usize, usize) -> (isize, usize),
) -> (isize, usize) {
    const MISMATCH: (isize, usize) = (ONIG_MISMATCH as isize, 0);
    let Area {
        from,
        start,
        range,
        data_range,
        places,
    } = *area;
    let end = str.len();
    let enc = reg.enc;
    let threshold_len = i64::from(reg.threshold_len);
    macro_rules! try_at {
        ($s:expr, $upper:expr) => {
            try_at!($s, $upper, 0)
        };
        ($s:expr, $upper:expr, $until:expr) => {{
            let (r, at) = attempt($upper, $s, $until);
            if r != ONIG_MISMATCH as isize {
                return (r, at);
            }
            at
        }};
    }

    let mut s = start;
    if range > start {
        // forward search
        if reg.optimize != OptimizeType::None {
            // `first_places` has looked already
            let Some(places) = places else {
                return MISMATCH;
            };
            let sch_range = search_range(reg, str, range);

            if reg.finds_start() {
                s = places.low;
                s = try_at!(s, data_range);
                loop {
                    s += enc.mbc_enc_len(str, s);
                    if s >= range {
                        return MISMATCH;
                    }
                    let is_there = if reg.optimize == OptimizeType::StrFast {
                        str.get(s..)
                            .is_some_and(|t| simd::starts_with(t, &reg.exact))
                    } else if let Some(teddy) = if use_teddy {
                        reg.teddy.as_deref()
                    } else {
                        None
                    } {
                        if reg.is_of_line() {
                            s = next(s, range);
                            if s >= range {
                                return MISMATCH;
                            }
                        }
                        str.get(s..).is_some_and(|t| {
                            t.len() >= teddy.len()
                                && bitset_at(&reg.map_set, u32::from(t[0]))
                                && teddy.matches_at(t)
                        })
                    } else {
                        // two bytes tell more than the map
                        s = next(s, range);
                        if s >= range {
                            return MISMATCH;
                        }
                        bitset_at(&reg.map_set, u32::from(str[s]))
                    };
                    if !is_there {
                        s = match find_start(reg, str, s, range, use_teddy) {
                            Some(p) => p,
                            None => return MISMATCH,
                        };
                    }
                    if next(s, s + 1) == s {
                        s = try_at!(s, data_range);
                    }
                }
            }

            if reg.dist_max != INFINITE_LEN {
                let LowHigh { mut low, mut high } = places;
                let mut is_first = true;
                loop {
                    if s < low {
                        s = low;
                    }
                    while s <= high {
                        if is_first || next(s, s + 1) == s {
                            s = try_at!(s, data_range, high + 1);
                        }
                        is_first = false;
                        s += enc.mbc_enc_len(str, s);
                    }
                    // So do they than one, or whether it is the start of a line. The optimization
                    // goes on from there as it would from here if `s..to` is valid UTF-8 (so
                    // `next` skipped no byte that `left_adjust_char_head` could land on) and, when
                    // `dist_min != 0`, the bytes covering `dist_min` are ASCII.
                    let is_weak = (reg.optimize == OptimizeType::Map
                        && (!use_teddy || reg.teddy.is_none()))
                        || reg.exact.len() == 1;
                    // Not before the first attempt: that leaves its stack for the next search.
                    if !is_first && s < range && (is_weak || reg.is_of_line()) {
                        let to = next(s, range);
                        if to < range || range == end {
                            let valid_gap = enc == Encoding::Ascii
                                || (to <= end && core::str::from_utf8(&str[s..to]).is_ok());
                            let ok = valid_gap
                                && if reg.dist_min == 0 {
                                    to >= end || str[to] & 0xc0 != 0x80
                                } else {
                                    to >= end
                                        || str[to..to
                                            .saturating_add(reg.dist_min as usize + 1)
                                            .min(end)]
                                            .is_ascii()
                                };
                            if ok {
                                s = to;
                            }
                        } else {
                            // From the last place before `range` C goes on up to `high`, which can
                            // be past it. No match starts there, but an attempt can meet a limit.
                            let past = range.saturating_add(reg.dist_min as usize).min(end);
                            if str[s..past].is_ascii() {
                                s = range - 1;
                            }
                        }
                    }
                    if s >= range {
                        return MISMATCH;
                    }
                    match forward_search(reg, str, s, sch_range, use_teddy) {
                        Some(next) => LowHigh { low, high } = next,
                        None => return MISMATCH,
                    }
                }
            } else {
                // `places` was only a check
                if reg.anchor & ANCR_ANYCHAR_INF != 0
                    && reg.anchor & (ANCR_LOOK_BEHIND | ANCR_PREC_READ_NOT) == 0
                {
                    loop {
                        try_at!(s, data_range);
                        let mut prev = s;
                        s += enc.mbc_enc_len(str, s);
                        while !enc.is_mbc_newline(str, prev, end) && s < range {
                            prev = s;
                            s += enc.mbc_enc_len(str, s);
                        }
                        if s >= range {
                            return MISMATCH;
                        }
                    }
                }
            }
        }

        while s < range {
            s = try_at!(s, data_range, range);
            s += enc.mbc_enc_len(str, s);
            if s < range {
                s = next(s, range);
            }
        }
        if s == range {
            // because an empty match with /$/
            try_at!(s, data_range);
        }
        MISMATCH
    } else {
        // backward search
        let mut upper = from;
        if upper < end {
            upper += enc.mbc_enc_len(str, upper);
        }
        let prev = |s| onigenc_get_prev_char_head(enc, str, 0, s);

        if reg.optimize != OptimizeType::None {
            if ((end - range) as i64) < threshold_len {
                return MISMATCH;
            }
            let adjrange = if range < end {
                enc.left_adjust_char_head(str, 0, range)
            } else {
                end
            };
            let min_range = if end - range > reg.dist_min as usize {
                range + reg.dist_min as usize
            } else {
                end
            };

            if reg.dist_max != INFINITE_LEN {
                loop {
                    let sch_start = if end - s > reg.dist_max as usize {
                        Some(s + reg.dist_max as usize)
                    } else {
                        prev(end)
                    };
                    let Some(LowHigh { low, high }) =
                        sch_start.and_then(|p| backward_search(reg, str, p, min_range, adjrange))
                    else {
                        return MISMATCH;
                    };
                    let mut at = Some(s.min(high));
                    while let Some(p) = at.filter(|&p| p >= low) {
                        try_at!(p, upper);
                        at = prev(p);
                    }
                    match at.filter(|&p| p >= range) {
                        Some(p) => s = p,
                        None => return MISMATCH,
                    }
                }
            } else {
                // check only
                if prev(end)
                    .and_then(|p| backward_search(reg, str, p, min_range, adjrange))
                    .is_none()
                {
                    return MISMATCH;
                }
            }
        }

        let mut at = Some(s);
        while let Some(p) = at.filter(|&p| p >= range) {
            try_at!(p, upper);
            at = prev(p);
        }
        MISMATCH
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::onig_new;
    use crate::syntax::ONIG_SYNTAX_PERL_NG;

    /// `find_exact` against a search one byte at a time, around the sizes of its blocks.
    #[test]
    fn find_exact_finds_the_first_place() {
        let mut x = 12345u32;
        let mut next = |n: u32| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (x >> 16) % n
        };
        let bytes = [b'a', b'b', b'a' + 1, 0x80, 0x00, 0xff, 0x7f, 0x81];
        for _ in 0..60_000 {
            let kinds = 1 + next(8);
            let str: alloc::vec::Vec<u8> = (0..next(130))
                .map(|_| bytes[next(kinds) as usize])
                .collect();
            let target: alloc::vec::Vec<u8> = (0..1 + next(6))
                .map(|_| bytes[next(kinds) as usize])
                .collect();
            let n = str.len() as u32;
            let text = next(n + 1) as usize;
            let range = text + next(n - text as u32 + 1) as usize;
            let want = (text..range).find(|&p| str[p..].starts_with(&target));
            assert_eq!(
                find_exact(&target, (0, target.len() as u8 - 1), &str, text, range),
                want,
                "{target:?} {str:?}"
            );
        }
    }

    /// `map_search` against C's: a character after another.
    #[test]
    fn map_search_finds_what_c_does_in_text_that_is_not_valid_too() {
        let mut x = 12345u32;
        let mut next = |n: usize| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (x >> 16) as usize % n
        };
        let bytes = [
            b'.', b'.', b'.', b'a', 0x80, 0xc3, 0xe3, 0xf0, 0xf4, 0xff, 0xa9,
        ];
        for pattern in ["[ab]", "é|0", "é|あ", "[@#%.]"] {
            let reg = onig_new(
                pattern.as_bytes(),
                0,
                Encoding::Utf8,
                &ONIG_SYNTAX_PERL_NG,
                0,
            )
            .unwrap();
            assert_eq!(reg.optimize, OptimizeType::Map, "{pattern}");
            for _ in 0..if cfg!(miri) { 20 } else { 40_000 } {
                let kinds = 1 + next(bytes.len());
                let str: alloc::vec::Vec<u8> = (0..next(150)).map(|_| bytes[next(kinds)]).collect();
                let text = next(str.len() + 1);
                let range = text + next(str.len() - text + 1);
                let mut want = text;
                while want < range && !bitset_at(&reg.map_set, u32::from(str[want])) {
                    want += reg.enc.mbc_enc_len(&str, want);
                }
                let want = (want < range).then_some(want);
                assert_eq!(
                    map_search(&reg, &str, text, range),
                    want,
                    "{pattern} {str:?}"
                );
            }
        }
    }

    /// `next_start` against going from character to character.
    #[test]
    fn next_start_finds_the_first_place_in_text_that_is_not_valid_too() {
        let mut x = 54321u32;
        let mut next = |n: usize| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (x >> 16) as usize % n
        };
        let bytes = [
            b'.', b'.', b'0', b'a', 0x80, 0xc3, 0xe3, 0xf0, 0xf4, 0xff, 0xa9, 0xce, 0xb1,
        ];
        for pattern in ["[ab]0", "\\d+\\w", "[é0]a", "[^a]\\d", "(a|0)$", "あa|a."] {
            let reg = onig_new(
                pattern.as_bytes(),
                0,
                Encoding::Utf8,
                &ONIG_SYNTAX_PERL_NG,
                0,
            )
            .unwrap();
            reg.one_pass(usize::MAX);
            let first = reg.first_of_attempts().expect(pattern);
            for _ in 0..if cfg!(miri) { 20 } else { 40_000 } {
                let kinds = 1 + next(bytes.len());
                let str: alloc::vec::Vec<u8> = (0..next(150)).map(|_| bytes[next(kinds)]).collect();
                let start = next(str.len() + 1);
                let range = start + next(str.len() - start + 1);
                let mut want = start;
                while want < range && !first.is_at(&str[want..]) {
                    want += reg.enc.mbc_enc_len(&str, want);
                }
                assert_eq!(
                    next_start(&first, reg.enc, &str, start, range),
                    want,
                    "{pattern} {str:?} {start} {range}"
                );
            }
        }
    }

    /// `slow_search_backward` against C's: stepping back one character at a time.
    #[test]
    fn slow_search_backward_finds_what_c_does_in_text_that_is_not_valid_too() {
        fn naive(
            enc: Encoding,
            target: &[u8],
            str: &[u8],
            text: usize,
            adjust_text: usize,
            text_start: usize,
        ) -> Option<usize> {
            let s = str.len() as isize - target.len() as isize;
            let mut s = if s > text_start as isize {
                text_start
            } else if s < 0 {
                return None;
            } else {
                enc.left_adjust_char_head(str, adjust_text, s as usize)
            };
            loop {
                if s < text {
                    return None;
                }
                if str.get(s..).is_some_and(|t| t.starts_with(target)) {
                    return Some(s);
                }
                s = onigenc_get_prev_char_head(enc, str, adjust_text, s)?;
            }
        }

        let mut x = 13579u32;
        let mut next = |n: usize| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (x >> 16) as usize % n
        };
        let bytes = [
            b'a', b'b', b'.', 0x00, 0x01, 0x7f, 0x80, 0xa9, 0xbf, 0xc3, 0xe3, 0xf0, 0xff,
        ];
        for enc in [Encoding::Utf8, Encoding::Ascii] {
            for _ in 0..if cfg!(miri) { 40 } else { 60_000 } {
                let kinds = 1 + next(bytes.len());
                let str: alloc::vec::Vec<u8> = (0..next(151)).map(|_| bytes[next(kinds)]).collect();
                let target: alloc::vec::Vec<u8> =
                    (0..1 + next(6)).map(|_| bytes[next(kinds)]).collect();
                let i = next(target.len());
                let j = i + next(target.len() - i);
                let pair = (i as u8, j as u8);
                let n = str.len();
                let text = next(n + 1);
                let adjust_text = next(n + 1);
                let text_start = next(n + 2);
                let want = naive(enc, &target, &str, text, adjust_text, text_start);
                assert_eq!(
                    slow_search_backward(enc, &target, pair, &str, text, adjust_text, text_start),
                    want,
                    "{enc:?} {target:?} {pair:?} {text} {adjust_text} {text_start} {str:?}"
                );
            }
        }
    }

    /// `map_search_backward` against C's: stepping back one character at a time.
    #[test]
    fn map_search_backward_finds_what_c_does_in_text_that_is_not_valid_too() {
        fn naive(
            enc: Encoding,
            map: &BitSet,
            str: &[u8],
            text: usize,
            adjust_text: usize,
            text_start: usize,
        ) -> Option<usize> {
            let mut s = text_start;
            loop {
                if s < text {
                    return None;
                }
                if bitset_at(map, u32::from(str.get(s).copied().unwrap_or(0))) {
                    return Some(s);
                }
                s = onigenc_get_prev_char_head(enc, str, adjust_text, s)?;
            }
        }

        let mut x = 24680u32;
        let mut next = |n: usize| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (x >> 16) as usize % n
        };
        let bytes = [
            b'.', b'.', b'.', b'a', 0x00, 0x80, 0xa9, 0xbf, 0xc3, 0xe3, 0xf0, 0xf4, 0xff,
        ];
        for enc in [Encoding::Utf8, Encoding::Ascii] {
            for pattern in [
                "[ab]",
                "é|0",
                "é|あ",
                "[@#%.]",
                "[\\x80-\\xff]",
                "[^a]",
                "[\\x00a]",
            ] {
                let Ok(reg) = onig_new(pattern.as_bytes(), 0, enc, &ONIG_SYNTAX_PERL_NG, 0) else {
                    continue;
                };
                if reg.optimize != OptimizeType::Map {
                    continue;
                }
                for _ in 0..if cfg!(miri) { 20 } else { 20_000 } {
                    let kinds = 1 + next(bytes.len());
                    let str: alloc::vec::Vec<u8> =
                        (0..next(151)).map(|_| bytes[next(kinds)]).collect();
                    let n = str.len();
                    let text = next(n + 1);
                    let adjust_text = next(n + 1);
                    let text_start = next(n + 3);
                    let want = naive(enc, &reg.map_set, &str, text, adjust_text, text_start);
                    assert_eq!(
                        map_search_backward(enc, &reg.map_set, &str, text, adjust_text, text_start),
                        want,
                        "{enc:?} {pattern} {text} {adjust_text} {text_start} {str:?}"
                    );
                }
            }
        }
    }

    /// `teddy_search` against stepping a character at a time in malformed UTF-8.
    #[test]
    fn teddy_search_finds_what_c_does_in_text_that_is_not_valid_too() {
        let mut x = 77777u32;
        let mut next = |n: usize| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (x >> 16) as usize % n
        };
        let bytes = [
            b'.', b'f', b'o', b'b', b'a', b'r', b'q', b'u', b'c', b'F', b'Q', 0x80, 0x81, 0xc3,
            0xe3, 0xf0, 0xff,
        ];
        for (pattern, opt) in [
            ("foo|bar|baz", ONIG_OPTION_NONE),
            ("fo|ba", ONIG_OPTION_NONE),
            ("foo|bar|baz", ONIG_OPTION_IGNORECASE),
            ("QUUX|CORGE|GRAULT|GARPLY", ONIG_OPTION_IGNORECASE),
        ] {
            let reg = onig_new(
                pattern.as_bytes(),
                opt,
                Encoding::Utf8,
                &ONIG_SYNTAX_PERL_NG,
                0,
            )
            .unwrap();
            let teddy = reg.teddy.as_deref().expect(pattern);
            let k = teddy.len();
            for _ in 0..if cfg!(miri) { 20 } else { 20_000 } {
                let kinds = 1 + next(bytes.len());
                let str: alloc::vec::Vec<u8> = (0..next(150)).map(|_| bytes[next(kinds)]).collect();
                let text = next(str.len() + 1);
                let range = text + next(str.len() - text + 1);
                let limit = str.len().saturating_sub(k - 1).min(range);
                let mut want = text;
                while want < limit && !teddy.matches_at(&str[want..]) {
                    want += reg.enc.mbc_enc_len(&str, want);
                }
                let want = (want < limit).then_some(want);
                assert_eq!(
                    teddy_search(&reg, teddy, &str, text, range),
                    want,
                    "{pattern} {text} {range} {str:?}"
                );
            }
        }
    }
}
