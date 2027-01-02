//! Bit sets, multi-byte code ranges and character classes (`regparse.c`).

use alloc::vec::Vec;

use super::node::{CClassNode, CodeRanges};
use super::{opton_is_ascii_mode_ctype, ParseEnv};
use crate::enc::{onig_is_in_code_range, Encoding, ASCII_LIMIT};
use crate::types::*;

pub(super) fn bitset_set_range(bs: &mut BitSet, from: i32, to: i32) {
    if from > to || from >= SINGLE_BYTE_SIZE as i32 || to < 0 {
        return;
    }
    let from = from.max(0) as u32;
    let to = (to as u32).min(SINGLE_BYTE_SIZE - 1);
    let w_from = (from >> 5) as usize;
    let w_to = (to >> 5) as usize;
    let lo_mask = !0u32 << (from & 31);
    let hi_mask = !0u32 >> (31 - (to & 31));
    if w_from == w_to {
        bs[w_from] |= lo_mask & hi_mask;
    } else {
        bs[w_from] |= lo_mask;
        for w in &mut bs[w_from + 1..w_to] {
            *w = !0;
        }
        bs[w_to] |= hi_mask;
    }
}

fn bitset_invert(bs: &mut BitSet) {
    for w in bs {
        *w = !*w;
    }
}

fn bitset_and(dest: &mut BitSet, bs: &BitSet) {
    for (d, s) in dest.iter_mut().zip(bs) {
        *d &= s;
    }
}

fn bitset_or(dest: &mut BitSet, bs: &BitSet) {
    for (d, s) in dest.iter_mut().zip(bs) {
        *d |= s;
    }
}

/// `MBCODE_START_POS`; both encodings have a minimum length of one.
const MBCODE_START_POS: OnigCodePoint = 0x80;
const ALL: OnigCodePoint = !0;

pub(super) fn add_code_range_to_buf(
    pbuf: &mut CodeRanges,
    mut from: OnigCodePoint,
    mut to: OnigCodePoint,
) -> Result<(), i32> {
    if from > to {
        core::mem::swap(&mut from, &mut to);
    }

    // Inline fast path for 1- and 2-range multi-byte classes: zero heap allocation and exact
    // parity with C's range-coalescing rules (appends when `from > r_to`, merges when
    // `to + 1 >= r_from` or `to == ALL`).
    match pbuf {
        CodeRanges::None => {
            *pbuf = CodeRanges::Inline([1, from, to, 0, 0]);
            return Ok(());
        }
        CodeRanges::NoneNot => {
            *pbuf = CodeRanges::InlineNot([1, from, to, 0, 0]);
            return Ok(());
        }
        CodeRanges::Inline(r) | CodeRanges::InlineNot(r) if r[0] == 1 => {
            let (r_from, r_to) = (r[1], r[2]);
            if from > r_to {
                *r = [2, r_from, r_to, from, to];
            } else if to != ALL && to.wrapping_add(1) < r_from {
                *r = [2, from, to, r_from, r_to];
            } else {
                r[1] = from.min(r_from);
                r[2] = to.max(r_to);
            }
            return Ok(());
        }
        _ => {}
    }

    let bbuf = pbuf.get_or_init_vec();
    let n = bbuf[0] as usize;

    // A range past the last one is appended, which is what the searches below would come to:
    // the ctype tables are added in order, thousands of ranges at a time.
    if n != 0 && from > bbuf[2 * n] {
        if n >= ONIG_MAX_MULTI_BYTE_RANGES_NUM as usize {
            return Err(ONIGERR_TOO_MANY_MULTI_BYTE_RANGES);
        }
        bbuf.extend_from_slice(&[from, to]);
        bbuf[0] += 1;
        return Ok(());
    }

    // data[x*2] is bbuf[1 + x*2].
    let mut low = 0;
    let mut bound = n;
    while low < bound {
        let x = (low + bound) >> 1;
        if from > bbuf[1 + x * 2 + 1] {
            low = x + 1;
        } else {
            bound = x;
        }
    }

    let mut high = if to == ALL { n } else { low };
    let mut bound = n;
    while high < bound {
        let x = (high + bound) >> 1;
        if to.wrapping_add(1) >= bbuf[1 + x * 2] {
            high = x + 1;
        } else {
            bound = x;
        }
    }

    let inc_n = low as isize + 1 - high as isize;
    let new_n = n as isize + inc_n;
    if new_n > ONIG_MAX_MULTI_BYTE_RANGES_NUM as isize {
        return Err(ONIGERR_TOO_MANY_MULTI_BYTE_RANGES);
    }

    if inc_n != 1 {
        if from > bbuf[1 + low * 2] {
            from = bbuf[1 + low * 2];
        }
        if to < bbuf[1 + (high - 1) * 2 + 1] {
            to = bbuf[1 + (high - 1) * 2 + 1];
        }
    }

    // Replace ranges low..high with the one new range.
    bbuf.splice(1 + low * 2..1 + high * 2, [from, to]);
    bbuf[0] = new_n as OnigCodePoint;
    Ok(())
}

/// Adds ranges to a list of them, each after the end of the one before, and comes to what
/// `add_code_range_to_buf` would for one after the other: in one pass, where that searches the
/// list and moves its end for each. After an error there is no list any more.
struct AddInOrder<'a> {
    pbuf: &'a mut CodeRanges,
    /// The list as far as the ranges have come, with its count not yet right.
    done: Vec<OnigCodePoint>,
    /// The ranges after those, from `at` on.
    rest: Vec<OnigCodePoint>,
    at: usize,
}

