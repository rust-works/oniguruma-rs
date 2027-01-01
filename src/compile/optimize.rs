//! The optimization info of `regcomp.c`: the exact string or character map the search looks
//! for first, how far from the start of a match it can be, and the anchors.
//!
//! The choices made here change which start positions are tried, so they are C's, oddities
//! included.

use alloc::vec::Vec;

use super::passes::*;
use super::tune::{distance_add, distance_multiply};
use super::{Compiler, OptimizeType};
use crate::enc::Encoding;
use crate::parse::*;
use crate::types::*;

const OPT_EXACT_MAXLEN: usize = 24;

/// `exact..exact_end`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Exact {
    len: u8,
    s: [u8; OPT_EXACT_MAXLEN],
}

impl core::ops::Deref for Exact {
    type Target = [u8];

    #[inline]
    fn deref(&self) -> &[u8] {
        &self.s[..usize::from(self.len)]
    }
}

/// The offsets of the two bytes of `s` to look for, the lower one first: those that text has the
/// fewest of. Two different ones if there are, as one byte twice says nothing on a line of it
/// (`xxname` on `xxxx`). For one byte they are the same.
fn rarest_two(s: &[u8]) -> (u8, u8) {
    /// How common a byte is in text, roughly, and in order only.
    const fn common(c: u8) -> u8 {
        match c {
            b' ' | b'e' => 9,
            b'a' | b'i' | b'n' | b'o' | b'r' | b's' | b't' => 8,
            b'c' | b'd' | b'h' | b'l' | b'm' | b'u' | b'p' => 6,
            b'f' | b'g' | b'b' | b'w' | b'y' | b'.' | b',' | b'"' | b'0' | b'1' | b'\n' => 5,
            b'2'..=b'9' | b'_' | b'-' | b'/' | b':' | b'v' | b'k' => 4,
            // the lead bytes, of which there are few, and the others in text that has them
            0xc2..=0xf4 => 7,
            0x80..=0xbf => 4,
            b'A'..=b'Z' => 3,
            _ => 2,
        }
    }
    static COMMON: [u8; 256] = {
        let mut t = [0; 256];
        let mut c = 0;
        while c < 256 {
            t[c] = common(c as u8);
            c += 1;
        }
        t
    };
    let common = |i: usize| COMMON[usize::from(s[i])];

    let (mut a, mut b) = (0, s.len() - 1);
    if b > 1 {
        if common(a) < common(b) {
            core::mem::swap(&mut a, &mut b);
        }
        // `a` is not rarer than `b`
        for i in 1..s.len() - 1 {
            if common(i) < common(b) {
                (a, b) = (b, i);
            } else if common(i) < common(a) {
                a = i;
            }
        }
    }
    if s[a] == s[b] {
        let others = (0..s.len()).filter(|&i| s[i] != s[b]);
        a = others.min_by_key(|&i| common(i)).unwrap_or(a);
    }
    (a.min(b) as u8, a.max(b) as u8)
}
const MAX_ND_OPT_INFO_REF_COUNT: i32 = 5;
const ANCR_ANYCHAR_INF_MASK: u32 = ANCR_ANYCHAR_INF | ANCR_ANYCHAR_INF_ML;

/// `MinMaxLen`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct MinMaxLen {
    min: OnigLen,
    max: OnigLen,
}

impl MinMaxLen {
    fn add(&mut self, add: &Self) {
        self.min = distance_add(self.min, add.min);
        self.max = distance_add(self.max, add.max);
    }

    fn alt_merge(&mut self, alt: &Self) {
        self.min = self.min.min(alt.min);
        self.max = self.max.max(alt.max);
    }
}

/// `OptAnc`.
#[derive(Debug, Clone, Copy, Default)]
struct OptAnc {
    left: u32,
    right: u32,
}

/// Anchors that are kept on the left.
fn is_left(a: u32) -> bool {
    !(a == ANCR_END_BUF
        || a == ANCR_SEMI_END_BUF
        || a == ANCR_END_LINE
        || a == ANCR_PREC_READ
        || a == ANCR_PREC_READ_NOT)
}

impl OptAnc {
    fn concat(left: Self, right: Self, left_len: OnigLen, right_len: OnigLen) -> Self {
        let mut to = Self {
            left: left.left,
            right: right.right,
        };
        if left_len == 0 {
            to.left |= right.left;
        }
        if right_len == 0 {
            to.right |= left.right;
        } else {
            to.right |= left.right & ANCR_PREC_READ_NOT;
        }
        to
    }

    fn is_set(&self, anc: u32) -> bool {
        (self.left | self.right) & anc != 0
    }

    fn add(&mut self, anc: u32) {
        if is_left(anc) {
            self.left |= anc;
        } else {
            self.right |= anc;
        }
    }

    fn remove(&mut self, anc: u32) {
        if is_left(anc) {
            self.left &= !anc;
        } else {
            self.right &= !anc;
        }
    }

    fn alt_merge(&mut self, add: &Self) {
        self.left &= add.left;
        self.right &= add.right;
    }
}

/// `OptStr`: a string every match has.
#[derive(Debug, Clone, Copy, Default)]
struct OptStr {
    /// Its position.
    mm: MinMaxLen,
    anc: OptAnc,
    reach_end: bool,
    len: u8,
    s: [u8; OPT_EXACT_MAXLEN],
}

impl OptStr {
    #[inline]
    fn clear(&mut self, mm: MinMaxLen) {
        self.mm = mm;
        self.anc = OptAnc::default();
        self.reach_end = false;
        self.len = 0;
    }
}

/// `OptMap`: the bytes a match can have at a position.
#[derive(Debug, Clone, Copy, Default)]
struct OptMap {
    mm: MinMaxLen,
    anc: OptAnc,
    /// Weighted value.
    value: i32,
    map: BitSet,
}

