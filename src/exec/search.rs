//! `onig_search_with_param`: where a match can start, found with the optimization info, and
//! `match_at` at each such place.

use super::vm::{match_at, ptr_num, MatchArg, Now};
use super::{MatchParam, Region};
use crate::compile::{OptimizeType, Regex};
use crate::enc::{
    onigenc_get_prev_char_head, onigenc_get_right_adjust_char_head, onigenc_step_back, Encoding,
};
use crate::simd;
use crate::types::*;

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

fn slow_search_backward(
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
    } else {
        simd::find_exact(target, pair, hay)?
    };
    Some(text + at)
}

const WORD: usize = 8;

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

/// Where going from character to character from `s`, which is not above `p`, first gets to `p`
/// or past it.
fn char_head_from(enc: Encoding, str: &[u8], s: usize, p: usize) -> usize {
    let longest = enc.max_enc_len();
    let before = &str[s.max(p.saturating_sub(longest - 1))..p];
    if before.iter().all(|&c| c < 0x80) {
        return p;
    }
    // Back to a place that no byte before it reaches over: the way from `s` goes through it.
    let mut q = p;
    while let Some(over) =
        (s.max(q.saturating_sub(longest - 1))..q).find(|&i| i + enc.mbc_enc_len(str, i) > q)
    {
        q = over;
    }
    while q < p {
        q += enc.mbc_enc_len(str, q);
    }
    q
}