impl<'a> AddInOrder<'a> {
    fn new(pbuf: &'a mut CodeRanges) -> Self {
        AddInOrder {
            done: pbuf.take_vec(),
            rest: Vec::new(),
            at: 0,
            pbuf,
        }
    }

    fn add(&mut self, mut from: OnigCodePoint, to: OnigCodePoint) -> Result<(), i32> {
        /// As many ranges are looked at one by one before the place is searched for.
        const NEAR: usize = 8;

        debug_assert!(from <= to);
        if self.done.is_empty() {
            self.done.reserve(32);
            self.done.push(0);
        }
        let mut last = to;
        if self.at == self.rest.len() {
            if self.done.len() == 1 || from > self.done[self.done.len() - 1] {
                return self.push(from, to);
            }
            // Many come inside of the last one, as after a table that goes to the end. With that one
            // taken out, there is always room for what they make together.
            if let [.., before, start, end] = self.done[..] {
                let is_only_last = self.done.len() == 3 || before < from;
                if is_only_last && start <= to.saturating_add(1) {
                    self.done.truncate(self.done.len() - 2);
                    return self.push(from.min(start), to.max(end));
                }
            }
            let ends_before = |r: &[OnigCodePoint; 2]| r[1] < from;
            let (done, _) = self.done[1..].as_chunks::<2>();
            let low = done.partition_point(ends_before);
            self.rest = self.done.split_off(1 + low * 2);
            self.at = 0;
        }
        let (rest, _) = self.rest[self.at..].as_chunks::<2>();
        let mut n = rest.iter().take(NEAR).take_while(|r| r[1] < from).count();
        if n == NEAR {
            n = rest.partition_point(|r| r[1] < from);
        }
        self.done.extend_from_slice(rest[..n].as_flattened());
        self.at += n * 2;
        // The last range can have been made longer by one that was in the list.
        if let [_, .., start, end] = self.done[..] {
            if end >= from {
                from = from.min(start);
                last = last.max(end);
                self.done.truncate(self.done.len() - 2);
            }
        }
        // One that starts right after `to` is joined too, but not one that ends right before
        // `from`, nor one that starts right after what has just been joined.
        while let Some(&[start, end]) = self.rest[self.at..].first_chunk::<2>() {
            if start > to.saturating_add(1) {
                break;
            }
            from = from.min(start);
            last = last.max(end);
            self.at += 2;
        }
        self.push(from, last)
    }

    fn push(&mut self, from: OnigCodePoint, to: OnigCodePoint) -> Result<(), i32> {
        let n = (self.done.len() - 1 + self.rest.len() - self.at) / 2;
        if n >= ONIG_MAX_MULTI_BYTE_RANGES_NUM as usize {
            return Err(ONIGERR_TOO_MANY_MULTI_BYTE_RANGES);
        }
        self.done.extend_from_slice(&[from, to]);
        Ok(())
    }

    fn finish(mut self) {
        if !self.done.is_empty() {
            self.done.extend_from_slice(&self.rest[self.at..]);
            self.done[0] = (self.done.len() / 2) as OnigCodePoint;
            self.pbuf.set_owned(self.done);
        }
    }
}

fn set_all_multi_byte_range(pbuf: &mut CodeRanges) -> Result<(), i32> {
    add_code_range_to_buf(pbuf, MBCODE_START_POS, ALL)
}

fn not_code_range_buf(bbuf: &CodeRanges, pbuf: &mut CodeRanges) -> Result<(), i32> {
    pbuf.clear_ranges();
    let Some(data) = bbuf.as_deref() else {
        return set_all_multi_byte_range(pbuf);
    };
    let n = data[0] as usize;
    if n == 0 {
        return set_all_multi_byte_range(pbuf);
    }

    // Fast path: when the first range starts above 0, `from - 1` cannot wrap and every output
    // range is strictly increasing and disjoint, so build the output buffer in one allocation.
    if data[1] > 0 {
        let mut buf = Vec::with_capacity(1 + (n + 1) * 2);
        buf.push(0);
        let mut out_n = 0usize;
        let mut pre = MBCODE_START_POS;
        let mut to = 0;
        for i in 0..n {
            let from = data[1 + i * 2];
            to = data[1 + i * 2 + 1];
            if pre < from {
                if out_n >= ONIG_MAX_MULTI_BYTE_RANGES_NUM as usize {
                    return Err(ONIGERR_TOO_MANY_MULTI_BYTE_RANGES);
                }
                buf.extend_from_slice(&[pre, from - 1]);
                out_n += 1;
            }
            if to == ALL {
                break;
            }
            pre = to + 1;
        }
        if to < ALL {
            if out_n >= ONIG_MAX_MULTI_BYTE_RANGES_NUM as usize {
                return Err(ONIGERR_TOO_MANY_MULTI_BYTE_RANGES);
            }
            buf.extend_from_slice(&[to + 1, ALL]);
            out_n += 1;
        }
        if out_n > 0 {
            buf[0] = out_n as OnigCodePoint;
            pbuf.set_owned(buf);
        }
        return Ok(());
    }

    let mut pre = MBCODE_START_POS;
    let mut to = 0;
    for i in 0..n {
        let from = data[1 + i * 2];
        to = data[1 + i * 2 + 1];
        // from == 0 wraps here, as in C.
        if pre <= from.wrapping_sub(1) {
            add_code_range_to_buf(pbuf, pre, from.wrapping_sub(1))?;
        }
        if to == ALL {
            break;
        }
        pre = to + 1;
    }
    if to < ALL {
        add_code_range_to_buf(pbuf, to + 1, ALL)?;
    }
    Ok(())
}