/// `OptNode`.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct OptNode {
    len: MinMaxLen,
    anc: OptAnc,
    /// At the boundary.
    sb: OptStr,
    /// In the middle.
    sm: OptStr,
    /// Of a `(?=...)`.
    spr: OptStr,
    /// At the boundary.
    map: OptMap,
}

/// Inline `[OptNode; 2]` + overflow `Vec<OptNode>` pool used during `set_optimize_info_from_tree`.
/// Recursive `optimize_*` functions pass `usize` slot indices instead of holding `OptNode`s on
/// the call stack, avoiding both stack bloat and heap allocations for shallow trees.
const OPT_POOL_INLINE: usize = 2;

#[derive(Debug)]
struct OptPool {
    inline: [OptNode; OPT_POOL_INLINE],
    overflow: Vec<OptNode>,
    used: usize,
}

impl OptPool {
    fn new() -> Self {
        Self {
            inline: [OptNode::default(); OPT_POOL_INLINE],
            overflow: Vec::new(),
            used: 0,
        }
    }

    #[inline]
    fn push(&mut self) -> usize {
        let idx = self.used;
        self.used += 1;
        if idx >= OPT_POOL_INLINE && idx - OPT_POOL_INLINE >= self.overflow.len() {
            self.grow_overflow();
        }
        idx
    }

    #[cold]
    #[inline(never)]
    fn grow_overflow(&mut self) {
        self.overflow.push(OptNode::default());
    }

    #[inline]
    fn pop(&mut self) {
        self.used -= 1;
    }

    #[inline]
    fn get(&self, idx: usize) -> &OptNode {
        if idx < OPT_POOL_INLINE {
            &self.inline[idx]
        } else {
            &self.overflow[idx - OPT_POOL_INLINE]
        }
    }

    #[inline]
    fn get_mut(&mut self, idx: usize) -> &mut OptNode {
        if idx < OPT_POOL_INLINE {
            &mut self.inline[idx]
        } else {
            &mut self.overflow[idx - OPT_POOL_INLINE]
        }
    }

    /// Returns mutable references to slots `a` and `b`, where `a < b`.
    #[inline]
    fn pair_mut(&mut self, a: usize, b: usize) -> (&mut OptNode, &mut OptNode) {
        debug_assert!(a < b);
        if b < OPT_POOL_INLINE {
            let (left, right) = self.inline.split_at_mut(b);
            (&mut left[a], &mut right[0])
        } else if a < OPT_POOL_INLINE {
            (&mut self.inline[a], &mut self.overflow[b - OPT_POOL_INLINE])
        } else {
            let (left, right) = self.overflow.split_at_mut(b - OPT_POOL_INLINE);
            (&mut left[a - OPT_POOL_INLINE], &mut right[0])
        }
    }
}

/// Scratch context for `optimize_nodes` so `OptPool` does not live on [`Compiler`] and leaf
/// roots never initialize `OptPool`.
struct Optimizer<'a, 'b, 'p> {
    c: &'a mut Compiler<'b, 'p>,
    pool: OptPool,
}

impl OptNode {
    /// `clear_node_opt_info` and `set_bound_node_opt_info`. Skips zeroing unused `s` arrays and
    /// skips zeroing `map.map` when `map.value == 0` (already all zeros).
    #[inline(never)]
    fn reset(&mut self, mm: MinMaxLen) {
        self.len = MinMaxLen::default();
        self.anc = OptAnc::default();
        self.sb.clear(mm);
        self.sm.clear(MinMaxLen::default());
        self.spr.clear(mm);
        if self.map.value != 0 {
            self.map = OptMap::default();
        } else {
            self.map.anc = OptAnc::default();
        }
        self.map.mm = mm;
    }

    /// For a quantifier with a body that has this and is there `lower` times.
    #[inline(never)]
    fn repeat_exact(&mut self, lower: i32, enc: Encoding) {
        let sb = self.sb;
        let mut i = 2;
        while i <= lower && usize::from(self.sb.len) < OPT_EXACT_MAXLEN {
            if concat_opt_exact(&mut self.sb, &sb, enc) {
                break;
            }
            i += 1;
        }
        if i < lower {
            self.sb.reach_end = false;
        }
    }
}

/// `map_position_value`.
fn map_position_value(i: u8) -> i32 {
    #[rustfmt::skip]
    const VALS: [u8; 128] = [
         5,  1,  1,  1,  1,  1,  1,  1,  1, 10, 10,  1,  1, 10,  1,  1,
         1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,
        12,  4,  7,  4,  4,  4,  4,  4,  4,  5,  5,  5,  5,  5,  5,  5,
         6,  6,  6,  6,  6,  6,  6,  6,  6,  6,  5,  5,  5,  5,  5,  5,
         5,  6,  6,  6,  6,  7,  6,  6,  6,  6,  6,  6,  6,  6,  6,  6,
         6,  6,  6,  6,  6,  6,  6,  6,  6,  6,  6,  5,  6,  5,  5,  5,
         5,  6,  6,  6,  6,  7,  6,  6,  6,  6,  6,  6,  6,  6,  6,  6,
         6,  6,  6,  6,  6,  6,  6,  6,  6,  6,  6,  5,  5,  5,  5,  1,
    ];
    VALS.get(i as usize).map_or(4, |&v| i32::from(v))
}