fn map_search_backward(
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

/// The range of start positions around the next place the optimization found. `low` means
/// nothing when `dist_max` is infinite.
struct LowHigh {
    low: usize,
    high: usize,
}

fn forward_search(reg: &Regex, str: &[u8], start: usize, range: usize) -> Option<LowHigh> {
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
            OptimizeType::Map => map_search(reg, str, p, range),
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
                    r.low = onigenc_get_right_adjust_char_head(enc, str, start, r.low);
                }
            }
        }
        // no need to adjust `high`, which is only a range check
        r.high = p.saturating_sub(dist_min);
    }
    Some(r)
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
            _ => slow_search_backward(enc, &reg.exact, str, range, adjrange, p)?,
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
    mut region: Option<&mut Region>,
    option: OnigOptionType,
    mp: &mut MatchParam,
) -> Result<Option<usize>, i32> {
    mp.adjust(reg);

    const CHECKS: OnigOptionType = ONIG_OPTION_POSIX_REGION | ONIG_OPTION_CHECK_VALIDITY_OF_STRING;
    if option & ONIG_OPTION_POSIX_REGION != 0 {
        return Err(ONIGERR_INVALID_ARGUMENT);
    }
    if let Some(region) = region.as_deref_mut() {
        region.resize_clear(reg.num_mem as usize + 1);
    }
    if start > str.len() || range > str.len() {
        return Ok(None);
    }
    if option & CHECKS != 0 && !reg.enc.is_valid_mbc_string(str, 0, str.len()) {
        return Err(ONIGERR_INVALID_WIDE_CHAR_VALUE);
    }

    if reg.is_literal && option == ONIG_OPTION_NONE && range == str.len() {
        // Where the string is, is the match: `match_at` would only compare it again. At the end,
        // where C searches backward, there is no room for it.
        let found = find_exact(&reg.exact, reg.exact_pair, str, start, range);
        if let Some(s) = found {
            mp.stack.search_without_growing(ptr_num(reg));
            if let Some(region) = region {
                region.beg[0] = s as isize;
                region.end[0] = (s + reg.exact.len()) as isize;
            }
        }
        return Ok(found);
    }

    let anchored = if str.is_empty() {
        Anchored::Empty
    } else if reg.anchor == 0 {
        Anchored::Range(start, range)
    } else {
        apply_anchor(reg, str, start, range)
    };
    // What a search that comes to no attempt leaves is what it was given.
    match anchored {
        Anchored::Mismatch => return Ok(None),
        Anchored::Empty if reg.threshold_len != 0 => return Ok(None),
        Anchored::Range(start, range)
            if range > start
                && reg.optimize != OptimizeType::None
                && ((str.len() - start) as i64) < i64::from(reg.threshold_len) =>
        {
            return Ok(None)
        }
        _ => {}
    }

    let data_range = if range > start { range } else { str.len() };

    // `match_at` initializes these; they only have to be long enough.
    let n = reg.num_mem as usize + 1;
    if mp.mem.len() < n {
        mp.mem.resize(n, [0; 2]);
    }

    let mut msa = MatchArg {
        reg,
        str,
        options: option | reg.options,
        region,
        start,
        stack: &mut mp.stack,
        callout_data: &mut mp.callout_data,
        match_at_call_counter: 0,
        match_stack_limit: mp.match_stack_limit,
        retry_limit_in_match: mp.retry_limit_in_match,
        retry_limit_in_search: mp.retry_limit_in_search,
        retry_limit_in_search_counter: 0,
        best_len: ONIG_MISMATCH as isize,
        best_s: 0,
        mem: &mut mp.mem[..n],
        now: Now::default(),
    };

    let found = match anchored {
        Anchored::Mismatch => return Ok(None),
        Anchored::Empty => {
            msa.str = &[];
            msa.start = 0;
            msa.stack.search_start(ptr_num(reg));
            let r = match_at(&mut msa, 0, 0);
            finish(&mut msa, r, 0)
        }
        Anchored::Range(start, range) => {
            msa.stack.search_start(ptr_num(reg));
            let (r, s) = search_loop(&mut msa, start, range, data_range);
            finish(&mut msa, r, s)
        }
    };

    msa.stack.search_end(ptr_num(reg));
    match found {
        Ok(Some(s)) => Ok(Some(s)),
        other => {
            // Without FIND_NOT_EMPTY a failed search leaves the region as `match_at` did.
            if reg.options & ONIG_OPTION_FIND_NOT_EMPTY != 0 {
                if let Some(region) = msa.region {
                    region.clear();
                }
            }
            other
        }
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

/// The positions `match_at` is tried at. Returns its first answer that is not a mismatch, and
/// where.
fn search_loop(
    msa: &mut MatchArg<'_>,
    start: usize,
    range: usize,
    data_range: usize,
) -> (isize, usize) {
    const MISMATCH: (isize, usize) = (ONIG_MISMATCH as isize, 0);
    let reg = msa.reg;
    let str = msa.str;
    let end = str.len();
    let enc = reg.enc;
    let threshold_len = i64::from(reg.threshold_len);
    macro_rules! try_at {
        ($s:expr, $upper:expr) => {
            let r = match_at(msa, $upper, $s);
            if r != ONIG_MISMATCH as isize {
                return (r, $s);
            }
        };
    }

    let mut s = start;
    if range > start {
        // forward search
        if reg.optimize != OptimizeType::None {
            let sch_range = if reg.dist_max == 0 {
                range
            } else if reg.dist_max == INFINITE_LEN || end - range < reg.dist_max as usize {
                end
            } else {
                range + reg.dist_max as usize
            };

            if ((end - start) as i64) < threshold_len {
                return MISMATCH;
            }

            if reg.dist_max == 0 && reg.dist_min == 0 && reg.sub_anchor == 0 {
                // What it finds is where a match starts.
                match reg.optimize {
                    OptimizeType::StrFast => loop {
                        let found = find_exact(&reg.exact, reg.exact_pair, str, s, range);
                        s = match found {
                            Some(p) => p,
                            None => return MISMATCH,
                        };
                        loop {
                            try_at!(s, data_range);
                            s += enc.mbc_enc_len(str, s);
                            if s >= range {
                                return MISMATCH;
                            }
                            if !str
                                .get(s..)
                                .is_some_and(|t| simd::starts_with(t, &reg.exact))
                            {
                                break;
                            }
                        }
                    },
                    OptimizeType::Map => loop {
                        s = match map_search(reg, str, s, range) {
                            Some(p) => p,
                            None => return MISMATCH,
                        };
                        try_at!(s, data_range);
                        s += enc.mbc_enc_len(str, s);
                        if s >= range {
                            return MISMATCH;
                        }
                    },
                    _ => {}
                }
            }

            if reg.dist_max != INFINITE_LEN {
                loop {
                    let Some(LowHigh { low, high }) = forward_search(reg, str, s, sch_range) else {
                        return MISMATCH;
                    };
                    if s < low {
                        s = low;
                    }
                    while s <= high {
                        try_at!(s, data_range);
                        s += enc.mbc_enc_len(str, s);
                    }
                    if s >= range {
                        return MISMATCH;
                    }
                }
            } else {
                // check only
                if forward_search(reg, str, s, sch_range).is_none() {
                    return MISMATCH;
                }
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

        loop {
            try_at!(s, data_range);
            s += enc.mbc_enc_len(str, s);
            if s >= range {
                break;
            }
        }
        if s == range {
            // because an empty match with /$/
            try_at!(s, data_range);
        }
        MISMATCH
    } else {
        // backward search
        let mut upper = msa.start;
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
}