fn or_code_range_buf<'a>(
    mut bbuf1: &'a mut CodeRanges,
    mut not1: bool,
    mut bbuf2: &'a mut CodeRanges,
    mut not2: bool,
    pbuf: &mut CodeRanges,
) -> Result<(), i32> {
    pbuf.clear_ranges();
    if bbuf1.is_none() && bbuf2.is_none() {
        if not1 || not2 {
            return set_all_multi_byte_range(pbuf);
        }
        return Ok(());
    }

    if bbuf2.is_none() {
        (bbuf1, bbuf2) = (bbuf2, bbuf1);
        core::mem::swap(&mut not1, &mut not2);
    }

    if bbuf1.is_none() {
        if not1 {
            return set_all_multi_byte_range(pbuf);
        } else if !not2 {
            pbuf.assign_ranges(bbuf2.take_ranges());
            return Ok(());
        } else {
            return not_code_range_buf(bbuf2, pbuf);
        }
    }

    if not1 {
        (bbuf1, bbuf2) = (bbuf2, bbuf1);
        core::mem::swap(&mut not1, &mut not2);
    }

    // C reads bbuf1 without a null check here; it is non-null after the branches above.
    let empty: &[OnigCodePoint] = &[0];
    let data1: &[OnigCodePoint] = bbuf1.as_deref().unwrap_or(empty);
    let n1 = data1[0] as usize;

    if !not2 && !not1 {
        // 1 OR 2
        pbuf.assign_ranges(bbuf2.take_ranges());
    } else if !not1 {
        // 1 OR (not 2)
        not_code_range_buf(bbuf2, pbuf)?;
    }

    let mut ranges = AddInOrder::new(pbuf);
    for i in 0..n1 {
        ranges.add(data1[1 + i * 2], data1[1 + i * 2 + 1])?;
    }
    ranges.finish();
    Ok(())
}

fn and_code_range1(
    pbuf: &mut CodeRanges,
    mut from1: OnigCodePoint,
    mut to1: OnigCodePoint,
    ranges: &[[OnigCodePoint; 2]],
    start: &mut usize,
) -> Result<(), i32> {
    while *start < ranges.len() && ranges[*start][1] < from1 {
        *start += 1;
    }
    let orig_to1 = to1;
    let mut i = *start;
    while i < ranges.len() {
        let (from2, to2) = (ranges[i][0], ranges[i][1]);
        if to2 < orig_to1 {
            *start = i + 1;
        }
        if from2 < from1 {
            if to2 < from1 {
                i += 1;
                continue;
            }
            from1 = to2.wrapping_add(1);
        } else if from2 <= to1 {
            if to2 < to1 {
                if from1 <= from2.wrapping_sub(1) {
                    add_code_range_to_buf(pbuf, from1, from2.wrapping_sub(1))?;
                }
                from1 = to2.wrapping_add(1);
            } else {
                to1 = from2.wrapping_sub(1);
            }
        } else {
            from1 = from2;
        }
        if from1 > to1 {
            break;
        }
        i += 1;
    }
    if from1 <= to1 {
        add_code_range_to_buf(pbuf, from1, to1)?;
    }
    Ok(())
}

fn ranges_of(bbuf: &[OnigCodePoint]) -> &[OnigCodePoint] {
    &bbuf[1..1 + bbuf[0] as usize * 2]
}

fn and_code_range_buf<'a>(
    mut bbuf1: &'a mut CodeRanges,
    mut not1: bool,
    mut bbuf2: &'a mut CodeRanges,
    mut not2: bool,
    pbuf: &mut CodeRanges,
) -> Result<(), i32> {
    pbuf.clear_ranges();
    if bbuf1.is_none() {
        if not1 && bbuf2.is_some() {
            // not1 != 0 -> not2 == 0
            pbuf.assign_ranges(bbuf2.take_ranges());
        }
        return Ok(());
    } else if bbuf2.is_none() {
        if not2 {
            pbuf.assign_ranges(bbuf1.take_ranges());
        }
        return Ok(());
    }

    if not1 {
        (bbuf1, bbuf2) = (bbuf2, bbuf1);
        core::mem::swap(&mut not1, &mut not2);
    }

    let (Some(data1), Some(data2)) = (bbuf1.as_deref(), bbuf2.as_deref()) else {
        return Ok(());
    };
    let r1s = ranges_of(data1).as_chunks::<2>().0;
    let r2s = ranges_of(data2).as_chunks::<2>().0;

    if !not2 && !not1 {
        // 1 AND 2: two-pointer merge of sorted disjoint ranges in O(N + M).
        let (mut i, mut j) = (0, 0);
        while i < r1s.len() && j < r2s.len() {
            let (from1, to1) = (r1s[i][0], r1s[i][1]);
            let (from2, to2) = (r2s[j][0], r2s[j][1]);
            if to1 < from2 {
                i += 1;
            } else if to2 < from1 {
                j += 1;
            } else {
                add_code_range_to_buf(pbuf, from1.max(from2), to1.min(to2))?;
                if to1 < to2 {
                    i += 1;
                } else {
                    j += 1;
                }
            }
        }
    } else if !not1 {
        // 1 AND (not 2)
        let mut start = 0;
        for r1 in r1s {
            and_code_range1(pbuf, r1[0], r1[1], r2s, &mut start)?;
        }
    }
    Ok(())
}