/// `distance_value`: about `1000 / (max - min + 1)`.
fn distance_value(mm: &MinMaxLen) -> i32 {
    #[rustfmt::skip]
    const DIST_VALS: [u16; 100] = [
        1000,  500,  333,  250,  200,  167,  143,  125,  111,  100,
          91,   83,   77,   71,   67,   63,   59,   56,   53,   50,
          48,   45,   43,   42,   40,   38,   37,   36,   34,   33,
          32,   31,   30,   29,   29,   28,   27,   26,   26,   25,
          24,   24,   23,   23,   22,   22,   21,   21,   20,   20,
          20,   19,   19,   19,   18,   18,   18,   17,   17,   17,
          16,   16,   16,   16,   15,   15,   15,   15,   14,   14,
          14,   14,   14,   14,   13,   13,   13,   13,   13,   13,
          12,   12,   12,   12,   12,   12,   11,   11,   11,   11,
          11,   11,   11,   11,   11,   10,   10,   10,   10,   10,
    ];
    if mm.max == INFINITE_LEN {
        return 0;
    }
    let d = mm.max.wrapping_sub(mm.min);
    DIST_VALS.get(d as usize).map_or(1, |&v| i32::from(v))
}

/// `comp_distance_value`: positive if the second is better.
fn comp_distance_value(d1: &MinMaxLen, d2: &MinMaxLen, v1: i32, v2: i32) -> i32 {
    if v2 <= 0 {
        return -1;
    }
    if v1 <= 0 {
        return 1;
    }

    let v1 = v1 * distance_value(d1);
    let v2 = v2 * distance_value(d2);

    if v2 > v1 {
        1
    } else if v2 < v1 {
        -1
    } else if d2.min < d1.min {
        1
    } else if d2.min > d1.min {
        -1
    } else {
        0
    }
}

/// `concat_opt_exact`: true if `to` is full.
fn concat_opt_exact(to: &mut OptStr, add: &OptStr, enc: Encoding) -> bool {
    let s = &add.s[..usize::from(add.len)];
    let i = usize::from(to.len);
    let (p, full) = if enc == Encoding::Ascii {
        let avail = OPT_EXACT_MAXLEN - i;
        if s.len() <= avail {
            (s.len(), false)
        } else {
            (avail, true)
        }
    } else if i + s.len() + 3 <= OPT_EXACT_MAXLEN {
        (s.len(), false)
    } else {
        let mut p = 0;
        let mut full = false;
        while p < s.len() {
            let len = enc.mbc_enc_len(s, p);
            if i + p + len > OPT_EXACT_MAXLEN {
                full = true;
                break;
            }
            p += len.min(s.len() - p);
        }
        (p, full)
    };
    to.s[i..i + p].copy_from_slice(&s[..p]);

    to.len = (i + p) as u8;
    to.reach_end = p == s.len() && add.reach_end;

    let mut anc = OptAnc::concat(to.anc, add.anc, 1, 1);
    if !to.reach_end {
        anc.right = 0;
    }
    to.anc = anc;
    full
}

/// `concat_opt_exact_str`.
fn concat_opt_exact_str(to: &mut OptStr, s: &[u8], enc: Encoding) {
    let i = usize::from(to.len);
    let p = if enc == Encoding::Ascii {
        s.len().min(OPT_EXACT_MAXLEN - i)
    } else if i + s.len() + 3 <= OPT_EXACT_MAXLEN {
        s.len()
    } else {
        let mut p = 0;
        while p < s.len() && i + p < OPT_EXACT_MAXLEN {
            let len = enc.mbc_enc_len(s, p);
            if i + p + len > OPT_EXACT_MAXLEN {
                break;
            }
            p += len.min(s.len() - p);
        }
        p
    };
    to.s[i..i + p].copy_from_slice(&s[..p]);

    to.len = (i + p) as u8;
    if p >= s.len() {
        to.reach_end = true;
    }
}

fn alt_merge_opt_exact(to: &mut OptStr, add: &OptStr, enc: Encoding) {
    if add.len == 0 || to.len == 0 || to.mm != add.mm {
        to.clear(MinMaxLen::default());
        return;
    }

    let to_len = usize::from(to.len);
    let add_len = usize::from(add.len);
    let to_s = &to.s[..to_len];
    let add_s = &add.s[..add_len];
    let mut i = 0;
    while i < to_len && i < add_len {
        if to_s[i] != add_s[i] {
            break;
        }
        let len = enc.mbc_enc_len(to_s, i);
        if (1..len).any(|j| to_s.get(i + j) != add_s.get(i + j)) {
            break;
        }
        i += len;
    }
    let i = i.min(OPT_EXACT_MAXLEN);

    if !add.reach_end || i < add_len || i < to_len {
        to.reach_end = false;
    }
    to.len = i as u8;

    to.anc.alt_merge(&add.anc);
    if !to.reach_end {
        to.anc.right = 0;
    }
}

/// `select_opt_exact`: keeps the better of the two in `now`.
fn select_opt_exact(now: &mut OptStr, alt: &OptStr) {
    let mut vn = now.len as i32;
    let mut va = alt.len as i32;

    if va == 0 {
        return;
    } else if vn == 0 {
        *now = *alt;
        return;
    } else if vn <= 2 && va <= 2 {
        // a big value of the table means a low price
        va = map_position_value(now.s[0]);
        vn = map_position_value(alt.s[0]);

        if now.len > 1 {
            vn += 5;
        }
        if alt.len > 1 {
            va += 5;
        }
    }

    vn *= 2;
    va *= 2;

    if comp_distance_value(&now.mm, &alt.mm, vn, va) > 0 {
        *now = *alt;
    }
}

fn add_char_opt_map(m: &mut OptMap, c: u8) {
    if !bitset_at(&m.map, u32::from(c)) {
        bitset_set_bit(&mut m.map, u32::from(c));
        m.value += map_position_value(c);
    }
}

fn select_opt_map(now: &mut OptMap, alt: &OptMap) {
    const Z: i32 = 1 << 15; // something big

    if alt.value == 0 {
        return;
    }
    if now.value == 0 {
        *now = *alt;
        return;
    }

    let vn = Z / now.value;
    let va = Z / alt.value;
    if comp_distance_value(&now.mm, &alt.mm, vn, va) > 0 {
        *now = *alt;
    }
}

