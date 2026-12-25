//! `onig_search_with_param`: where a match can start, found with the optimization info, and
//! `match_at` at each such place.

use alloc::vec::Vec;

use super::vm::{match_at, ptr_num, MatchArg};
use super::{MatchParam, Region};
use crate::compile::{OptimizeType, Regex};
use crate::enc::{
    onigenc_get_prev_char_head, onigenc_get_right_adjust_char_head, onigenc_step_back, Encoding,
};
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
    let map_offset = reg.map_offset as usize;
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
        let next = s + usize::from(reg.map[usize::from(str[se + map_offset])]);
        if (next as isize) < end {
            s = onigenc_get_right_adjust_char_head(reg.enc, str, s, next);
        } else {
            break;
        }
    }
    None
}

fn sunday_quick_search(
    reg: &Regex,
    target: &[u8],
    str: &[u8],
    text: usize,
    text_range: usize,
) -> Option<usize> {
    let text_end = str.len() as isize;
    let map_offset = reg.map_offset as isize;
    let target_len = target.len();
    let end = if target_len as isize > text_end - text_range as isize {
        if target_len as isize > text_end - text as isize {
            return None;
        }
        str.len()
    } else {
        text_range + target_len
    };

    let last = target[target_len - 1];
    let mut s = text + target_len - 1;
    while s < end {
        if str[s] == last && ends_at(str, s, target) {
            return Some(s + 1 - target_len);
        }
        if text_end - s as isize <= map_offset {
            break;
        }
        let skip = usize::from(reg.map[usize::from(str[s + map_offset as usize])]);
        if skip >= end - s {
            break;
        }
        s += skip;
    }
    None
}

fn map_search(
    enc: Encoding,
    map: &[u8; CHAR_MAP_SIZE],
    str: &[u8],
    text: usize,
    text_range: usize,
) -> Option<usize> {
    let mut s = text;
    let range = text_range.min(str.len());
    while s < range {
        let c = str[s];
        if map[usize::from(c)] != 0 {
            return Some(s);
        }
        s += enc.mbc_enc_len(str, s);
    }
    None
}

fn map_search_backward(
    enc: Encoding,
    map: &[u8; CHAR_MAP_SIZE],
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
        if map[usize::from(str.get(s).copied().unwrap_or(0))] != 0 {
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

fn forward_search(
    reg: &Regex,
    str: &[u8],
    start: usize,
    range: usize,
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
            OptimizeType::StrFast => sunday_quick_search(reg, &reg.exact, str, p, range),
            OptimizeType::StrFastStepForward => {
                sunday_quick_search_step_forward(reg, &reg.exact, str, p, range)
            }
            OptimizeType::Map => map_search(enc, &reg.map, str, p, range),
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
            OptimizeType::Map => map_search_backward(enc, &reg.map, str, range, adjrange, p)?,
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
            ANCR_END_LINE => {
                if p != end && !enc.is_mbc_newline(str, p, end) {
                    p = onigenc_get_prev_char_head(enc, str, adjrange, p)?;
                    continue;
                }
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

/// The capture positions kept on the native stack for patterns with few groups.
const SMALL_MEM: usize = 16;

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

    if option & ONIG_OPTION_POSIX_REGION != 0 {
        return Err(ONIGERR_INVALID_ARGUMENT);
    }
    if let Some(region) = region.as_deref_mut() {
        region.resize_clear(reg.num_mem as usize + 1);
    }
    if start > str.len() || range > str.len() {
        return Ok(None);
    }
    if option & ONIG_OPTION_CHECK_VALIDITY_OF_STRING != 0
        && !reg.enc.is_valid_mbc_string(str, 0, str.len())
    {
        return Err(ONIGERR_INVALID_WIDE_CHAR_VALUE);
    }

    let data_range = if range > start { range } else { str.len() };

    let n = reg.num_mem as usize + 1;
    let mut small = [0usize; SMALL_MEM * 2];
    let mut big = Vec::new();
    let mems: &mut [usize] = if n <= SMALL_MEM {
        &mut small
    } else {
        big.resize(n * 2, 0);
        &mut big
    };
    let (mem_start, mem_end) = mems.split_at_mut(mems.len() / 2);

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
        mem_start,
        mem_end,
    };

    let found = match apply_anchor(reg, str, start, range) {
        Anchored::Mismatch => return Ok(None),
        Anchored::Empty => {
            if reg.threshold_len != 0 {
                return Ok(None);
            }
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

/// What the anchors of the pattern say about where a match can start.
fn apply_anchor(reg: &Regex, str: &[u8], start: usize, range: usize) -> Anchored {
    use Anchored::{Mismatch, Range};

    let end = str.len();
    if reg.anchor == 0 || end == 0 {
        return if end == 0 {
            Anchored::Empty
        } else {
            Range(start, range)
        };
    }
    let enc = reg.enc;
    let forward = range > start;
    let begin_position = || Range(start, if forward { start + 1 } else { start });

    // The `(SEMI_)END_BUF` cases.
    let end_buf = |min_semi_end: usize, max_semi_end: usize| {
        let (mut start, mut range) = (start, range);
        let dmin = i64::from(reg.anc_dist_min);
        let dmax = i64::from(reg.anc_dist_max);
        let (min_semi_end, max_semi_end) = (min_semi_end as i64, max_semi_end as i64);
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
    };

    if reg.anchor & ANCR_BEGIN_POSITION != 0 {
        // search start-position only
        begin_position()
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
        end_buf(end, end)
    } else if reg.anchor & ANCR_SEMI_END_BUF != 0 {
        match onigenc_step_back(enc, str, 0, end, 1) {
            Some(pre_end) if enc.is_mbc_newline(str, pre_end, end) => {
                if pre_end > 0 && start <= pre_end {
                    end_buf(pre_end, end)
                } else {
                    Range(start, range)
                }
            }
            _ => end_buf(end, end),
        }
    } else if reg.anchor & ANCR_ANYCHAR_INF_ML != 0 && forward {
        begin_position()
    } else {
        Range(start, range)
    }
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
                    let Some(LowHigh { low, high }) = sch_start
                        .and_then(|p| backward_search(reg, str, p, min_range, adjrange))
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