pub(super) fn and_cclass(
    dest: &mut CClassNode,
    cc: &mut CClassNode,
    enc: Encoding,
) -> Result<(), i32> {
    let not1 = dest.is_not();
    let not2 = cc.is_not();
    let mut bsr1 = dest.bs;
    let mut bsr2 = cc.bs;
    if not1 {
        bitset_invert(&mut bsr1);
    }
    if not2 {
        bitset_invert(&mut bsr2);
    }
    bitset_and(&mut bsr1, &bsr2);
    dest.bs = bsr1;
    if not1 {
        bitset_invert(&mut dest.bs);
    }

    if !enc.is_singlebyte() {
        let mut pbuf = CodeRanges::None;
        if not1 && not2 {
            or_code_range_buf(&mut dest.mbuf, false, &mut cc.mbuf, false, &mut pbuf)?;
        } else {
            and_code_range_buf(&mut dest.mbuf, not1, &mut cc.mbuf, not2, &mut pbuf)?;
            if not1 {
                let mut tbuf = CodeRanges::None;
                not_code_range_buf(&pbuf, &mut tbuf)?;
                pbuf = tbuf;
            }
        }
        dest.mbuf.assign_ranges(pbuf);
    }
    Ok(())
}

pub(super) fn or_cclass(
    dest: &mut CClassNode,
    cc: &mut CClassNode,
    enc: Encoding,
) -> Result<(), i32> {
    let not1 = dest.is_not();
    let not2 = cc.is_not();
    let mut bsr1 = dest.bs;
    let mut bsr2 = cc.bs;
    if not1 {
        bitset_invert(&mut bsr1);
    }
    if not2 {
        bitset_invert(&mut bsr2);
    }
    bitset_or(&mut bsr1, &bsr2);
    dest.bs = bsr1;
    if not1 {
        bitset_invert(&mut dest.bs);
    }

    if !enc.is_singlebyte() {
        let mut pbuf = CodeRanges::None;
        if not1 && not2 {
            and_code_range_buf(&mut dest.mbuf, false, &mut cc.mbuf, false, &mut pbuf)?;
        } else {
            or_code_range_buf(&mut dest.mbuf, not1, &mut cc.mbuf, not2, &mut pbuf)?;
            if not1 {
                let mut tbuf = CodeRanges::None;
                not_code_range_buf(&pbuf, &mut tbuf)?;
                pbuf = tbuf;
            }
        }
        dest.mbuf.assign_ranges(pbuf);
    }
    Ok(())
}