fn comp_opt_exact_or_map(e: &OptStr, m: &OptMap) -> i32 {
    const COMP_EM_BASE: i32 = 20;
    if m.value <= 0 {
        return -1;
    }

    let case_value = 3;
    let ae = COMP_EM_BASE * e.len as i32 * case_value;
    let am = COMP_EM_BASE * 5 * 2 / m.value;
    comp_distance_value(&e.mm, &m.mm, ae, am)
}

fn alt_merge_opt_map(to: &mut OptMap, add: &OptMap) {
    if to.value == 0 {
        return;
    }
    if add.value == 0 || to.mm.max < add.mm.min {
        *to = OptMap::default();
        return;
    }

    to.mm.alt_merge(&add.mm);

    let mut delta = 0i32;
    for i in 0..4 {
        let added = add.map[i] & !to.map[i];
        to.map[i] |= added;
        let mut left = added;
        while left != 0 {
            delta += map_position_value((i * 32) as u8 + left.trailing_zeros() as u8);
            left &= left - 1;
        }
    }
    let mut hi_added = 0u32;
    for i in 4..BITSET_REAL_SIZE {
        let added = add.map[i] & !to.map[i];
        to.map[i] |= added;
        hi_added += added.count_ones();
    }
    to.value += delta + (hi_added as i32) * 4;

    to.anc.alt_merge(&add.anc);
}

/// `concat_left_node_opt_info`; `add` is changed as in C.
fn concat_left_node_opt_info(enc: Encoding, to: &mut OptNode, add: &mut OptNode) {
    to.anc = OptAnc::concat(to.anc, add.anc, to.len.max, add.len.max);

    if add.sb.len > 0 && to.len.max == 0 {
        add.sb.anc = OptAnc::concat(to.anc, add.sb.anc, to.len.max, add.len.max);
    }

    if add.map.value > 0 && to.len.max == 0 && add.map.mm.max == 0 {
        add.map.anc.left |= to.anc.left;
    }

    let sb_reach = to.sb.reach_end;
    let sm_reach = to.sm.reach_end;

    if add.len.max != 0 {
        to.sb.reach_end = false;
        to.sm.reach_end = false;
    }

    if add.sb.len > 0 {
        if sb_reach {
            concat_opt_exact(&mut to.sb, &add.sb, enc);
            add.sb.clear(MinMaxLen::default());
        } else if sm_reach {
            concat_opt_exact(&mut to.sm, &add.sb, enc);
            add.sb.clear(MinMaxLen::default());
        }
    }
    select_opt_exact(&mut to.sm, &add.sb);
    select_opt_exact(&mut to.sm, &add.sm);

    if to.spr.len > 0 {
        if add.len.max > 0 {
            let spr = to.spr;
            if spr.mm.max == 0 {
                select_opt_exact(&mut to.sb, &spr);
            } else {
                select_opt_exact(&mut to.sm, &spr);
            }
        }
    } else if add.spr.len > 0 {
        to.spr = add.spr;
    }

    select_opt_map(&mut to.map, &add.map);
    to.len.add(&add.len);
}

fn alt_merge_node_opt_info(to: &mut OptNode, add: &OptNode, enc: Encoding) {
    to.anc.alt_merge(&add.anc);
    alt_merge_opt_exact(&mut to.sb, &add.sb, enc);
    alt_merge_opt_exact(&mut to.sm, &add.sm, enc);
    alt_merge_opt_exact(&mut to.spr, &add.spr, enc);
    alt_merge_opt_map(&mut to.map, &add.map);
    to.len.alt_merge(&add.len);
}

/// `set_sunday_quick_search_or_bmh_skip_table`, without case expansion. Returns the offset.
pub(super) fn skip_table(enc: Encoding, s: &[u8]) -> ([u8; CHAR_MAP_SIZE], i32) {
    let mut offset = enc.skip_offset() as i32;
    if offset == 7 {
        // ENC_SKIP_OFFSET_1_OR_0
        let mut p = 0;
        loop {
            let len = enc.mbc_enc_len(s, p);
            if p + len >= s.len() {
                offset = i32::from(len == 1);
                break;
            }
            p += len;
        }
    }

    // C refuses a string for which this is more than 254; `OPT_EXACT_MAXLEN` is below that
    let mut skip = [(s.len() as i32 + offset) as u8; CHAR_MAP_SIZE];

    let mut p = 0;
    while p < s.len() {
        let clen = enc.mbc_enc_len(s, p).min(s.len() - p);
        let len = (s.len() - p) as i32;
        for j in 0..clen {
            let z = len - j as i32 + (offset - 1);
            if z <= 0 {
                break;
            }
            skip[s[p + j] as usize] = z as u8;
        }
        p += clen;
    }
    (skip, offset)
}

impl Compiler<'_, '_> {
    /// `node_max_byte_len`. Inlined as `node_min_byte_len` is.
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn node_max_byte_len(&mut self, node: NodeId) -> OnigLen {
        match &self.env.tree[node].kind {
            NodeKind::String(s) => s.s.len() as OnigLen,
            NodeKind::Ctype(_) | NodeKind::CClass(_) => self.env.enc.max_enc_len() as OnigLen,
            _ => self.node_max_byte_len_below(node),
        }
    }