fn add_ctype_to_cc_by_range(
    cc: &mut CClassNode,
    not: bool,
    sb_out: OnigCodePoint,
    mbr: &'static [OnigCodePoint],
    ctype: OnigCtype,
) -> Result<(), i32> {
    let n = mbr[0] as usize;
    let from_of = |i: usize| mbr[1 + i * 2];
    let to_of = |i: usize| mbr[2 + i * 2];

    // Fast path for standard Unicode ctypes: OR the precomputed ASCII bitset directly.
    if !not && sb_out == 0x80 && ctype <= ONIGENC_MAX_STD_CTYPE {
        bitset_or(
            &mut cc.bs,
            &crate::enc::unicode::STD_CTYPE_ASCII_BS[ctype as usize],
        );
        if cc.mbuf.is_none() {
            if let Some(static_mb) = crate::enc::unicode::ctype_mb_static(ctype) {
                cc.mbuf.set_static(static_mb);
                return Ok(());
            }
            let mut i = 0;
            while i < n && to_of(i) < 0x80 {
                i += 1;
            }
            if i < n {
                let partial = if from_of(i) < 0x80 {
                    let p = (0x80, to_of(i));
                    i += 1;
                    Some(p)
                } else {
                    None
                };
                let extra = usize::from(partial.is_some()) + (n - i);
                if extra > ONIG_MAX_MULTI_BYTE_RANGES_NUM as usize {
                    return Err(ONIGERR_TOO_MANY_MULTI_BYTE_RANGES);
                }
                let mut buf = Vec::with_capacity(1 + extra * 2);
                buf.push(extra as OnigCodePoint);
                if let Some((from, to)) = partial {
                    buf.extend_from_slice(&[from, to]);
                }
                if i < n {
                    buf.extend_from_slice(&mbr[1 + i * 2..1 + n * 2]);
                }
                cc.mbuf.set_owned(buf);
            }
            return Ok(());
        }
        let mut i = 0;
        while i < n && to_of(i) < 0x80 {
            i += 1;
        }
        if i < n {
            let mut ranges = AddInOrder::new(&mut cc.mbuf);
            if from_of(i) < 0x80 {
                ranges.add(0x80, to_of(i))?;
                i += 1;
            }
            while i < n {
                ranges.add(from_of(i), to_of(i))?;
                i += 1;
            }
            ranges.finish();
        }
        return Ok(());
    }

    // Fast path: empty `mbuf` and positive ctype can borrow static range tables directly,
    // or copy the `>= sb_out` tail in one allocation without incremental growth.
    if !not && cc.mbuf.is_none() {
        let mut i = 0;
        let mut partial: Option<(OnigCodePoint, OnigCodePoint)> = None;
        while i < n {
            let from = from_of(i);
            let to = to_of(i);
            if from >= sb_out {
                break;
            }
            if to >= sb_out {
                bitset_set_range(&mut cc.bs, from as i32, (sb_out - 1) as i32);
                partial = Some((sb_out, to));
                i += 1;
                break;
            }
            bitset_set_range(&mut cc.bs, from as i32, to as i32);
            i += 1;
        }
        if partial.is_none() && i == 0 && n > 0 {
            cc.mbuf.set_static(mbr);
            return Ok(());
        }
        if sb_out == 0x80 && (partial.is_some() || i < n) {
            if let Some(static_mb) = crate::enc::unicode::ctype_mb_static(ctype) {
                cc.mbuf.set_static(static_mb);
                return Ok(());
            }
        }
        let extra = usize::from(partial.is_some()) + (n - i);
        if extra > 0 {
            if extra > ONIG_MAX_MULTI_BYTE_RANGES_NUM as usize {
                return Err(ONIGERR_TOO_MANY_MULTI_BYTE_RANGES);
            }
            let mut buf = Vec::with_capacity(1 + extra * 2);
            buf.push(extra as OnigCodePoint);
            if let Some((from, to)) = partial {
                buf.extend_from_slice(&[from, to]);
            }
            if i < n {
                buf.extend_from_slice(&mbr[1 + i * 2..1 + n * 2]);
            }
            cc.mbuf.set_owned(buf);
        }
        return Ok(());
    }

    let mut ranges = AddInOrder::new(&mut cc.mbuf);
    if !not {
        let mut i = 0;
        while i < n {
            let from = from_of(i);
            let to = to_of(i);
            if from >= sb_out {
                break;
            }
            if to >= sb_out {
                bitset_set_range(&mut cc.bs, from as i32, (sb_out - 1) as i32);
                ranges.add(sb_out, to)?;
                i += 1;
                break;
            }
            bitset_set_range(&mut cc.bs, from as i32, to as i32);
            i += 1;
        }
        while i < n {
            ranges.add(from_of(i), to_of(i))?;
            i += 1;
        }
    } else {
        let mut prev: OnigCodePoint = 0;
        let mut hit_sb_out = false;
        'sb_end2: for i in 0..n {
            for j in prev..from_of(i) {
                if j >= sb_out {
                    hit_sb_out = true;
                    break 'sb_end2;
                }
                bitset_set_bit(&mut cc.bs, j);
            }
            prev = to_of(i).wrapping_add(1);
        }
        if !hit_sb_out {
            for j in prev..sb_out {
                bitset_set_bit(&mut cc.bs, j);
            }
        }

        prev = sb_out;
        for i in 0..n {
            if prev < from_of(i) {
                ranges.add(prev, from_of(i) - 1)?;
            }
            prev = to_of(i).wrapping_add(1);
            if prev == 0 {
                break;
            }
        }
        if prev != 0 {
            ranges.add(prev, ALL)?;
        }
    }
    ranges.finish();
    Ok(())
}

fn add_ctype_to_cc_by_range_limit(
    cc: &mut CClassNode,
    not: bool,
    sb_out: OnigCodePoint,
    mbr: &[OnigCodePoint],
    limit: OnigCodePoint,
    ctype: OnigCtype,
) -> Result<(), i32> {
    if !not && sb_out == 0x80 && limit == ASCII_LIMIT && ctype <= ONIGENC_MAX_STD_CTYPE {
        bitset_or(
            &mut cc.bs,
            &crate::enc::unicode::STD_CTYPE_ASCII_BS[ctype as usize],
        );
        return Ok(());
    }
    let n = mbr[0] as usize;
    let from_of = |i: usize| mbr[1 + i * 2];
    let to_of = |i: usize| mbr[2 + i * 2];

    if !not {
        let mut i = 0;
        'sb_end: while i < n {
            let mut j = from_of(i);
            while j <= to_of(i) {
                if j > limit {
                    return Ok(());
                }
                if j >= sb_out {
                    if j > from_of(i) {
                        let to = to_of(i).min(limit);
                        add_code_range_to_buf(&mut cc.mbuf, j, to)?;
                        i += 1;
                    }
                    break 'sb_end;
                }
                bitset_set_bit(&mut cc.bs, j);
                j += 1;
            }
            i += 1;
        }
        while i < n {
            let from = from_of(i);
            if from > limit {
                break;
            }
            let to = to_of(i).min(limit);
            add_code_range_to_buf(&mut cc.mbuf, from, to)?;
            i += 1;
        }
    } else {
        let mut prev: OnigCodePoint = 0;
        let mut goto_sb_end2 = false;
        'first: for i in 0..n {
            let from = from_of(i);
            if from > limit {
                for j in prev..sb_out {
                    bitset_set_bit(&mut cc.bs, j);
                }
                goto_sb_end2 = true;
                break 'first;
            }
            for j in prev..from {
                if j >= sb_out {
                    goto_sb_end2 = true;
                    break 'first;
                }
                bitset_set_bit(&mut cc.bs, j);
            }
            prev = to_of(i).min(limit).wrapping_add(1);
            if prev == 0 {
                return Ok(());
            }
        }
        if !goto_sb_end2 {
            for j in prev..sb_out {
                bitset_set_bit(&mut cc.bs, j);
            }
        }

        prev = sb_out;
        for i in 0..n {
            let from = from_of(i);
            if from > limit {
                break;
            }
            if prev < from {
                add_code_range_to_buf(&mut cc.mbuf, prev, from - 1)?;
            }
            prev = to_of(i).min(limit).wrapping_add(1);
            if prev == 0 {
                return Ok(());
            }
        }
        add_code_range_to_buf(&mut cc.mbuf, prev, ALL)?;
    }
    Ok(())
}