    fn node_max_byte_len_below(&mut self, node: NodeId) -> OnigLen {
        let mut len: OnigLen = 0;
        match &self.env.tree[node].kind {
            NodeKind::List(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    let tmax = self.node_max_byte_len(c.car);
                    len = distance_add(len, tmax);
                    next = c.cdr;
                }
            }
            NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    len = len.max(self.node_max_byte_len(c.car));
                    next = c.cdr;
                }
            }
            NodeKind::BackRef(br) => {
                let n = &self.env.tree[node];
                if !n.has_status(ND_ST_CHECKER) {
                    if n.has_status(ND_ST_RECURSION) {
                        if n.has_status(ND_ST_NEST_LEVEL) {
                            len = INFINITE_LEN;
                        }
                    } else {
                        for i in 0..br.backs.len() {
                            let back = self.env.tree[node].backref().backs[i];
                            if let Ok(mem) = self.mem_node(back) {
                                len = len.max(self.node_max_byte_len(mem));
                            }
                        }
                    }
                }
            }
            NodeKind::Call(c) => {
                if self.env.tree[node].has_status(ND_ST_RECURSION) {
                    len = INFINITE_LEN;
                } else if let Some(body) = c.body {
                    len = self.node_max_byte_len(body);
                }
            }
            NodeKind::Quant(q) => {
                let (upper, body) = (q.upper, q.body);
                if let (true, Some(body)) = (upper != 0, body) {
                    len = self.node_max_byte_len(body);
                    if len != 0 {
                        len = if upper != INFINITE_REPEAT {
                            distance_multiply(len, upper)
                        } else {
                            INFINITE_LEN
                        };
                    }
                }
            }
            NodeKind::Bag(_) => len = self.node_max_byte_len_bag(node),
            // and strings and classes, which don't come here
            _ => {}
        }
        len
    }

    fn node_max_byte_len_bag(&mut self, node: NodeId) -> OnigLen {
        let Some(body) = self.env.tree[node].body() else {
            return 0;
        };
        let n = &self.env.tree[node];
        if memory_regnum(n).is_some() {
            if n.has_status(ND_ST_FIXED_MAX) {
                return n.bag().max_len;
            }
            if n.has_status(ND_ST_MARK1) {
                return INFINITE_LEN;
            }
            self.env.tree[node].status |= ND_ST_MARK1;
            let len = self.node_max_byte_len(body);
            self.env.tree[node].status &= !ND_ST_MARK1;

            self.env.tree[node].bag_mut().max_len = len;
            self.env.tree[node].status |= ND_ST_FIXED_MAX;
            return len;
        }

        let Some((then, els)) = if_else_parts(n) else {
            return self.node_max_byte_len(body);
        };
        let mut len = self.node_max_byte_len(body);
        if let Some(then) = then {
            len = distance_add(len, self.node_max_byte_len(then));
        }
        let elen = match els {
            Some(els) => self.node_max_byte_len(els),
            None => 0,
        };
        len.max(elen)
    }
}

/// Populates `opt` (which must already be reset) for a `String` or `CClass` node.
#[inline]
fn optimize_string_or_cclass(kind: &NodeKind, enc: Encoding, opt: &mut OptNode) {
    match kind {
        NodeKind::String(s) => {
            concat_opt_exact_str(&mut opt.sb, &s.s, enc);
            if let Some(&c) = s.s.first() {
                add_char_opt_map(&mut opt.map, c);
            }
            let len = s.s.len() as OnigLen;
            opt.len = MinMaxLen { min: len, max: len };
        }
        NodeKind::CClass(cc) => {
            // no need to check ignore case (set in tune_tree())
            if cc.mbuf.is_some() || cc.is_not() {
                opt.len = MinMaxLen {
                    min: enc.min_enc_len() as OnigLen,
                    max: enc.max_enc_len() as OnigLen,
                };
            } else {
                opt.map.map = cc.bs;
                let mut val = 0i32;
                for (w, &bits) in cc.bs[..4].iter().enumerate() {
                    let mut bits = bits;
                    while bits != 0 {
                        val += map_position_value((w * 32) as u8 + bits.trailing_zeros() as u8);
                        bits &= bits - 1;
                    }
                }
                let hi_bits = cc.bs[4].count_ones()
                    + cc.bs[5].count_ones()
                    + cc.bs[6].count_ones()
                    + cc.bs[7].count_ones();
                opt.map.value = val + (hi_bits as i32) * 4;
                opt.len = MinMaxLen { min: 1, max: 1 };
            }
        }
        _ => {}
    }
}

/// Populates `opt` (which must already be reset) for a `Ctype` node.
#[inline]
fn optimize_ctype_into(c: &CtypeNode, enc: Encoding, opt: &mut OptNode) {
    let max = enc.max_enc_len() as OnigLen;
    let min;
    if max == 1 {
        min = 1;
        if c.ctype == ONIGENC_CTYPE_WORD as i32 {
            let range = if c.ascii_mode { 128 } else { SINGLE_BYTE_SIZE };
            if c.not {
                for i in 0..range {
                    if !enc.is_code_word(i) {
                        add_char_opt_map(&mut opt.map, i as u8);
                    }
                }
                for i in range..SINGLE_BYTE_SIZE {
                    add_char_opt_map(&mut opt.map, i as u8);
                }
            } else {
                for i in 0..range {
                    if enc.is_code_word(i) {
                        add_char_opt_map(&mut opt.map, i as u8);
                    }
                }
            }
        }
    } else {
        min = enc.min_enc_len() as OnigLen;
    }
    opt.len = MinMaxLen { min, max };
}

impl Optimizer<'_, '_, '_> {
    /// `optimize_nodes`; `mm` is the position of `node` in the match. What `opt` had before is
    /// gone.
    fn optimize_nodes(&mut self, node: NodeId, opt: usize, mm: MinMaxLen) -> Result<(), i32> {
        // these start with what is below them
        match &self.c.tuner.env.tree[node].kind {
            NodeKind::Alt(_) => return self.optimize_alt(node, opt, mm),
            NodeKind::Quant(_) => return self.optimize_quant(node, opt, mm),
            NodeKind::Bag(_) => return self.optimize_bag(node, opt, mm),
            _ => self.pool.get_mut(opt).reset(mm),
        }

        match &self.c.tuner.env.tree[node].kind {
            NodeKind::List(_) => self.optimize_list(node, opt, mm),
            NodeKind::Ctype(_) => {
                let enc = self.c.tuner.reg.enc;
                let c = self.c.tuner.env.tree[node].ctype();
                optimize_ctype_into(c, enc, self.pool.get_mut(opt));
                Ok(())
            }
            NodeKind::Anchor(_) => self.optimize_anchor(node, opt, mm),
            NodeKind::String(_) | NodeKind::CClass(_) | NodeKind::BackRef(_) => {
                self.optimize_plain(node, opt);
                Ok(())
            }
            NodeKind::Call(c) => {
                if self.c.tuner.env.tree[node].has_status(ND_ST_RECURSION) {
                    self.pool.get_mut(opt).len = MinMaxLen {
                        min: 0,
                        max: INFINITE_LEN,
                    };
                    Ok(())
                } else {
                    let body = c.body.ok_or(ONIGERR_PARSER_BUG)?;
                    self.optimize_nodes(body, opt, mm)
                }
            }
            NodeKind::Gimmick(_) => Ok(()),
            NodeKind::Alt(_) | NodeKind::Quant(_) | NodeKind::Bag(_) => Err(ONIGERR_PARSER_BUG),
        }
    }

    /// `optimize_nodes` for what has nothing below it. On its own, as its locals would add to the
    /// native stack for each level in a build without optimization.
    #[inline]
    fn optimize_plain(&mut self, node: NodeId, opt: usize) {
        let enc = self.c.tuner.reg.enc;
        match &self.c.tuner.env.tree[node].kind {
            NodeKind::String(_) | NodeKind::CClass(_) => {
                optimize_string_or_cclass(
                    &self.c.tuner.env.tree[node].kind,
                    enc,
                    self.pool.get_mut(opt),
                );
            }
            NodeKind::BackRef(_) if !self.c.tuner.env.tree[node].has_status(ND_ST_CHECKER) => {
                let min = self.c.node_min_byte_len(node);
                let max = self.c.node_max_byte_len(node);
                self.pool.get_mut(opt).len = MinMaxLen { min, max };
            }
            _ => {}
        }
    }

    /// Computes the exact `opt.len.max` that `optimize_nodes` would produce for `node` without
    /// running full optimization info propagation. Returns `None` for nodes whose `optimize_nodes`
    /// visit can have observable side effects (`lacks_else`, `opt_count`, `ND_ST_FIXED_MIN/MAX`)
    /// or depend on them (`Call`, `BackRef`, `BagType::IfElse`, `ANCR_PREC_READ`, and
    /// `BagType::Memory` when `num_call > 0`).
    fn opt_max_byte_len(&self, node: NodeId) -> Option<OnigLen> {
        let enc = self.c.tuner.reg.enc;
        match &self.c.tuner.env.tree[node].kind {
            NodeKind::String(s) => Some(s.s.len() as OnigLen),
            NodeKind::CClass(cc) if cc.mbuf.is_none() && !cc.is_not() => Some(1),
            NodeKind::CClass(_) | NodeKind::Ctype(_) => Some(enc.max_enc_len() as OnigLen),
            NodeKind::Gimmick(_) => Some(0),
            NodeKind::Anchor(a) => {
                if a.anchor_type == ANCR_PREC_READ {
                    None
                } else {
                    Some(0)
                }
            }
            NodeKind::List(_) => {
                let mut len = 0;
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.c.tuner.env.tree[n].cons();
                    len = distance_add(len, self.opt_max_byte_len(c.car)?);
                    next = c.cdr;
                }
                Some(len)
            }
            NodeKind::Alt(_) => {
                let mut max = 0;
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.c.tuner.env.tree[n].cons();
                    max = max.max(self.opt_max_byte_len(c.car)?);
                    next = c.cdr;
                }
                Some(max)
            }
            NodeKind::Quant(q) => {
                if q.upper == 0 {
                    return Some(0);
                }
                let bmax = self.opt_max_byte_len(q.body?)?;
                Some(if q.upper == INFINITE_REPEAT {
                    if bmax > 0 {
                        INFINITE_LEN
                    } else {
                        0
                    }
                } else {
                    distance_multiply(bmax, q.upper)
                })
            }
            NodeKind::Bag(b) => match b.bag {
                BagType::StopBacktrack | BagType::Option { .. } => self.opt_max_byte_len(b.body?),
                BagType::Memory { .. } => {
                    if self.c.tuner.env.num_call > 0 {
                        None
                    } else {
                        self.opt_max_byte_len(b.body?)
                    }
                }
                BagType::IfElse { .. } => None,
            },
            NodeKind::Call(_) | NodeKind::BackRef(_) => None,
        }
    }

    fn optimize_list(&mut self, node: NodeId, opt: usize, mm: MinMaxLen) -> Result<(), i32> {
        let xo = self.pool.push();
        self.optimize_list_with(node, opt, mm, xo)?;
        self.pool.pop();
        Ok(())
    }

    /// `optimize_list`, with `xo` for its elements.
    fn optimize_list_with(
        &mut self,
        node: NodeId,
        opt: usize,
        mm: MinMaxLen,
        xo: usize,
    ) -> Result<(), i32> {
        let mut pos = mm;
        let mut next = Some(node);
        while let Some(n) = next {
            let c = self.c.tuner.env.tree[n].cons();
            self.optimize_nodes(c.car, xo, pos)?;
            let enc = self.c.tuner.reg.enc;
            let (opt_node, xo_node) = self.pool.pair_mut(opt, xo);
            pos.add(&xo_node.len);
            concat_left_node_opt_info(enc, opt_node, xo_node);
            next = c.cdr;
        }
        Ok(())
    }

    fn optimize_alt(&mut self, node: NodeId, opt: usize, mm: MinMaxLen) -> Result<(), i32> {
        let c = self.c.tuner.env.tree[node].cons();
        self.optimize_nodes(c.car, opt, mm)?;
        let xo = self.pool.push();
        let mut next = c.cdr;
        while let Some(n) = next {
            let c = self.c.tuner.env.tree[n].cons();
            self.optimize_nodes(c.car, xo, mm)?;
            let enc = self.c.tuner.reg.enc;
            let (opt_node, xo_node) = self.pool.pair_mut(opt, xo);
            alt_merge_node_opt_info(opt_node, xo_node, enc);
            next = c.cdr;
        }
        self.pool.pop();
        Ok(())
    }

    fn optimize_anchor(&mut self, node: NodeId, opt: usize, mm: MinMaxLen) -> Result<(), i32> {
        let anchor_type = self.c.tuner.env.tree[node].anchor().anchor_type;
        match anchor_type {
            ANCR_BEGIN_BUF | ANCR_BEGIN_POSITION | ANCR_BEGIN_LINE | ANCR_END_BUF
            | ANCR_SEMI_END_BUF | ANCR_END_LINE | ANCR_PREC_READ_NOT | ANCR_LOOK_BEHIND => {
                self.pool.get_mut(opt).anc.add(anchor_type);
            }
            ANCR_PREC_READ => {
                let body = self.c.body(node)?;
                let xo = self.pool.push();
                self.optimize_nodes(body, xo, mm)?;
                let (opt_node, xo_node) = self.pool.pair_mut(opt, xo);
                if xo_node.sb.len > 0 {
                    opt_node.spr = xo_node.sb;
                } else if xo_node.sm.len > 0 {
                    opt_node.spr = xo_node.sm;
                }
                opt_node.spr.reach_end = false;

                if xo_node.map.value > 0 {
                    opt_node.map = xo_node.map;
                }
                self.pool.pop();
            }
            _ => {}
        }
        Ok(())
    }

    fn optimize_quant(&mut self, node: NodeId, opt: usize, mm: MinMaxLen) -> Result<(), i32> {
        let q = self.c.tuner.env.tree[node].quant();
        let (lower, upper, greedy) = (q.lower, q.upper, q.greedy);

        // Issue #175, ex. /\g<1>{0}(?<=|())/: empty and unused nodes in look-behind are
        // removed in tune_look_behind(), so the body is not looked at.
        if upper == 0 {
            self.pool.get_mut(opt).reset(mm);
            return Ok(());
        }

        let body = self.c.body(node)?;
        // When lower == 0, only `len.max` is needed of what may not be there.
        let fast_max = if lower == 0 {
            self.opt_max_byte_len(body)
        } else {
            None
        };
        let len = match fast_max {
            Some(max) => MinMaxLen { min: 0, max },
            None => {
                self.optimize_nodes(body, opt, mm)?;
                self.pool.get(opt).len
            }
        };

        let enc = self.c.tuner.reg.enc;
        let opt_node = self.pool.get_mut(opt);
        if lower > 0 {
            if lower > 1 && opt_node.sb.len > 0 && opt_node.sb.reach_end {
                opt_node.repeat_exact(lower, enc);
            }
            if lower != upper {
                opt_node.sb.reach_end = false;
                opt_node.sm.reach_end = false;
            }
            if lower > 1 {
                opt_node.sm.reach_end = false;
            }
        } else {
            opt_node.reset(mm);
        }

        let max = if upper == INFINITE_REPEAT {
            let n = &self.c.tuner.env.tree[body];
            if mm.max == 0
                && greedy
                && matches!(&n.kind, NodeKind::Ctype(c) if c.ctype == CTYPE_ANYCHAR)
            {
                opt_node.anc.add(if n.has_status(ND_ST_MULTILINE) {
                    ANCR_ANYCHAR_INF_ML
                } else {
                    ANCR_ANYCHAR_INF
                });
            }
            if len.max > 0 {
                INFINITE_LEN
            } else {
                0
            }
        } else {
            distance_multiply(len.max, upper)
        };

        let min = distance_multiply(len.min, lower);
        opt_node.len = MinMaxLen { min, max };
        Ok(())
    }

    fn optimize_bag(&mut self, node: NodeId, opt: usize, mm: MinMaxLen) -> Result<(), i32> {
        let body = self.c.body(node)?;
        match self.c.tuner.env.tree[node].bag().bag {
            BagType::StopBacktrack | BagType::Option { .. } => self.optimize_nodes(body, opt, mm),
            BagType::Memory { regnum, .. } => {
                let b = self.c.tuner.env.tree[node].bag_mut();
                b.opt_count = b.opt_count.saturating_add(1);
                if b.opt_count > MAX_ND_OPT_INFO_REF_COUNT {
                    let opt_node = self.pool.get_mut(opt);
                    opt_node.reset(mm);
                    let n = &self.c.tuner.env.tree[node];
                    opt_node.len = MinMaxLen {
                        min: if n.has_status(ND_ST_FIXED_MIN) {
                            n.bag().min_len
                        } else {
                            0
                        },
                        max: if n.has_status(ND_ST_FIXED_MAX) {
                            n.bag().max_len
                        } else {
                            INFINITE_LEN
                        },
                    };
                    return Ok(());
                }
                self.optimize_nodes(body, opt, mm)?;
                let opt_node = self.pool.get_mut(opt);
                if opt_node.anc.is_set(ANCR_ANYCHAR_INF_MASK)
                    && mem_status_at0(self.c.tuner.env.backrefed_mem, regnum)
                {
                    opt_node.anc.remove(ANCR_ANYCHAR_INF_MASK);
                }
                Ok(())
            }
            BagType::IfElse { then, els } => {
                self.pool.get_mut(opt).reset(mm);
                // nothing is known without an Else, not even that it can take something
                let Some(els) = els else {
                    self.c.re.lacks_else = true;
                    return Ok(());
                };
                let mut pos = mm;
                let xo = self.pool.push();
                self.optimize_nodes(body, xo, pos)?;
                let enc = self.c.tuner.reg.enc;
                {
                    let (opt_node, xo_node) = self.pool.pair_mut(opt, xo);
                    pos.add(&xo_node.len);
                    concat_left_node_opt_info(enc, opt_node, xo_node);
                }
                if let Some(then) = then {
                    self.optimize_nodes(then, xo, pos)?;
                    let (opt_node, xo_node) = self.pool.pair_mut(opt, xo);
                    concat_left_node_opt_info(enc, opt_node, xo_node);
                }
                self.optimize_nodes(els, xo, mm)?;
                {
                    let (opt_node, xo_node) = self.pool.pair_mut(opt, xo);
                    alt_merge_node_opt_info(opt_node, xo_node, enc);
                }
                self.pool.pop();
                Ok(())
            }
        }
    }
}