impl ParseEnv<'_> {
    pub(super) fn add_code_range(
        &self,
        pbuf: &mut CodeRanges,
        from: OnigCodePoint,
        to: OnigCodePoint,
    ) -> Result<(), i32> {
        if from > to {
            if self
                .syntax
                .is_behavior(crate::syntax::ONIG_SYN_ALLOW_EMPTY_RANGE_IN_CC)
            {
                return Ok(());
            }
            return Err(ONIGERR_EMPTY_RANGE_IN_CHAR_CLASS);
        }
        add_code_range_to_buf(pbuf, from, to)
    }

    pub(super) fn add_ctype_to_cc(
        &self,
        cc: &mut CClassNode,
        ctype: i32,
        not: bool,
    ) -> Result<(), i32> {
        let enc = self.enc;
        let ascii_mode = opton_is_ascii_mode_ctype(ctype, self.options);
        let ctype = ctype as OnigCtype;

        match enc.get_ctype_code_range(ctype) {
            Ok((sb_out, ranges)) => {
                return if !ascii_mode {
                    add_ctype_to_cc_by_range(cc, not, sb_out, ranges, ctype)
                } else {
                    add_ctype_to_cc_by_range_limit(cc, not, sb_out, ranges, ASCII_LIMIT, ctype)
                };
            }
            Err(r) if r != ONIG_NO_SUPPORT_CONFIG => return Err(r),
            Err(_) => {}
        }

        // Only reached for a single-byte encoding.
        let is_single = enc.is_singlebyte();
        let limit = if ascii_mode {
            ASCII_LIMIT
        } else {
            SINGLE_BYTE_SIZE
        };
        let single = |c: u32| is_single || enc.code_to_mbclen(c) == 1;

        match ctype {
            ONIGENC_CTYPE_ALPHA | ONIGENC_CTYPE_BLANK | ONIGENC_CTYPE_CNTRL
            | ONIGENC_CTYPE_DIGIT | ONIGENC_CTYPE_LOWER | ONIGENC_CTYPE_PUNCT
            | ONIGENC_CTYPE_SPACE | ONIGENC_CTYPE_UPPER | ONIGENC_CTYPE_XDIGIT
            | ONIGENC_CTYPE_ASCII | ONIGENC_CTYPE_ALNUM => {
                if not {
                    for c in 0..limit {
                        if single(c) && !enc.is_code_ctype(c, ctype) {
                            bitset_set_bit(&mut cc.bs, c);
                        }
                    }
                    for c in limit..SINGLE_BYTE_SIZE {
                        if single(c) {
                            bitset_set_bit(&mut cc.bs, c);
                        }
                    }
                    if !is_single {
                        set_all_multi_byte_range(&mut cc.mbuf)?;
                    }
                } else {
                    for c in 0..limit {
                        if single(c) && enc.is_code_ctype(c, ctype) {
                            bitset_set_bit(&mut cc.bs, c);
                        }
                    }
                }
            }
            ONIGENC_CTYPE_GRAPH | ONIGENC_CTYPE_PRINT | ONIGENC_CTYPE_WORD => {
                if not {
                    for c in 0..limit {
                        if single(c) && !enc.is_code_ctype(c, ctype) {
                            bitset_set_bit(&mut cc.bs, c);
                        }
                    }
                    for c in limit..SINGLE_BYTE_SIZE {
                        if single(c) {
                            bitset_set_bit(&mut cc.bs, c);
                        }
                    }
                    if ascii_mode && !is_single {
                        set_all_multi_byte_range(&mut cc.mbuf)?;
                    }
                } else {
                    for c in 0..limit {
                        if single(c) && enc.is_code_ctype(c, ctype) {
                            bitset_set_bit(&mut cc.bs, c);
                        }
                    }
                    if !ascii_mode && !is_single {
                        set_all_multi_byte_range(&mut cc.mbuf)?;
                    }
                }
            }
            _ => return Err(ONIGERR_PARSER_BUG),
        }
        Ok(())
    }
}

/// `onig_is_code_in_cc_len` (regcomp.c).
pub fn onig_is_code_in_cc_len(elen: i32, code: OnigCodePoint, cc: &CClassNode) -> bool {
    let found = if elen > 1 || code >= SINGLE_BYTE_SIZE {
        cc.mbuf
            .as_deref()
            .is_some_and(|m| onig_is_in_code_range(m, code))
    } else {
        bitset_at(&cc.bs, code)
    };
    found != cc.is_not()
}