impl Compiler<'_, '_> {
    #[inline(never)]
    fn optimize_tree(&mut self, root: NodeId) -> Result<OptNode, i32> {
        let mut ctx = Optimizer {
            c: self,
            pool: OptPool::new(),
        };
        let opt_idx = ctx.pool.push();
        ctx.optimize_nodes(root, opt_idx, MinMaxLen::default())?;
        Ok(*ctx.pool.get(opt_idx))
    }

    fn set_optimize_exact(&mut self, e: &OptStr) {
        let len = usize::from(e.len);
        if len == 0 {
            return;
        }
        let enc = self.tuner.reg.enc;
        let s = &e.s[..len];
        self.re.exact = Exact { len: e.len, s: e.s };

        let allow_reverse = enc.is_allowed_reverse_match(s, 0, s.len());

        if len >= 2 || allow_reverse {
            self.re.optimize = if allow_reverse {
                self.re.exact_pair = rarest_two(s);
                OptimizeType::StrFast
            } else {
                OptimizeType::StrFastStepForward
            };
        } else {
            self.re.optimize = OptimizeType::Str;
        }

        self.re.dist_min = e.mm.min;
        self.re.dist_max = e.mm.max;

        if self.re.dist_min != INFINITE_LEN {
            self.re.threshold_len = self.re.dist_min.wrapping_add(len as OnigLen) as i32;
        }
    }