/// `onig_is_code_in_cc` (regcomp.c).
pub fn onig_is_code_in_cc(enc: Encoding, code: OnigCodePoint, cc: &CClassNode) -> bool {
    let len = enc.code_to_mbclen(code);
    if len < 0 {
        return false;
    }
    onig_is_code_in_cc_len(len, code, cc)
}

/// `ADD_CODE_INTO_CC`; a range that does not fit is dropped, as in C.
pub(super) fn add_code_into_cc(cc: &mut CClassNode, code: OnigCodePoint, enc: Encoding) {
    if enc.code_to_mbclen(code) != 1 {
        let _ = add_code_range_to_buf(&mut cc.mbuf, code, code);
    } else {
        bitset_set_bit(&mut cc.bs, code);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Added = Result<CodeRanges, i32>;

    /// The list after `ranges`, or the error and at which of them: one by one, and in order.
    fn both(list: &CodeRanges, ranges: &[[OnigCodePoint; 2]]) -> [(usize, Added); 2] {
        let mut one_by_one = list.clone();
        let mut i = 0;
        let r = ranges.iter().try_for_each(|r| {
            i += 1;
            add_code_range_to_buf(&mut one_by_one, r[0], r[1])
        });
        let one_by_one = (i, r.map(|()| one_by_one));

        let mut in_order = list.clone();
        let mut i = 0;
        let mut add = AddInOrder::new(&mut in_order);
        let r = ranges.iter().try_for_each(|r| {
            i += 1;
            add.add(r[0], r[1])
        });
        if r.is_ok() {
            add.finish();
        }
        [one_by_one, (i, r.map(|()| in_order))]
    }

    /// `n` ranges, each after the one before, with few or no code points between and in them.
    fn some(n: usize, most: u32, random: &mut impl FnMut(u32) -> u32) -> Vec<[OnigCodePoint; 2]> {
        let mut ranges = Vec::new();
        let mut from = random(most);
        for _ in 0..n {
            let to = from + random(most);
            ranges.push([from, to]);
            from = to + 1 + random(most);
        }
        ranges
    }

    #[test]
    fn ranges_added_in_order_are_as_added_one_by_one() {
        let mut x = 1u32;
        let mut random = |n: u32| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 8) % n
        };
        let mut joined = 0;
        for i in 0..200_000 {
            let [n, m] = [random(9 + i / 5000) as usize, random(9) as usize];
            let mut list = CodeRanges::None;
            for r in some(n, 1 + i % 6, &mut random) {
                add_code_range_to_buf(&mut list, r[0], r[1]).unwrap();
            }
            let mut ranges = some(m, 1 + i / 6 % 6, &mut random);
            // up to the last code point, or right before it
            for (at, i) in [(8, 0), (9, 1)] {
                if random(10) == at {
                    if let Some(r) = ranges.last_mut() {
                        r[1] = ALL - i;
                    }
                }
            }
            if random(8) == 0 {
                add_code_range_to_buf(&mut list, ALL - random(4), ALL).unwrap();
            }
            // one that others come inside of
            if random(4) == 0 {
                let from = random(40);
                add_code_range_to_buf(&mut list, from, from + random(40)).unwrap();
            }
            let [a, b] = both(&list, &ranges);
            assert_eq!(a, b, "{ranges:?} to {list:?}");
            let len = |list: &CodeRanges| list.as_deref().map_or(0, |list| list.len() / 2);
            joined += usize::from(len(&a.1.unwrap()) < len(&list) + ranges.len());
        }
        assert!(joined > 50_000);
    }

    #[test]
    fn the_most_ranges_in_order_are_the_most_one_by_one() {
        const MOST: usize = ONIG_MAX_MULTI_BYTE_RANGES_NUM as usize;
        let every = |n: usize, by: u32, first: u32| -> Vec<[OnigCodePoint; 2]> {
            (0..n as u32).map(|i| [first + i * by; 2]).collect()
        };
        let mut seen = [0; 2];
        for n in [0, 1, MOST / 2, MOST - 1, MOST] {
            let m = MOST - n;
            for (n, m) in [(n, m), (n.saturating_sub(1), m), (n, m + 1), (n + 1, m)] {
                if n > MOST {
                    continue;
                }
                let mut list = CodeRanges::None;
                for r in every(n, 4, 100) {
                    add_code_range_to_buf(&mut list, r[0], r[1]).unwrap();
                }
                // inside of the last of the list
                if n > 0 {
                    let mut list = list.clone();
                    let from = 100 + 4 * (n as u32 - 1);
                    add_code_range_to_buf(&mut list, from, ALL).unwrap();
                    let [a, b] = both(&list, &every(m, 4, from + 1));
                    assert!(a == b && a.1 == Ok(list), "{n} and {m} inside");
                }
                // before, between and after those of the list, and one that joins all at the end
                for first in [0, 102, 100 + 4 * n as u32] {
                    for joins in [false, true] {
                        let mut ranges = every(m, 4, first);
                        if joins {
                            ranges.push([first + 4 * m as u32, ALL]);
                        }
                        let [a, b] = both(&list, &ranges);
                        seen[usize::from(a.1.is_err())] += 1;
                        assert!(a == b, "{n} and {m} from {first}, {joins}");
                    }
                }
            }
        }
        assert!(seen.iter().all(|&n| n > 10), "{seen:?}");
    }

    #[test]
    fn bitset_set_range_matches_bit_by_bit() {
        for from in (0..=256i32).step_by(if cfg!(miri) { 17 } else { 3 }) {
            for to in (from - 1..=260i32).step_by(if cfg!(miri) { 19 } else { 5 }) {
                let mut fast = BitSet::default();
                bitset_set_range(&mut fast, from, to);
                let mut slow = BitSet::default();
                let mut i = from;
                while i <= to && i < SINGLE_BYTE_SIZE as i32 {
                    if i >= 0 {
                        bitset_set_bit(&mut slow, i as u32);
                    }
                    i += 1;
                }
                assert_eq!(fast, slow, "{from}..={to}");
            }
        }
    }

    #[test]
    fn and_and_not_code_range_match_naive_c() {
        let naive_not = |bbuf: &CodeRanges| -> Result<CodeRanges, i32> {
            let mut out = CodeRanges::None;
            let Some(data) = bbuf.as_deref() else {
                set_all_multi_byte_range(&mut out)?;
                return Ok(out);
            };
            let n = data[0] as usize;
            if n == 0 {
                set_all_multi_byte_range(&mut out)?;
                return Ok(out);
            }
            let mut pre = MBCODE_START_POS;
            let mut to = 0;
            for i in 0..n {
                let from = data[1 + i * 2];
                to = data[1 + i * 2 + 1];
                if pre <= from.wrapping_sub(1) {
                    add_code_range_to_buf(&mut out, pre, from.wrapping_sub(1))?;
                }
                if to == ALL {
                    break;
                }
                pre = to + 1;
            }
            if to < ALL {
                add_code_range_to_buf(&mut out, to + 1, ALL)?;
            }
            Ok(out)
        };
        let naive_and = |b1: &CodeRanges, not1: bool, b2: &CodeRanges, not2: bool| -> CodeRanges {
            let mut out = CodeRanges::None;
            let (mut b1, mut not1, mut b2, mut not2) = (b1, not1, b2, not2);
            if b1.is_none() {
                if not1 && b2.is_some() {
                    out.assign_ranges(b2.clone());
                }
                return out;
            }
            if b2.is_none() {
                if not2 {
                    out.assign_ranges(b1.clone());
                }
                return out;
            }
            if not1 {
                core::mem::swap(&mut b1, &mut b2);
                core::mem::swap(&mut not1, &mut not2);
            }
            let d1 = ranges_of(b1.as_deref().unwrap()).as_chunks::<2>().0;
            let d2 = ranges_of(b2.as_deref().unwrap()).as_chunks::<2>().0;
            if !not1 && !not2 {
                for r1 in d1 {
                    for r2 in d2 {
                        if r2[0] > r1[1] {
                            break;
                        }
                        if r2[1] < r1[0] {
                            continue;
                        }
                        add_code_range_to_buf(&mut out, r1[0].max(r2[0]), r1[1].min(r2[1]))
                            .unwrap();
                    }
                }
            } else if !not1 {
                for r1 in d1 {
                    let (mut from1, mut to1) = (r1[0], r1[1]);
                    for r2 in d2 {
                        let (from2, to2) = (r2[0], r2[1]);
                        if from2 < from1 {
                            if to2 < from1 {
                                continue;
                            }
                            from1 = to2.wrapping_add(1);
                        } else if from2 <= to1 {
                            if to2 < to1 {
                                if from1 <= from2.wrapping_sub(1) {
                                    add_code_range_to_buf(&mut out, from1, from2.wrapping_sub(1))
                                        .unwrap();
                                }
                                from1 = to2.wrapping_add(1);
                            } else {
                                to1 = from2.wrapping_sub(1);
                            }
                        } else {
                            from1 = from2;
                        }
                        if from1 > to1 {
                            break;
                        }
                    }
                    if from1 <= to1 {
                        add_code_range_to_buf(&mut out, from1, to1).unwrap();
                    }
                }
            }
            out
        };

        let mut x = 0x1234_5678u32;
        let mut random = |n: u32| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 4) % n
        };
        let iters = if cfg!(miri) { 50 } else { 5_000 };
        for i in 0..iters {
            let mut b1 = CodeRanges::None;
            let mut b2 = CodeRanges::None;
            for r in some(random(10) as usize, 1 + i % 12, &mut random) {
                add_code_range_to_buf(&mut b1, r[0], r[1]).unwrap();
            }
            for r in some(random(10) as usize, 1 + (i / 3) % 12, &mut random) {
                add_code_range_to_buf(&mut b2, r[0], r[1]).unwrap();
            }
            if random(8) == 0 {
                add_code_range_to_buf(&mut b1, ALL - random(4), ALL).unwrap();
            }
            if random(8) == 0 {
                add_code_range_to_buf(&mut b2, ALL - random(4), ALL).unwrap();
            }
            let mut got_not = CodeRanges::None;
            assert_eq!(not_code_range_buf(&b1, &mut got_not), Ok(()));
            assert_eq!(got_not, naive_not(&b1).unwrap(), "not {b1:?}");

            for (not1, not2) in [(false, false), (false, true), (true, false)] {
                let want = naive_and(&b1, not1, &b2, not2);
                let mut a = b1.clone();
                let mut b = b2.clone();
                let mut got = CodeRanges::None;
                and_code_range_buf(&mut a, not1, &mut b, not2, &mut got).unwrap();
                assert_eq!(got, want, "and({not1}, {not2}) {b1:?} & {b2:?}");
            }
        }
    }
}