    fn set_optimize_map(&mut self, m: &OptMap) {
        self.re.map_set = m.map;
        self.re.optimize = OptimizeType::Map;
        self.re.dist_min = m.mm.min;
        self.re.dist_max = m.mm.max;

        if self.re.dist_min != INFINITE_LEN {
            let min = self.tuner.reg.enc.min_enc_len() as OnigLen;
            self.re.threshold_len = self.re.dist_min.wrapping_add(min) as i32;
        }
    }

    fn set_sub_anchor(&mut self, anc: OptAnc) {
        self.re.sub_anchor |= anc.left & ANCR_BEGIN_LINE;
        self.re.sub_anchor |= anc.right & ANCR_END_LINE;
    }

    /// `set_optimize_info_from_tree`.
    pub(super) fn set_optimize_info_from_tree(&mut self, root: NodeId) -> Result<(), i32> {
        let mut opt = match &self.tuner.env.tree[root].kind {
            NodeKind::String(_) | NodeKind::CClass(_) => {
                let mut opt = OptNode::default();
                optimize_string_or_cclass(
                    &self.tuner.env.tree[root].kind,
                    self.tuner.reg.enc,
                    &mut opt,
                );
                opt
            }
            NodeKind::Ctype(c) => {
                let mut opt = OptNode::default();
                optimize_ctype_into(c, self.tuner.reg.enc, &mut opt);
                opt
            }
            _ => self.optimize_tree(root)?,
        };

        self.re.anchor = opt.anc.left
            & (ANCR_BEGIN_BUF
                | ANCR_BEGIN_POSITION
                | ANCR_ANYCHAR_INF
                | ANCR_ANYCHAR_INF_ML
                | ANCR_LOOK_BEHIND);

        if opt.anc.left & (ANCR_LOOK_BEHIND | ANCR_PREC_READ_NOT) != 0 {
            self.re.anchor &= !ANCR_ANYCHAR_INF_ML;
        }

        self.re.anchor |= opt.anc.right & (ANCR_END_BUF | ANCR_SEMI_END_BUF | ANCR_PREC_READ_NOT);

        if self.re.anchor & (ANCR_END_BUF | ANCR_SEMI_END_BUF) != 0 {
            self.re.anc_dist_min = opt.len.min;
            self.re.anc_dist_max = opt.len.max;
        }

        if opt.sb.len > 0 || opt.sm.len > 0 {
            let sm = opt.sm;
            select_opt_exact(&mut opt.sb, &sm);
            if opt.map.value > 0 && comp_opt_exact_or_map(&opt.sb, &opt.map) > 0 {
                self.set_optimize_map(&opt.map);
                self.set_sub_anchor(opt.map.anc);
            } else {
                self.set_optimize_exact(&opt.sb);
                self.set_sub_anchor(opt.sb.anc);
            }
        } else if opt.map.value > 0 {
            self.set_optimize_map(&opt.map);
            self.set_sub_anchor(opt.map.anc);
        } else {
            self.re.sub_anchor |= opt.anc.left & ANCR_BEGIN_LINE;
            if opt.len.max == 0 {
                self.re.sub_anchor |= opt.anc.right & ANCR_END_LINE;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::rarest_two;

    #[test]
    fn rarest_two_takes_different_bytes_if_there_are_any() {
        for (s, want) in [
            (&b"x"[..], (0, 0)),
            (b"xx", (0, 1)),
            (b"xxname", (1, 4)),
            (b"hhxx", (0, 2)),
            (b"xxxxxxxxxxxxy", (1, 12)),
        ] {
            let (a, b) = rarest_two(s);
            assert!(a <= b && usize::from(b) < s.len());
            assert_eq!(
                s[usize::from(a)] != s[usize::from(b)],
                s.iter().any(|c| *c != s[0]),
                "{s:?}"
            );
            assert_eq!(
                (s[usize::from(a)], s[usize::from(b)]),
                (s[want.0], s[want.1])
            );
        }
    }
}
