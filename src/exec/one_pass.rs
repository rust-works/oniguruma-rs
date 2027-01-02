//! The light matcher: attempts at most programs, with less to keep than `match_at` has.
//!
//! This is not C's algorithm. C pushes all it could come back to, and after a failure comes back to
//! all of it. How much of that is needed depends on the program, which `Program::one_pass` finds
//! out: nothing at all where the next byte always decides, or else a list of `Back` entries, of
//! which one stands for all the places of a loop. An attempt that keeps going back remembers what
//! has failed (`Known`).
//!
//! What a caller could tell the difference by are the limits. So an attempt also keeps count of how
//! high C's stack gets and how many backtracks it takes, both rounded up, and is left to `match_at`
//! (`LEFT`) if one of them could come to matter.

use alloc::vec::Vec;
use core::cell::Cell;

use super::vm::{
    ascii_of, ascii_pair, ascii_word, byte, can_be_at_follow, can_go_on, char_before, chars,
    few_enough, find_lazy_ascii_stop, goes_on_here, last_char, last_place_apart, lazy_repeat_scan,
    lazy_run, only_byte, same_bytes, second, skip_ascii, skip_byte, step, step_byte, step_cclass,
    step_cclass_not, step_mb, step_mix, step_other, step_word, string_cmp_ic, Ascii, ASCII_ALL,
    ASCII_NOT_NEWLINE, MAX_NEST_LEVEL,
};
use super::{fill, lengthen, stack::INVALID, RegionRef};
use crate::compile::{
    First, Follow, Lazy, Mode, Next, OnePass, Op, Regex, TextSegmentBoundaryType, MOST_REPEATS,
};
use crate::enc::{onigenc_get_prev_char_head, onigenc_step_back, Encoding};
use crate::types::*;

/// What `attempt` returns if it is one for `match_at`.
pub(super) const LEFT: isize = isize::MIN;
/// The same of `Mode::ALL`, because it goes back often: `Mode::KNOWN` may be better at it.
pub(super) const OFTEN: isize = LEFT + 1;

/// Safety limits and search-start anchor for `exec::one_pass`.
#[derive(Clone, Copy)]
pub(super) struct Bounds {
    /// `retry_limit_in_match`.
    retry_limit_in_match: u64,
    /// `retry_limit_in_search`, or 0 if unlimited.
    retry_limit_in_search: u64,
    /// Where the search started, for `\\G`.
    from: usize,
    /// Effective stack-entry cap (`usize::MAX` when `match_stack_limit == 0`).
    stack_limit: usize,
}

impl Bounds {
    pub(super) fn new(
        first_cap: usize,
        match_stack_limit: u32,
        retry_limit_in_match: u64,
        retry_limit_in_search: u64,
        from: usize,
    ) -> Self {
        // C's initial alloca stack (160) doubles to 320 without checking `match_stack_limit`, and
        // when `cap > limit` C lets one more push through before failing. Flooring `stack_limit` at
        // `first_cap.max(2 * INIT_MATCH_STACK_SIZE) + 1` ensures `one_pass` never hits `-15` where
        // C succeeds, while still capping unbounded stack growth.
        let floor = first_cap.max(2 * INIT_MATCH_STACK_SIZE).saturating_add(1);
        let stack_limit = if match_stack_limit == 0 {
            usize::MAX
        } else {
            (match_stack_limit as usize).max(floor)
        };
        Self {
            retry_limit_in_match,
            retry_limit_in_search,
            from,
            stack_limit,
        }
    }

    /// Whether the retry limits can end a search in a text of `len` bytes. `Mode::NONE` and `Mode::SOME` do
    /// not count what C pushes and what fails as soon as it is popped, so that a loop that goes on to the
    /// end from each start would not come to a limit at all. `Mode::ALL` does, and can do what they can.
    #[inline(always)]
    pub(super) fn has_to_count(&self, len: usize) -> bool {
        let n = len as u64;
        n > self.retry_limit_in_match
            || self.retry_limit_in_search != 0 && n.saturating_mul(n) > self.retry_limit_in_search
    }
}

/// An attempt that goes back more often than this is likely to go on for long (`(a+)+b`), and
/// `Mode::KNOWN` or `match_at` is faster at that. They start the attempt again, so this is also
/// what can be lost.
const MOST_RETURNS: u32 = 50;
/// For a pattern that cannot switch to `Mode::KNOWN`, allow more per-attempt backtracks before
/// handing off to `match_at`, so moderate backtracking stays in `one_pass` with O(1) `counts`.
const MOST_RETURNS_UNMEMOIZABLE: u32 = 512;
/// An attempt that goes back no more often than this on the average is faster than one of `match_at`.
const FEW_RETURNS: u32 = 4;
/// The same for the bytes that lazy loops have gone through at once, from the start of each attempt:
/// if they go on to the end of a long text, that is the square of its length.
const MOST_PASSED: usize = 1 << 16;
const FEW_PASSED: usize = 1 << 10;
/// As many bytes as take the time of a character that is looked at by itself.
const CHARACTER_PASSED: usize = 64;

/// How many choices can be open at one place of the text.
const MOST_WAYS: usize = 4;

/// The `ALT`s that can still match: those from the place of the last one. For one from a place
/// before it, a character has been taken since, so it would fail (`Program::one_pass`).
///
/// Made of whole words of 16 bytes, so that what clears it does not overlap: to read a field that
/// was written in two parts takes as long as a short attempt.
struct Ways {
    /// Where to go on in the program.
    to: [usize; MOST_WAYS],
    /// How many there are, and at which place in the text.
    n: usize,
    s: usize,
    /// How many there were at each mark.
    at_mark: [u16; MOST_REPEATS],
    /// The first so many are from before a count was raised.
    before_count: usize,
    /// Which one, and what it was.
    count: [usize; 2],
}

impl Ways {
    /// False if there is no room.
    #[inline(always)]
    fn push(&mut self, to: usize, s: usize) -> bool {
        if self.s != s {
            self.s = s;
            self.n = 0;
            self.at_mark = [0; MOST_REPEATS];
            self.before_count = 0;
        }
        let Some(way) = self.to.get_mut(self.n) else {
            return false;
        };
        *way = to;
        self.n += 1;
        true
    }

    #[inline(always)]
    fn mark(&mut self, id: usize) {
        self.at_mark[id] = self.n as u16;
    }

    #[inline(always)]
    fn cut(&mut self, id: usize) {
        self.n = usize::from(self.at_mark[id]);
        self.before_count = self.before_count.min(self.n);
    }

    /// Count `id`, which is `n`, is raised at `s`. False if that could not be undone: it can be
    /// for one at a time.
    #[inline(always)]
    fn count(&mut self, id: usize, n: u32, s: usize) -> bool {
        if self.n != 0 && self.s == s {
            if self.before_count != 0 {
                return false;
            }
            self.before_count = self.n;
            self.count = [id, n as usize];
        }
        true
    }
}

/// Maximum subject length supported by 16-byte `Back` entries: leaves headroom for truncated
/// UTF-8 positions (`end + MOST_BYTES`) strictly below `i32::MAX`, so `u32::MAX` (`-1i32`) is
/// reserved exclusively for `INVALID` / `usize::MAX` and sign-extends back in one instruction.
const MAX_BACK_POS: usize = (i32::MAX as usize) - 16;

/// Decodes a `u32` position or stack index stored in `Back`, mapping `u32::MAX` back to
/// `INVALID` (`usize::MAX`) via sign extension.
#[inline(always)]
const fn decode_pos(x: u32) -> usize {
    x as i32 as isize as usize
}

/// What a failure goes back to, or undoes on the way there, for `Mode::ALL`.
///
/// Packed to 16 bytes (power-of-two stride, 4 entries per 64-byte cache line) for subjects up to
/// `MAX_BACK_POS`; larger subjects hand off cleanly to `match_at` (`LEFT`).
/// `(kind, a)` and `(b, c)` sit on aligned 8-byte halves so entries write with aligned stores.
#[derive(Debug, Clone, Copy, Default)]
#[repr(C, align(8))]
struct Back {
    kind: u32,
    a: u32,
    b: u32,
    c: u32,
}

const _: () = assert!(core::mem::size_of::<Back>() == 16);

/// On at `a` from the place `b`.
const ALT: u32 = 0;
/// The loop at `a` has been left behind at each place from `b` to `c`, the starts of characters
/// of one byte.
const RUN: u32 = 1;
/// The same for well-formed characters of any length.
const RUN_CHARS: u32 = 2;
/// On at `a` from the place `c`, and from as many before it as are above this in `kind`, which are
/// those where the same byte is, down to `b`.
const PEEK: u32 = 14;
/// A group, whose number is above this in `kind`, was from `b` to `c`, and starts at `a`.
const START: u32 = 3;
/// A group was from `b` to `c`, and ends.
const END: u32 = 6;
/// A group ends that is called, which sets it for good.
const END_MARK: u32 = 7;
/// A call, which comes back to the operation at `a`. The one that it is in is the entry `b`.
const CALL: u32 = 8;
/// The return from the call that is the entry `b`.
const RETURN: u32 = 9;
/// Repeat `a` had come `b` times.
const COUNT: u32 = 4;

/// From the place `b`, the operation at `a` and all that can come after it have failed once this is
/// reached: `Mode::KNOWN`.
const FAILED: u32 = 5;

/// Mark `a`, set at the place `b`.
const MARK: u32 = 10;
/// The loop of the empty check `a` has gone round from the place `b`.
const EMPTY: u32 = 11;
/// `\K` at the place `b`.
const KEEP: u32 = 12;
/// What a cut has left of an entry.
const VOID: u32 = 13;
/// Collapsed completed recursive group call: restores group `kind >> KIND_BITS` to `[b, c]` on
/// backtrack, ignored by `start_of` and `cut`.
const RESTORE: u32 = 15;

const KIND_BITS: u32 = 8;
const KIND: u32 = (1 << KIND_BITS) - 1;

/// `CutToMark`: voids what can be gone back to since mark `id` was set, and that. Returns where
/// that was. C's stack stays as high as it is.
#[inline]
fn cut(back: &mut [Back], n_back: &mut usize, id: u32) -> Option<usize> {
    let mut is_all = true;
    for k in (0..*n_back).rev() {
        let e = &mut back[k];
        match e.kind {
            ALT | RUN | RUN_CHARS | EMPTY => e.kind = VOID,
            kind if kind & KIND == PEEK => e.kind = VOID,
            MARK if e.a == id => {
                e.kind = VOID;
                let s = e.b as usize;
                if is_all {
                    *n_back = k;
                }
                return Some(s);
            }
            VOID => {}
            // these still have to be undone
            _ => is_all = false,
        }
    }
    None
}

/// If there is a `(?(1)..|..)` at `i`: whether the group is set, and where it goes on.
#[inline(always)]
fn condition(ops: &[Op], i: usize, mem: &[[usize; 2]]) -> Option<(bool, usize)> {
    let [Op::Mark {
        id,
        save_pos: false,
    }, Op::Push { addr }, Op::BackrefCheck { ns }, cut, ..] = ops.get(i..)?
    else {
        return None;
    };
    let no = (i + 1).wrapping_add_signed(*addr as isize);
    for op in [cut, ops.get(no)?] {
        match op {
            Op::CutToMark {
                id: of,
                restore_pos: false,
            } if of == id => {}
            _ => return None,
        }
    }
    let mut is_set = false;
    for &n in ns {
        let [start, end] = mem[n as usize];
        is_set |= start != INVALID && end != INVALID;
    }
    Some((is_set, if is_set { i + 4 } else { no + 1 }))
}

/// The calls that an attempt is in.
struct Calls {
    /// The entry of the last, or `usize::MAX`.
    last: usize,
    depth: u32,
}

/// Where group `num` started that ends now, called or not: `get_mem_start`.
///
/// It need not be the first that starts after the last call: with `\g<0>` it is the pattern that is
/// called, and a group of it can have come more than once since.
#[inline]
fn start_of(back: &[Back], num: u32) -> Option<usize> {
    let mut level = 0;
    let mut k = back.len();
    while let Some(e) = k.checked_sub(1).and_then(|k| back.get(k)) {
        k -= 1;
        if e.kind == RETURN {
            // As many have ended in the call as have started.
            k = k.min(e.b as usize);
        } else if e.kind >> KIND_BITS == num {
            match e.kind & KIND {
                END | END_MARK => level += 1,
                START if level == 0 => return Some(e.a as usize),
                START => level -= 1,
                _ => {}
            }
        }
    }
    None
}

/// For `(?:[^()]|\g<0>)*` at `i`, a loop of `PushIfPeekNext`, `PushSet` and a class: how many
/// characters of `rest` it takes one after another without a way back that could match, neither
/// out of the loop, which only `c` can start, nor to the other branch. C pushes one for each.
#[inline(always)]
fn rounds(ops: &[Op], i: usize, c: u8, rest: &[u8]) -> usize {
    let (Some(Op::PushSet { other: Some(d), .. }), Some(op)) = (ops.get(i + 1), ops.get(i + 2))
    else {
        return 0;
    };
    let (bs, next, is_not) = match op {
        Op::CClass { bs, next } => (bs, next, false),
        Op::CClassNot { bs, next } => (bs, next, true),
        _ => return 0,
    };
    if after(i + 2, *next) != i {
        return 0;
    }
    const NEAR: usize = 8;
    let near = rest.len().min(NEAR);
    let mut n = 0;
    while n < near {
        let b = byte(rest, n);
        if b >= 0x80 || b == c || b == *d || bitset_at(bs, u32::from(b)) == is_not {
            return n;
        }
        n += 1;
    }
    if n < rest.len() {
        let tail = &rest[n..];
        if tail.len() >= 16 {
            n += rounds_far(bs, is_not, c, *d, tail);
        } else {
            while let Some(&b) = rest.get(n) {
                if b >= 0x80 || b == c || b == *d || bitset_at(bs, u32::from(b)) == is_not {
                    break;
                }
                n += 1;
            }
        }
    }
    n
}

#[cold]
#[inline(never)]
pub(super) fn rounds_far(bs: &BitSet, is_not: bool, c: u8, d: u8, rest: &[u8]) -> usize {
    let mut ascii_stop: Ascii = if is_not {
        [bs[0], bs[1], bs[2], bs[3]]
    } else {
        [!bs[0], !bs[1], !bs[2], !bs[3]]
    };
    if c < 0x80 {
        ascii_stop[usize::from(c >> 5)] |= 1 << (c & 0x1f);
    }
    if d < 0x80 {
        ascii_stop[usize::from(d >> 5)] |= 1 << (d & 0x1f);
    }
    if let Some((c1, c2)) = crate::simd::up_to_two_ascii(&ascii_stop) {
        return crate::simd::find_non_ascii_or_bytes(c1, c2, rest).unwrap_or(rest.len());
    }
    let stop: BitSet = [
        ascii_stop[0],
        ascii_stop[1],
        ascii_stop[2],
        ascii_stop[3],
        !0,
        !0,
        !0,
        !0,
    ];
    crate::simd::find(&stop, rest).unwrap_or(rest.len())
}

/// Initial heap entries for `Work::back`, allocated lazily on the first `Mode::ALL` push (256 B).
const FIRST_BACK: usize = 16;
/// How many entries are filled at a time when `back` grows, at least and at most.
/// Chunked filling keeps untouched virtual pages out of RSS, matching `Stack::grow`.
const MIN_BACK_FILL_STEP: usize = 160;
const MAX_BACK_FILL_STEP: usize = 16384;

/// Maximum number of `(op, pos)` bits in `Known::bits` (16M bits = 2 MiB max).
const MOST_KNOWN_BITS: usize = 1 << 24;
/// Maximum number of 1-byte retry-cost entries in `Known::costs` (2 MiB max).
const MOST_KNOWN_COST_BYTES: usize = 1 << 21;
/// Maximum number of referenced fixed prefix groups cached inline for cross-attempt reuse in
/// `Known::per_attempt` mode.
const MAX_CACHED_GROUPS: usize = 4;
/// Minimum actual `per_attempt` retry budget before a proven `c_retries > retry_limit` attempt
/// stops with `ONIGERR_RETRY_LIMIT_IN_MATCH_OVER`. Scales with `16 * str.len()` so linear
/// `Mode::KNOWN` scans over long texts (up to `MOST_KNOWN_BITS`) still finish with the true
/// answer, while capping quadratic changing-group misses to O(N) work.
const PER_ATTEMPT_WORK_BUDGET: u64 = 200_000;
/// A lazy loop that goes on without going round comes to an operation with what has failed once in so
/// many bytes, at the same places from wherever it starts. Else each attempt would go through the text
/// that the one before it has gone through. A power of two.
const LAZY_MARKS: usize = 16;
/// `MIN_BACK` with the `FAILED` entries.
const MOST_BACK_KNOWN: usize = 1024;

/// Encodes `c` as `floor(log2(c)) + 1` (or `0` for `0`), so `decode_cost(encode_cost(c)) <= c`.
#[inline(always)]
fn encode_cost(c: u64) -> u8 {
    if c == 0 {
        0
    } else {
        (64 - c.leading_zeros()) as u8
    }
}

/// Decodes an encoded retry-cost lower bound (`0` or `2^(e - 1)`).
#[inline(always)]
fn decode_cost(e: u8) -> u64 {
    if e == 0 {
        0
    } else {
        1u64 << (e - 1)
    }
}

/// Exact 1-bit-per-`(op, pos)` failed-state set for `Mode::KNOWN`.
///
/// For any memoizable suffix `code[from..]`, recording each failed `(i, s)` guarantees linear
/// `O(|ops| * |str|)` work with zero hash collisions and no simulated C retry/stack accounting.
#[derive(Debug, Clone, Default)]
struct Known {
    /// Bitset of failed `(i - from, s)` pairs for the current search (or current fixed-group text
    /// when `per_attempt` is true).
    bits: Vec<u64>,
    /// Per-state 1-byte power-of-two lower bound on C's backtracks inside `(i, s)`, populated when
    /// `track_costs` is true (`per_attempt` mode).
    costs: Vec<u8>,
    /// Operations before this index are not memoized.
    from: usize,
    /// Number of operations in `from..code.len()`.
    span: usize,
    /// The words of `bits` that may be non-zero: `used.0..used.1`.
    used: (usize, usize),
    /// The entries of `costs` that may be non-zero: `cost_used.0..cost_used.1`.
    cost_used: (usize, usize),
    /// Base state index (`start * span`) mapped to `costs[0]` for the current `per_attempt`
    /// generation, so the 2 MiB cost window tracks costs even on long texts past `2M / span`.
    cost_base: usize,
    /// Maximum position `s` covered by `bits` (`str.len() + max_enc_len - 1`, covering
    /// `s > str.len()` after a truncated UTF-8 character). Positions beyond `max_s` are ignored
    /// as defense-in-depth against stale words in `bits`.
    max_s: usize,
    /// True when `code[from..]` reads a capture group fixed before `from`.
    per_attempt: bool,
    /// Bitmask of 1-based fixed group numbers (`1..=64`, bit `g - 1`) read in `code[from..]`.
    ref_groups: u64,
    /// Whether `last_groups` holds the spans from the attempt that populated `bits`.
    has_groups: bool,
    /// Captured `[beg, end]` spans (in the current search's `str`) for each group in `ref_groups`
    /// (in ascending bit order) from the attempt that populated `bits`.
    last_groups: [[usize; 2]; MAX_CACHED_GROUPS],
}

impl Known {
    /// Before the first attempt of a search. `Ok(false)` if the program or the text is not one for
    /// this; `Err(ONIGERR_MEMORY)` if there is no memory for it.
    #[cold]
    #[inline(never)]
    fn start(&mut self, reg: &Regex, str: &[u8], back: &mut Vec<Back>) -> Result<bool, i32> {
        let Some((from, per_attempt)) = reg.known_from() else {
            return Ok(false);
        };
        let span = reg.code().len().saturating_sub(from);
        if span == 0 {
            return Ok(false);
        }
        let max_s = str.len().saturating_add(reg.enc.max_enc_len() - 1);
        let Some(bits) = max_s.checked_add(1).and_then(|n| n.checked_mul(span)) else {
            return Ok(false);
        };
        if bits > MOST_KNOWN_BITS {
            return Ok(false);
        }
        let words = bits.div_ceil(64);
        if self.bits.len() < words && !lengthen(&mut self.bits, words) {
            return Err(ONIGERR_MEMORY);
        }
        let cost_len = bits.min(MOST_KNOWN_COST_BYTES);
        if per_attempt && self.costs.len() < cost_len && !lengthen(&mut self.costs, cost_len) {
            return Err(ONIGERR_MEMORY);
        }
        if back.len() < MOST_BACK_KNOWN && !lengthen(back, MOST_BACK_KNOWN) {
            return Err(ONIGERR_MEMORY);
        }
        self.forget();
        if !per_attempt {
            self.used = (0, words);
        }
        let mut ref_groups = 0u64;
        if per_attempt {
            for op in &reg.code()[from..] {
                match op {
                    Op::Backref1 => ref_groups |= 1,
                    Op::Backref2 => ref_groups |= 1 << 1,
                    Op::BackrefN { n } | Op::BackrefNIc { n } => {
                        if let Some(b) = (*n as usize).checked_sub(1).filter(|&b| b < 64) {
                            ref_groups |= 1u64 << b;
                        }
                    }
                    Op::BackrefCheck { ns } => {
                        for &n in ns.iter() {
                            if let Some(b) = (n as usize).checked_sub(1).filter(|&b| b < 64) {
                                ref_groups |= 1u64 << b;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        self.from = from;
        self.span = span;
        self.max_s = max_s;
        self.per_attempt = per_attempt;
        self.ref_groups = ref_groups;
        self.has_groups = false;
        Ok(true)
    }

    /// Clears only the words of `bits` (and `costs`) that were written since the last clear.
    #[inline(always)]
    fn forget(&mut self) {
        let (from, to) = core::mem::replace(&mut self.used, (usize::MAX, 0));
        if let Some(words) = self.bits.get_mut(from..to) {
            words.fill(0);
        }
        let (cfrom, cto) = core::mem::replace(&mut self.cost_used, (usize::MAX, 0));
        if let Some(costs) = self.costs.get_mut(cfrom..cto) {
            costs.fill(0);
        }
        self.cost_base = 0;
    }

    /// Whether every fixed prefix group read by `code[from..]` has the exact same captured bytes
    /// (or unset state) as the attempt that populated `bits`.
    #[inline]
    fn same_groups(&self, str: &[u8], mem: &[[usize; 2]]) -> bool {
        if !self.has_groups || self.ref_groups.count_ones() as usize > MAX_CACHED_GROUPS {
            return false;
        }
        let end = str.len();
        let mut mask = self.ref_groups;
        let mut slot = 0;
        while mask != 0 {
            let bit = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let [b1, e1] = self.last_groups[slot];
            let [b2, e2] = mem[bit + 1];
            slot += 1;
            if b1 == INVALID || e1 == INVALID {
                if b2 != INVALID && e2 != INVALID {
                    return false;
                }
            } else {
                if b2 == INVALID || e2 == INVALID || e1 > end || e2 > end || e1 < b1 || e2 < b2 {
                    return false;
                }
                if str[b1..e1] != str[b2..e2] {
                    return false;
                }
            }
        }
        true
    }

    /// Saves the current spans of every fixed prefix group read by `code[from..]`.
    #[inline]
    fn save_groups(&mut self, str: &[u8], mem: &[[usize; 2]]) {
        if self.ref_groups.count_ones() as usize > MAX_CACHED_GROUPS {
            self.has_groups = false;
            return;
        }
        let end = str.len();
        let mut mask = self.ref_groups;
        let mut slot = 0;
        while mask != 0 {
            let bit = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let span = mem[bit + 1];
            if span[0] != INVALID && span[1] != INVALID && (span[1] > end || span[1] < span[0]) {
                self.has_groups = false;
                return;
            }
            self.last_groups[slot] = span;
            slot += 1;
        }
        self.has_groups = true;
    }

    #[inline(always)]
    fn is_failed(&self, i: usize, s: usize) -> bool {
        if s > self.max_s {
            return false;
        }
        let idx = s * self.span + (i - self.from);
        self.bits
            .get(idx >> 6)
            .is_some_and(|&w| (w >> (idx & 63)) & 1 != 0)
    }

    #[inline(always)]
    fn failed_cost(&self, i: usize, s: usize) -> u64 {
        if s > self.max_s {
            return 0;
        }
        let idx = s * self.span + (i - self.from);
        let Some(cidx) = idx.checked_sub(self.cost_base) else {
            return 0;
        };
        self.costs.get(cidx).map_or(0, |&e| decode_cost(e))
    }

    #[inline(always)]
    fn mark_failed(&mut self, i: usize, s: usize) {
        if s > self.max_s {
            return;
        }
        let idx = s * self.span + (i - self.from);
        if let Some(w) = self.bits.get_mut(idx >> 6) {
            *w |= 1u64 << (idx & 63);
        }
    }

    #[inline(always)]
    fn mark_failed_cost(&mut self, i: usize, s: usize, cost: u64) {
        if s > self.max_s {
            return;
        }
        let idx = s * self.span + (i - self.from);
        let word = idx >> 6;
        if let Some(w) = self.bits.get_mut(word) {
            *w |= 1u64 << (idx & 63);
            self.used = (self.used.0.min(word), self.used.1.max(word + 1));
        }
        if let Some(cidx) = idx.checked_sub(self.cost_base) {
            if let Some(c) = self.costs.get_mut(cidx) {
                let enc = encode_cost(cost);
                if enc > *c {
                    *c = enc;
                    self.cost_used = (self.cost_used.0.min(cidx), self.cost_used.1.max(cidx + 1));
                }
            }
        }
    }
}

/// Number of `Back` entries kept inline in `Work` in `Mode::ALL` before spilling to `Work::back`.
const INLINE_BACK: usize = 16;

/// Makes room for `n_back` in `work_back`, enforcing `limit` and the `i32::MAX` index cap for
/// 16-byte `Back` entries. Copies `inline_prefix` on the initial spill from `Work::inline_back`.
#[cold]
#[inline(never)]
fn grow_back_from<'a>(
    work_back: &'a mut Vec<Back>,
    inline_prefix: &[Back],
    n_back: usize,
    limit: usize,
) -> Result<&'a mut [Back], isize> {
    if n_back >= limit {
        return Err(ONIGERR_MATCH_STACK_LIMIT_OVER as isize);
    }
    if n_back >= i32::MAX as usize {
        return Err(LEFT);
    }
    let was_empty = work_back.is_empty();
    let add = if was_empty {
        FIRST_BACK
    } else {
        work_back
            .len()
            .clamp(MIN_BACK_FILL_STEP, MAX_BACK_FILL_STEP)
    };
    let new_len = work_back
        .len()
        .saturating_add(add)
        .max(n_back + 1)
        .min(limit)
        .min(i32::MAX as usize);
    if work_back.try_reserve(new_len - work_back.len()).is_err() {
        // Initial allocation failure falls back to `match_at` (which uses stack space).
        return Err(if was_empty {
            LEFT
        } else {
            ONIGERR_MEMORY as isize
        });
    }
    work_back.resize(new_len, Back::default());
    if was_empty && !inline_prefix.is_empty() {
        work_back[..inline_prefix.len()].copy_from_slice(inline_prefix);
    }
    Ok(&mut work_back[..])
}

#[inline]
fn after(i: usize, next: Next) -> usize {
    i.wrapping_add_signed(next.steps())
}

/// The attempts of one search.
pub(super) struct Light<'a> {
    reg: &'a Regex,
    str: &'a [u8],
    /// The groups are left here, as positions.
    mem: &'a mut [[usize; 2]],
    work: &'a mut Work,
    bounds: Bounds,
    /// For `ONIG_OPTION_FIND_LONGEST`, the longest match and where it is. The attempts fail then.
    pub(super) best: (isize, usize),
    /// Where the match starts as of `\K`, after an attempt of `Mode::ALL` that has matched.
    pub(super) keep: usize,
    /// `OnePass::most`, if it is known and no attempt comes near to a limit, or -1.
    most: isize,
    /// What lazy loops have gone through at once in `Mode::ALL`, less `FEW_PASSED` for each attempt.
    passed: usize,
    /// Actual backtracks accumulated across attempts in this search (for `retry_limit_in_search`).
    search_retries: u64,
    /// Actual `ALT` backtracks accumulated across `Mode::KNOWN` `per_attempt` attempts in this
    /// search, used to cap quadratic work on changing fixed-group captures.
    per_attempt_work: u64,
    /// Whether an attempt hit `OFTEN` and could not switch to `Mode::KNOWN`.
    pub(super) left_often: bool,
    /// `OnePass::all_groups_set`: skip clearing `mem[1..]` before each `Mode::NONE` attempt.
    all_groups_set: bool,
}

/// The places after that of an attempt, for one that fails to go on with. Where many fail soon, that
/// is quicker than to look for each from outside.
pub(super) struct More<'a> {
    /// Where the last attempt was.
    pub(super) at: Cell<usize>,
    /// The next place is tried if it is before this,
    pub(super) until: Cell<usize>,
    /// or before this and the optimization, which is `OptimizeType::Map`, would find it from there,
    pub(super) until_by_map: usize,
    /// and is one of these.
    pub(super) starts: Option<&'a First<'a>>,
}

/// The buffers of `Mode::ALL` and `Mode::KNOWN`. What they hold does not matter to a search.
#[derive(Debug, Clone, Default)]
pub(crate) struct Work {
    back: Vec<Back>,
    known: Known,
    /// Snapshot of `mem[1..=num_mem]` for the longest match found so far under
    /// `ONIG_OPTION_FIND_LONGEST`.
    best_mem: Vec<[usize; 2]>,
    inline_back: [Back; INLINE_BACK],
}

impl Work {
    /// The captured groups of the longest match, for `ONIG_OPTION_FIND_LONGEST`.
    #[inline(always)]
    pub(super) fn best_mem(&self, n: usize) -> &[[usize; 2]] {
        &self.best_mem[..n]
    }
}

/// `match_at`, up to the end of `str`. If there is `More`, one that fails goes on by itself.
pub(super) type Attempt = fn(&mut Light<'_>, usize, Option<&More<'_>>) -> isize;

impl<'a> Light<'a> {
    #[inline]
    pub(super) fn new(
        reg: &'a Regex,
        str: &'a [u8],
        mem: &'a mut [[usize; 2]],
        work: &'a mut Work,
        bounds: Bounds,
    ) -> Self {
        Light {
            reg,
            str,
            mem,
            work,
            bounds,
            best: (ONIG_MISMATCH as isize, 0),
            most: -1,
            passed: 0,
            search_retries: 0,
            per_attempt_work: 0,
            keep: INVALID,
            left_often: false,
            all_groups_set: false,
        }
    }

    pub(super) fn subject(&self) -> (&'a Regex, &'a [u8]) {
        (self.reg, self.str)
    }

    /// How to make the attempts of a search.
    #[inline(always)]
    pub(super) fn attempt(&mut self, way: OnePass) -> Attempt {
        self.all_groups_set = way.all_groups_set();
        match (self.reg.enc, way.mode()) {
            (Encoding::Utf8, Mode::NONE) => run::<true, { Mode::NONE }, false, false, false>,
            (Encoding::Utf8, Mode::SOME) => run::<true, { Mode::SOME }, false, false, false>,
            (Encoding::Ascii, Mode::NONE) => run::<false, { Mode::NONE }, false, false, false>,
            (Encoding::Ascii, Mode::SOME) => run::<false, { Mode::SOME }, false, false, false>,
            _ => self.attempt_with_all(way),
        }
    }

    /// The same for attempts that go on by themselves, after one of `attempt`. It is another
    /// function, as a single attempt takes longer in one that does.
    #[inline(never)]
    pub(super) fn attempt_more(&self, way: OnePass) -> Option<Attempt> {
        if self.reg.options & ONIG_OPTION_FIND_LONGEST != 0 || self.reg.enc != Encoding::Utf8 {
            return None;
        }
        Some(match way.mode() {
            Mode::NONE => run::<true, { Mode::NONE }, true, false, false>,
            // which gains nothing
            Mode::SOME => return None,
            _ if self.str.len() > MAX_BACK_POS || u32::try_from(self.reg.ops.len()).is_err() => {
                return None;
            }
            _ if way.is_nested() => run::<true, { Mode::ALL }, true, true, false>,
            _ => run::<true, { Mode::ALL }, true, false, false>,
        })
    }

    /// The same for `Mode::ALL`, and makes room for `best_mem` under `ONIG_OPTION_FIND_LONGEST`.
    #[inline(never)]
    fn attempt_with_all(&mut self, way: OnePass) -> Attempt {
        if self.str.len() > MAX_BACK_POS || u32::try_from(self.reg.ops.len()).is_err() {
            return |_, _, _| LEFT;
        }
        let enc = self.reg.enc;
        if self.reg.options & ONIG_OPTION_FIND_LONGEST != 0 {
            let n = self.reg.num_mem as usize + 1;
            if n > 1 && self.work.best_mem.len() < n && !lengthen(&mut self.work.best_mem, n) {
                return |_, _, _| LEFT;
            }
            if way.most() != 0 {
                self.most = isize::from(way.most());
            }
            match (enc, way.is_nested()) {
                (Encoding::Utf8, false) => longest::<true, { Mode::ALL }, false, false>,
                (Encoding::Utf8, true) => longest::<true, { Mode::ALL }, true, false>,
                (_, false) => longest::<false, { Mode::ALL }, false, false>,
                (_, true) => longest::<false, { Mode::ALL }, true, false>,
            }
        } else {
            match (enc, way.is_nested()) {
                (Encoding::Utf8, false) => run::<true, { Mode::ALL }, false, false, false>,
                (Encoding::Utf8, true) => run::<true, { Mode::ALL }, false, true, false>,
                (_, false) => run::<false, { Mode::ALL }, false, false, false>,
                (_, true) => run::<false, { Mode::ALL }, false, true, false>,
            }
        }
    }

    /// After `OFTEN`: the attempt at `start` once more, with what has failed remembered, and how to
    /// make those after it.
    #[cold]
    #[inline(never)]
    pub(super) fn remember(&mut self, start: usize) -> (isize, Attempt) {
        let is_longest = self.reg.options & ONIG_OPTION_FIND_LONGEST != 0;
        let Work { back, known, .. } = &mut *self.work;
        let started = known.start(self.reg, self.str, back);
        let attempt = match (self.reg.enc, is_longest, known.per_attempt) {
            (Encoding::Utf8, false, false) => run::<true, { Mode::KNOWN }, false, false, false>,
            (Encoding::Ascii, false, false) => run::<false, { Mode::KNOWN }, false, false, false>,
            (Encoding::Utf8, true, false) => longest::<true, { Mode::KNOWN }, false, false>,
            (Encoding::Ascii, true, false) => longest::<false, { Mode::KNOWN }, false, false>,
            (Encoding::Utf8, false, true) => run::<true, { Mode::KNOWN }, false, false, true>,
            (Encoding::Ascii, false, true) => run::<false, { Mode::KNOWN }, false, false, true>,
            (Encoding::Utf8, true, true) => longest::<true, { Mode::KNOWN }, false, true>,
            (Encoding::Ascii, true, true) => longest::<false, { Mode::KNOWN }, false, true>,
        };
        match started {
            Ok(true) => (attempt(self, start, None), attempt),
            Ok(false) => {
                self.left_often = true;
                (LEFT, attempt)
            }
            Err(code) => (code as isize, attempt),
        }
    }
}

/// An attempt of `Mode::ALL` or `Mode::KNOWN` for `ONIG_OPTION_FIND_LONGEST`.
fn longest<const UTF8: bool, const MODE: u8, const NEST: bool, const PER_ATTEMPT: bool>(
    light: &mut Light<'_>,
    start: usize,
    _: Option<&More<'_>>,
) -> isize {
    let r = run::<UTF8, MODE, false, NEST, PER_ATTEMPT>(light, start, None);
    if r < 0 {
        return r;
    }
    if r > light.best.0 {
        light.best = (r, start);
        if r == light.most {
            // C goes on, and finds no longer one
            return r;
        }
    }
    ONIG_MISMATCH as isize
}

/// `MODE`: `OnePass::mode`. The less there is to come back to, the less there is to set up.
/// `NEST`: `OnePass::is_nested`. What is only for that makes each operation of all others slower.
/// `PER_ATTEMPT`: for `Mode::KNOWN`, whether `Known::per_attempt` is true (fixed-group backrefs).
#[inline(never)]
fn run<
    const UTF8: bool,
    const MODE: u8,
    const MORE: bool,
    const NEST: bool,
    const PER_ATTEMPT: bool,
>(
    light: &mut Light<'_>,
    mut start: usize,
    more: Option<&More<'_>>,
) -> isize {
    let Light {
        reg,
        str,
        ref mut mem,
        ref mut work,
        ref bounds,
        best,
        ..
    } = *light;
    let mem = &mut mem[..];
    let Work {
        inline_back,
        back: work_back,
        known,
        best_mem,
    } = &mut **work;
    let enc = if UTF8 {
        Encoding::Utf8
    } else {
        Encoding::Ascii
    };
    let end = str.len();
    let ops = &reg.ops[..];
    // `Return` adds a `COUNT` for each loop counted in the call, which C has no entry for. There is at
    // most one for each `COUNT` that C does have an entry for, so twice the limit is never stricter
    // than C, and still a limit.
    let stack_limit = if NEST && !reg.repeat_range.is_empty() {
        bounds.stack_limit.saturating_mul(2)
    } else {
        bounds.stack_limit
    };
    debug_assert!(MODE < Mode::ALL || (end <= MAX_BACK_POS && u32::try_from(ops.len()).is_ok()));
    let inline_cap = if MODE == Mode::ALL {
        INLINE_BACK.min(stack_limit)
    } else {
        0
    };
    let mut on_heap = MODE != Mode::ALL || !work_back.is_empty();
    if MODE == Mode::ALL && on_heap {
        let cap = stack_limit.min(i32::MAX as usize);
        if work_back.len() > cap {
            work_back.truncate(cap);
        }
    }
    let clear_mem = mem.len() > 1 && (MODE != Mode::NONE || !light.all_groups_set);
    let mut returns = 0u32;
    'places: loop {
        // of all attempts, less so many for each: where all of them go back it adds up as well
        returns = returns.saturating_sub(FEW_RETURNS);
        if MODE == Mode::ALL && light.passed != 0 {
            // the same for the ways through long loops, which are no returns
            if light.passed > MOST_PASSED {
                light.passed = 0;
                // else `match_at` would go the same ways
                if reg.known_from().is_some() {
                    return OFTEN;
                }
            }
            light.passed = light.passed.saturating_sub(FEW_PASSED);
        }
        if clear_mem {
            fill(&mut mem[1..], [INVALID; 2]);
        }

        let (retry_limit, search_limited) =
            if MODE >= Mode::SOME && bounds.retry_limit_in_search != 0 {
                let rem = bounds
                    .retry_limit_in_search
                    .saturating_sub(light.search_retries);
                if rem < bounds.retry_limit_in_match {
                    (rem, true)
                } else {
                    (bounds.retry_limit_in_match, false)
                }
            } else {
                (bounds.retry_limit_in_match, false)
            };
        let retry_err = || -> isize {
            if search_limited {
                ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER as isize
            } else {
                ONIGERR_RETRY_LIMIT_IN_MATCH_OVER as isize
            }
        };
        let mut s = start;
        let mut i = 0;
        let mut others = 0u64;
        let mut ways = Ways {
            to: [0; MOST_WAYS],
            n: 0,
            s: 0,
            at_mark: [0; MOST_REPEATS],
            before_count: 0,
            count: [0; 2],
        };
        let mut marks = [0; MOST_REPEATS];
        let mut counts = [0u32; MOST_REPEATS];
        let mut n_back = 0;
        let mut n_failed = 0usize;
        let mut longest = ONIG_MISMATCH as isize;
        let mut keep = start;
        let mut calls = Calls {
            last: usize::MAX,
            depth: 0,
        };
        // for `KNOWN`: the operation before, how often what is before `known.from` was gone back to
        // (or led to what is known to fail), whether `per_attempt` groups have been synced, and
        // the strict lower bound on C's retries in this `per_attempt` attempt.
        let mut before = 0;
        let mut prefix_returns = 0u64;
        let mut groups_synced = !PER_ATTEMPT;
        let mut c_retries = 0u64;

        macro_rules! other_way {
            ($to:expr) => {
                if MODE >= Mode::ALL {
                    back!(ALT, ($to) as u32, s as u32, 0, 1);
                } else if MODE == Mode::SOME && !ways.push($to, s) {
                    return LEFT;
                }
            };
        }
        macro_rules! back_slice {
            () => {
                if MODE == Mode::ALL && !on_heap {
                    &mut inline_back[..inline_cap]
                } else {
                    &mut work_back[..]
                }
            };
        }
        macro_rules! back {
            ($kind:expr, $a:expr, $b:expr, $c:expr, $_n:expr) => {{
                if MODE == Mode::ALL {
                    let slot = if !on_heap && n_back < inline_cap {
                        &mut inline_back[n_back]
                    } else if on_heap && n_back < work_back.len() {
                        &mut work_back[n_back]
                    } else {
                        let prefix = if on_heap { &[] } else { &inline_back[..n_back] };
                        match grow_back_from(work_back, prefix, n_back, stack_limit) {
                            Ok(slice) => {
                                on_heap = true;
                                &mut slice[n_back]
                            }
                            Err(code) => return code,
                        }
                    };
                    *slot = Back {
                        kind: $kind,
                        a: $a,
                        b: $b,
                        c: $c,
                    };
                } else {
                    if MODE == Mode::KNOWN
                        && $kind != FAILED
                        && n_back - n_failed >= bounds.stack_limit
                    {
                        return ONIGERR_MATCH_STACK_LIMIT_OVER as isize;
                    }
                    let slot = match work_back.get_mut(n_back) {
                        Some(slot) => slot,
                        None => match grow_back_from(work_back, &[], n_back, usize::MAX) {
                            Ok(slice) => &mut slice[n_back],
                            Err(code) => return code,
                        },
                    };
                    *slot = Back {
                        kind: $kind,
                        a: $a,
                        b: $b,
                        c: $c,
                    };
                    if MODE == Mode::KNOWN && $kind == FAILED {
                        n_failed += 1;
                    }
                }
                n_back += 1;
            }};
        }
        // After a loop at `i`, which goes on at `$exit` from each of the `$n` places from `$lo` on.
        macro_rules! back_run {
            ($lo:expr, $e:expr, $n:expr, $clean:expr, $each:expr, $exit:expr) => {{
                let (lo, e, n): (usize, usize, usize) = ($lo, $e, $n);
                if MODE >= Mode::ALL && n != 0 {
                    if n == 1 {
                        back!(ALT, ($exit) as u32, lo as u32, 0, $each);
                    } else if n == e - lo {
                        back!(RUN, i as u32, lo as u32, (e - 1) as u32, n * $each);
                    } else if $clean {
                        back!(
                            RUN_CHARS,
                            i as u32,
                            lo as u32,
                            char_before(str, e) as u32,
                            n * $each
                        );
                    } else {
                        return LEFT;
                    }
                }
            }};
        }

        // Ways that C has pushed and that have failed at once: not needed under ADR-0006.
        macro_rules! failed {
            ($n:expr) => {
                let _ = $n;
            };
        }
        // and where all do.
        macro_rules! failed_for_all {
            ($n:expr) => {
                if MODE >= Mode::SOME && MODE != Mode::KNOWN {
                    others += $n;
                }
            };
        }
        // What a lazy loop has passed, each place a backtrack of C's. `Mode::KNOWN` has to count it
        // before `known.from`, where it comes to the same loop again and again.
        macro_rules! passed_lazily {
            ($n:expr) => {
                if MODE != Mode::KNOWN {
                    others += $n;
                } else if i < known.from {
                    prefix_returns += $n;
                    if prefix_returns > retry_limit {
                        return retry_err();
                    }
                }
            };
        }

        macro_rules! push_failed {
            ($op_i:expr, $pos:expr) => {
                back!(
                    FAILED,
                    ($op_i) as u32,
                    ($pos) as u32,
                    if PER_ATTEMPT {
                        c_retries.min(u32::MAX as u64) as u32
                    } else {
                        0
                    },
                    0
                );
            };
        }
        macro_rules! check_c_retries {
            () => {
                if PER_ATTEMPT
                    && c_retries > retry_limit
                    && (search_limited
                        || light.per_attempt_work.saturating_add(others)
                            > retry_limit.min(
                                PER_ATTEMPT_WORK_BUDGET.max(16u64.saturating_mul(str.len() as u64)),
                            ))
                {
                    return retry_err();
                }
            };
        }
        macro_rules! hit_failed {
            ($op_i:expr, $pos:expr) => {{
                let failed = known.is_failed($op_i, $pos);
                if PER_ATTEMPT && failed {
                    c_retries = c_retries.saturating_add(known.failed_cost($op_i, $pos));
                    check_c_retries!();
                }
                failed
            }};
        }

        // A lazy loop has gone on through the text at once: no further than the retry limit lets it go.
        macro_rules! lazy_limit {
            () => {
                if MODE == Mode::ALL {
                    if others > retry_limit {
                        return if reg.known_from().is_some() {
                            OFTEN
                        } else {
                            retry_err()
                        };
                    }
                } else if MODE == Mode::SOME && others > retry_limit {
                    return retry_err();
                }
            };
        }

        let r = 'run: loop {
            'fail: {
                macro_rules! step {
                    ($to:expr, $next:expr) => {
                        match $to {
                            Some(e) => {
                                s = e;
                                i = after(i, $next);
                            }
                            None => break 'fail,
                        }
                    };
                }
                // Operations like the one before that take the next bytes, without a dispatch for
                // each: many patterns have rows of them. What is not ASCII is left to the dispatch;
                // ASCII mismatches jump straight to `'fail`.
                macro_rules! go_straight {
                    () => {
                        while MODE != Mode::KNOWN {
                            match ops.get(i) {
                                Some(Op::CClass { bs, next } | Op::CClassMix { bs, next, .. }) => {
                                    let Some(&c) = str.get(s) else {
                                        break 'fail;
                                    };
                                    if c >= 0x80 {
                                        break;
                                    }
                                    if !bitset_at(bs, u32::from(c)) {
                                        break 'fail;
                                    }
                                    s += 1;
                                    i = after(i, *next);
                                }
                                Some(Op::Str1 { c: d, next }) => {
                                    if str.get(s) != Some(d) {
                                        break 'fail;
                                    }
                                    s += 1;
                                    i = after(i, *next);
                                }
                                _ => break,
                            }
                        }
                    };
                }
                macro_rules! check {
                    ($ok:expr) => {{
                        if !$ok {
                            break 'fail;
                        }
                        i += 1;
                    }};
                }
                loop {
                    let Some(op) = ops.get(i) else {
                        return LEFT;
                    };
                    if MODE == Mode::KNOWN && i >= known.from {
                        if PER_ATTEMPT && !groups_synced {
                            groups_synced = true;
                            let allow_reuse = reg.options & ONIG_OPTION_FIND_LONGEST == 0;
                            if !allow_reuse || !known.same_groups(str, mem) {
                                known.forget();
                                known.cost_base = start.saturating_mul(known.span);
                                if allow_reuse {
                                    known.save_groups(str, mem);
                                }
                            }
                        }
                        // Memoize backward jumps, post-backtrack targets, and forward choice
                        // points so forward DAGs (such as `a?` repeated hundreds of times)
                        // remain strictly O(|ops| * |str|). `PushLazy` self-loops (`i == before`)
                        // stay throttled by `LAZY_MARKS`.
                        let should_memo = i < before
                            || matches!(
                                op,
                                Op::Push { .. }
                                    | Op::PushStr1 { .. }
                                    | Op::PushSet { .. }
                                    | Op::PushMem { .. }
                                    | Op::PushTable { .. }
                                    | Op::PushOrJumpExact1 { .. }
                                    | Op::PushOrJumpMem { .. }
                                    | Op::PushIfPeekNext { .. }
                                    | Op::RepeatOne { .. }
                            )
                            || (i != before && matches!(op, Op::PushLazy { .. }));
                        before = i;
                        if should_memo {
                            if hit_failed!(i, s) {
                                break 'fail;
                            }
                            push_failed!(i, s);
                        }
                    }
                    match op {
                        Op::End => {
                            // a look behind can end before it, in text that is not well-formed
                            let Some(n) = s.checked_sub(start) else {
                                return LEFT;
                            };
                            let n = n as isize;
                            if MODE >= Mode::ALL && reg.options & ONIG_OPTION_FIND_LONGEST != 0 {
                                if n > longest {
                                    longest = n;
                                    if mem.len() > 1 && n > best.0 {
                                        best_mem[1..mem.len()].copy_from_slice(&mem[1..]);
                                    }
                                }
                                break 'fail;
                            }
                            if MODE >= Mode::ALL || (MODE == Mode::NONE && keep != start) {
                                light.keep = keep.min(s);
                            }
                            break 'run n;
                        }

                        Op::Str1 { c, next } => {
                            step!(step_byte(str, s, end, *c), *next);
                            go_straight!();
                        }
                        Op::Str2 { c, d, next, .. } => {
                            let there = str.get(s..s + 2) == Some(&[*c, *d][..]);
                            step!(there.then_some(s + 2), *next);
                        }
                        Op::Str { s: lit, next, .. } => {
                            let there = str
                                .get(s..)
                                .is_some_and(|t| crate::simd::starts_with(t, lit));
                            step!(there.then(|| s + lit.len()), *next);
                        }
                        Op::CClass { bs, next } => {
                            step!(step_cclass(enc, str, s, end, bs), *next);
                            go_straight!();
                        }
                        Op::CClassNot { bs, next } => {
                            step!(step_cclass_not(enc, str, s, end, bs), *next);
                        }
                        Op::CClassMix { bs, mb, next } => {
                            step!(step_mix(enc, str, s, end, bs, mb), *next);
                            go_straight!();
                        }
                        Op::CClassMb { mb } => {
                            step!(step_mb(enc, str, s, end, mb), Next::default());
                        }
                        Op::Word { next } => step!(step_word(enc, str, s, end), *next),
                        Op::AnyChar | Op::AnyCharMl => {
                            let newline = matches!(op, Op::AnyChar) && byte(str, s) == b'\n';
                            let to = if s >= end || newline {
                                None
                            } else {
                                Some(s + enc.mbc_enc_len(str, s)).filter(|&e| e <= end)
                            };
                            step!(to, Next::default());
                        }

                        Op::TextSegmentBoundary { kind, not } => match (kind, ascii_pair(str, s)) {
                            // between two of these it is one, but for this
                            (TextSegmentBoundaryType::ExtendedGraphemeCluster, Some(pair)) => {
                                check!((pair == (b'\r', b'\n')) == *not);
                            }
                            _ => check!(step(op, enc, str, s, end).is_some()),
                        },
                        Op::WordBoundary { .. } | Op::NoWordBoundary { .. } => {
                            let ok = match ascii_pair(str, s) {
                                Some((a, b)) => {
                                    (ascii_word(a) == ascii_word(b))
                                        == matches!(op, Op::NoWordBoundary { .. })
                                }
                                None => step(op, enc, str, s, end).is_some(),
                            };
                            // After a loop over word characters it has to be one, but what is before `s`
                            // can be another character than that of the loop if it is not well-formed.
                            if !ok && !is_ascii_before(str, s) && !is_clean_before(enc, str, s) {
                                return LEFT;
                            }
                            check!(ok);
                        }
                        Op::CheckPosition { .. } if MODE != Mode::NONE => check!(s == bounds.from),
                        Op::BackrefCheck { ns } if MODE != Mode::NONE => {
                            check!(ns.iter().any(|&n| !mem[n as usize].contains(&INVALID)));
                        }
                        Op::BackrefNIc { n } => {
                            let [beg, to] = mem[*n as usize];
                            if beg == INVALID || to == INVALID {
                                break 'fail;
                            }
                            let n = to as isize - beg as isize;
                            if n != 0 {
                                if s as isize + n > end as isize {
                                    break 'fail;
                                }
                                if n > 0 && s < end && beg < end {
                                    let (a, b) = (str[beg], str[s]);
                                    if (a | b) < 0x80 {
                                        if !a.eq_ignore_ascii_case(&b) {
                                            break 'fail;
                                        }
                                        if n == 1 {
                                            s += 1;
                                            i += 1;
                                            continue;
                                        }
                                    }
                                }
                                let mut e = s;
                                if !string_cmp_ic(enc, reg.case_fold_flag, str, beg, &mut e, n) {
                                    break 'fail;
                                }
                                s = e;
                            }
                            i += 1;
                        }
                        Op::Backref1 | Op::Backref2 | Op::BackrefN { .. } => {
                            let num = match op {
                                Op::Backref1 => 1,
                                Op::Backref2 => 2,
                                Op::BackrefN { n } => *n as usize,
                                _ => return LEFT,
                            };
                            let [beg, to] = mem[num];
                            if beg == INVALID || to == INVALID {
                                break 'fail;
                            }
                            // negative for a group that has started again since
                            let n = to as isize - beg as isize;
                            if n == 1 {
                                if s >= end {
                                    break 'fail;
                                }
                                let eq = if beg < end {
                                    str[s] == str[beg]
                                } else {
                                    str[s] == 0
                                };
                                if !eq {
                                    break 'fail;
                                }
                                s += 1;
                            } else if n != 0 {
                                if s as isize + n > end as isize || !same_bytes(str, s, beg, n) {
                                    break 'fail;
                                }
                                s += n.max(0) as usize;
                            }
                            let at = i;
                            i += 1;
                            if let Some(Op::Jump { addr }) = ops.get(i) {
                                i = i.wrapping_add_signed(*addr as isize);
                                if MODE == Mode::ALL && n >= 1 && i + 1 == at {
                                    let len = n as usize;
                                    match ops.get(i) {
                                        Some(Op::Push { addr }) => {
                                            // a loop of it, round to where it is not there any more
                                            let exit = i.wrapping_add_signed(*addr as isize);
                                            let pat0 = byte(str, beg);
                                            if to <= end {
                                                let pat = &str[beg..to];
                                                loop {
                                                    other_way!(exit);
                                                    let there = s + len <= end
                                                        && str[s] == pat0
                                                        && (len == 1
                                                            || crate::simd::eq_same_len(
                                                                &str[s..s + len],
                                                                pat,
                                                            ));
                                                    if !there {
                                                        break;
                                                    }
                                                    s += len;
                                                }
                                            } else {
                                                loop {
                                                    other_way!(exit);
                                                    let there = s + len <= end
                                                        && str[s] == pat0
                                                        && (len == 1 || same_bytes(str, s, beg, n));
                                                    if !there {
                                                        break;
                                                    }
                                                    s += len;
                                                }
                                            }
                                            break 'fail;
                                        }
                                        Some(Op::PushIfPeekNext { addr, c }) => {
                                            let exit = i.wrapping_add_signed(*addr as isize);
                                            let pat0 = byte(str, beg);
                                            if pat0 != *c {
                                                if len == 1 {
                                                    s = skip_byte(pat0, str, s, end);
                                                } else if to <= end {
                                                    let pat = &str[beg..to];
                                                    while s + len <= end
                                                        && str[s] == pat0
                                                        && crate::simd::eq_same_len(
                                                            &str[s..s + len],
                                                            pat,
                                                        )
                                                    {
                                                        s += len;
                                                    }
                                                } else {
                                                    while s + len <= end
                                                        && str[s] == pat0
                                                        && same_bytes(str, s, beg, n)
                                                    {
                                                        s += len;
                                                    }
                                                }
                                                if s < end && str[s] == *c {
                                                    other_way!(exit);
                                                }
                                            } else if len == 1 {
                                                while s < end && str[s] == *c {
                                                    other_way!(exit);
                                                    s += 1;
                                                }
                                            } else if to <= end {
                                                let pat = &str[beg..to];
                                                while s < end && str[s] == *c {
                                                    other_way!(exit);
                                                    if s + len > end
                                                        || !crate::simd::eq_same_len(
                                                            &str[s..s + len],
                                                            pat,
                                                        )
                                                    {
                                                        break;
                                                    }
                                                    s += len;
                                                }
                                            } else {
                                                while s < end && str[s] == *c {
                                                    other_way!(exit);
                                                    if s + len > end || !same_bytes(str, s, beg, n)
                                                    {
                                                        break;
                                                    }
                                                    s += len;
                                                }
                                            }
                                            break 'fail;
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                        Op::BeginBuf => check!(s == 0),
                        Op::EndBuf => check!(s == end),
                        Op::BeginLine => check!(
                            s == 0
                                || s != end
                                    && onigenc_get_prev_char_head(enc, str, 0, s)
                                        .is_some_and(|p| enc.is_mbc_newline(str, p, end))
                        ),
                        Op::EndLine => check!(s == end || enc.is_mbc_newline(str, s, end)),
                        Op::SemiEndBuf => check!(
                            s == end
                                || enc.is_mbc_newline(str, s, end)
                                    && s + enc.mbc_enc_len(str, s) == end
                        ),

                        Op::MemStart { num } => {
                            mem[*num as usize][0] = s;
                            i += 1;
                            if MODE != Mode::KNOWN {
                                while let Some(Op::MemStart { num }) = ops.get(i) {
                                    mem[*num as usize][0] = s;
                                    i += 1;
                                }
                                go_straight!();
                            }
                        }
                        Op::MemStartPush { num } => {
                            if MODE >= Mode::ALL {
                                let [b, c] = mem[*num as usize];
                                back!(
                                    START | (*num as u32) << KIND_BITS,
                                    if NEST { s as u32 } else { 0 },
                                    b as u32,
                                    c as u32,
                                    1
                                );
                                mem[*num as usize] = [s, INVALID];
                                i += 1;
                            } else {
                                mem[*num as usize] = [s, INVALID];
                                i += 1;
                                while let Some(Op::MemStartPush { num }) = ops.get(i) {
                                    mem[*num as usize] = [s, INVALID];
                                    i += 1;
                                }
                            }
                            go_straight!();
                        }
                        Op::MemEnd { num, next } => {
                            mem[*num as usize][1] = s;
                            i = after(i, *next);
                            if MODE != Mode::KNOWN && *next == Next::default() {
                                while let Some(Op::MemEnd { num, next }) = ops.get(i) {
                                    mem[*num as usize][1] = s;
                                    if *next != Next::default() {
                                        i = after(i, *next);
                                        break;
                                    }
                                    i += 1;
                                }
                            }
                        }
                        Op::MemEndPush { num, next } => {
                            if MODE >= Mode::ALL {
                                let [b, c] = mem[*num as usize];
                                back!(END | (*num as u32) << KIND_BITS, 0, b as u32, c as u32, 1);
                            }
                            mem[*num as usize][1] = s;
                            i = after(i, *next);
                            if MODE < Mode::ALL && *next == Next::default() {
                                while let Some(Op::MemEndPush { num, next }) = ops.get(i) {
                                    mem[*num as usize][1] = s;
                                    if *next != Next::default() {
                                        i = after(i, *next);
                                        break;
                                    }
                                    i += 1;
                                }
                            }
                        }
                        Op::Jump { addr } => i = i.wrapping_add_signed(*addr as isize),

                        Op::Call { addr } if MODE == Mode::ALL && NEST => {
                            if others > retry_limit {
                                return retry_err();
                            }
                            if calls.depth == MAX_NEST_LEVEL {
                                break 'fail;
                            }
                            let last = n_back;
                            back!(CALL, (i + 1) as u32, calls.last as u32, 0, 1);
                            calls.last = last;
                            calls.depth += 1;
                            i = *addr;
                            if let Some(Op::MemStartPush { num }) = ops.get(i) {
                                let [b, c] = mem[*num as usize];
                                back!(
                                    START | (*num as u32) << KIND_BITS,
                                    s as u32,
                                    b as u32,
                                    c as u32,
                                    1
                                );
                                mem[*num as usize] = [s, INVALID];
                                i += 1;
                            }
                            go_straight!();
                        }
                        Op::Return if MODE == Mode::ALL && NEST => {
                            let Some(&Back { a, b, .. }) = back_slice!().get(calls.last) else {
                                return LEFT;
                            };
                            if reg.repeat_range.is_empty() && n_back == calls.last + 1 {
                                n_back = calls.last;
                            } else {
                                if !reg.repeat_range.is_empty() {
                                    // `repeat_count` does not see what has been counted in the call
                                    let in_call = counts;
                                    for e in back_slice!()[calls.last..n_back].iter().rev() {
                                        if e.kind == COUNT {
                                            counts[e.a as usize] = e.b;
                                        }
                                    }
                                    for (id, n) in in_call.into_iter().enumerate() {
                                        if n != counts[id] {
                                            back!(COUNT, id as u32, n, 0, 0);
                                        }
                                    }
                                }
                                back!(RETURN, 0, calls.last as u32, 0, 1);
                            }
                            calls.last = decode_pos(b);
                            calls.depth -= 1;
                            i = a as usize;
                            if let Some(Op::Jump { addr }) = ops.get(i) {
                                i = i.wrapping_add_signed(*addr as isize);
                            }
                        }
                        Op::MemEndRec { num } if MODE == Mode::ALL && NEST => {
                            if let (Some(Op::Return), true) =
                                (ops.get(i + 1), reg.repeat_range.is_empty())
                            {
                                let bs = back_slice!();
                                let Some(&Back { a, b, .. }) = bs.get(calls.last) else {
                                    return LEFT;
                                };
                                let start_kind = START | (*num as u32) << KIND_BITS;
                                if n_back == calls.last + 2 && bs[calls.last + 1].kind == start_kind
                                {
                                    let st = bs[calls.last + 1];
                                    mem[*num as usize] = [st.a as usize, s];
                                    let coalesce = calls.last > 0 && {
                                        let pk = bs[calls.last - 1].kind;
                                        pk >> KIND_BITS == *num as u32
                                            && matches!(pk & KIND, RESTORE | START | END)
                                    };
                                    if coalesce {
                                        n_back = calls.last;
                                    } else {
                                        bs[calls.last] = Back {
                                            kind: RESTORE | (*num as u32) << KIND_BITS,
                                            a: 0,
                                            b: st.b,
                                            c: st.c,
                                        };
                                        n_back = calls.last + 1;
                                    }
                                    calls.last = decode_pos(b);
                                    calls.depth -= 1;
                                    i = a as usize;
                                    if let Some(Op::Jump { addr }) = ops.get(i) {
                                        i = i.wrapping_add_signed(*addr as isize);
                                    }
                                    continue;
                                }
                            }
                            let Some(start) = start_of(&back_slice!()[..n_back], *num as u32)
                            else {
                                return LEFT;
                            };
                            mem[*num as usize] = [start, s];
                            back!(END_MARK | (*num as u32) << KIND_BITS, 0, 0, 0, 1);
                            i += 1;
                            // the end of what has been called, whichever group or pattern that is
                            if let (Some(Op::Return), true) =
                                (ops.get(i), reg.repeat_range.is_empty())
                            {
                                let Some(&Back { a, b, .. }) = back_slice!().get(calls.last) else {
                                    return LEFT;
                                };
                                back!(RETURN, 0, calls.last as u32, 0, 1);
                                calls.last = decode_pos(b);
                                calls.depth -= 1;
                                i = a as usize;
                                if let Some(Op::Jump { addr }) = ops.get(i) {
                                    i = i.wrapping_add_signed(*addr as isize);
                                }
                            }
                        }
                        Op::MemEndPushRec { num } if MODE == Mode::ALL && NEST => {
                            let Some(start) = start_of(&back_slice!()[..n_back], *num as u32)
                            else {
                                return LEFT;
                            };
                            let [b, c] = mem[*num as usize];
                            back!(END | (*num as u32) << KIND_BITS, 0, b as u32, c as u32, 1);
                            mem[*num as usize] = [start, s];
                            i += 1;
                        }

                        Op::PushLoop { addr, .. } => {
                            let exit = i.wrapping_add_signed(*addr as isize);
                            if MODE == Mode::KNOWN && i >= known.from {
                                // Step char-by-char and memoize every `(i, s)` so nested greedy
                                // loops stay strictly O(|ops| * |str|).
                                let mut hit = false;
                                if let Some(body) = ops.get(i + 1) {
                                    while let Some(next) = step_one(body, enc, str, s) {
                                        if hit_failed!(i, s) {
                                            hit = true;
                                            break;
                                        }
                                        push_failed!(i, s);
                                        back!(ALT, exit as u32, s as u32, 0, 1);
                                        s = next;
                                    }
                                }
                                if hit {
                                    break 'fail;
                                }
                                i = exit;
                                continue;
                            }
                            let (e, n, clean) = body_run(ops.get(i + 1), enc, str, s);
                            back_run!(s, e, n, clean, 1, exit);
                            failed!(1);
                            s = e;
                            i = exit;
                        }
                        Op::PushPopLoop { addr } => {
                            (s, _, _) = body_run(ops.get(i + 1), enc, str, s);
                            failed_for_all!(1);
                            i = i.wrapping_add_signed(*addr as isize);
                        }
                        Op::PushOrJumpLoop { addr, c, .. } => {
                            let exit = i.wrapping_add_signed(*addr as isize);
                            if MODE == Mode::KNOWN && i >= known.from {
                                let mut hit = false;
                                while s < end && byte(str, s) == *c {
                                    if hit_failed!(i, s) {
                                        hit = true;
                                        break;
                                    }
                                    push_failed!(i, s);
                                    back!(ALT, exit as u32, s as u32, 0, 1);
                                    s += 1;
                                }
                                if hit {
                                    break 'fail;
                                }
                                i = exit;
                                continue;
                            }
                            let e = skip_byte(*c, str, s, end);
                            back_run!(s, e, e - s, true, 1, exit);
                            s = e;
                            i = exit;
                        }
                        Op::AnyCharStar { .. } => {
                            if MODE == Mode::KNOWN && i >= known.from {
                                let mut hit = false;
                                while s < end && byte(str, s) != b'\n' {
                                    let next = s + enc.mbc_enc_len(str, s);
                                    if next > end {
                                        break;
                                    }
                                    if hit_failed!(i, s) {
                                        hit = true;
                                        break;
                                    }
                                    push_failed!(i, s);
                                    back!(ALT, (i + 1) as u32, s as u32, 0, 1);
                                    s = next;
                                }
                                if hit {
                                    break 'fail;
                                }
                                i += 1;
                                continue;
                            }
                            let (e, n, clean) = run_of(op, (&ASCII_NOT_NEWLINE, 0), enc, str, s);
                            back_run!(s, e, n, clean, 1, i + 1);
                            failed!(u64::from(e < end));
                            s = e;
                            i += 1;
                        }
                        Op::AnyCharMlStar { .. } => {
                            if MODE == Mode::KNOWN && i >= known.from {
                                let mut hit = false;
                                while s < end {
                                    let next = s + enc.mbc_enc_len(str, s);
                                    if next > end {
                                        break;
                                    }
                                    if hit_failed!(i, s) {
                                        hit = true;
                                        break;
                                    }
                                    push_failed!(i, s);
                                    back!(ALT, (i + 1) as u32, s as u32, 0, 1);
                                    s = next;
                                }
                                if hit {
                                    break 'fail;
                                }
                                i += 1;
                                continue;
                            }
                            let (e, n, clean) = run_of(op, (&ASCII_ALL, 0), enc, str, s);
                            back_run!(s, e, n, clean, 1, i + 1);
                            failed!(u64::from(e < end));
                            s = e;
                            i += 1;
                        }
                        Op::AnyCharStarPeekNext { c } | Op::AnyCharMlStarPeekNext { c } => {
                            let ml = matches!(op, Op::AnyCharMlStarPeekNext { .. });
                            if MODE == Mode::KNOWN && i >= known.from {
                                while s < end {
                                    if hit_failed!(i, s) {
                                        break 'fail;
                                    }
                                    push_failed!(i, s);
                                    if byte(str, s) == *c {
                                        back!(ALT, (i + 1) as u32, s as u32, 0, 1);
                                    }
                                    let next = s + enc.mbc_enc_len(str, s);
                                    if next > end || (!ml && byte(str, s) == b'\n') {
                                        break 'fail;
                                    }
                                    s = next;
                                }
                                i += 1;
                                continue;
                            }
                            match peek_next_step(reg, ops, i, enc, ml, str, s, *c) {
                                PeekStep::Fail => break 'fail,
                                PeekStep::Left => return LEFT,
                                PeekStep::Go { next_s, skipped } => {
                                    others += skipped;
                                    s = next_s;
                                    i += 1;
                                }
                                PeekStep::GoPush {
                                    next_s,
                                    kind,
                                    b,
                                    c: hi,
                                    skipped,
                                } => {
                                    back!(kind, (i + 1) as u32, b, hi, 0);
                                    others += skipped;
                                    s = next_s;
                                    i += 1;
                                }
                            }
                        }
                        Op::RepeatOne {
                            addr, lower, upper, ..
                        } => {
                            let exit = i.wrapping_add_signed(*addr as isize);
                            if MODE == Mode::KNOWN && i >= known.from && *upper == i32::MAX as u32 {
                                let (lo, n) = up_to(ops.get(i + 1), *lower as usize, enc, str, s);
                                if n < *lower as usize {
                                    break 'fail;
                                }
                                s = lo;
                                let mut hit = false;
                                if let Some(body) = ops.get(i + 1) {
                                    // Use slot `i + 1` (the fused body op, never jumped to directly)
                                    // so the post-`lower` continuation does not alias entry `(i, s)`.
                                    while let Some(next) = step_one(body, enc, str, s) {
                                        if hit_failed!(i + 1, s) {
                                            hit = true;
                                            break;
                                        }
                                        push_failed!(i + 1, s);
                                        back!(ALT, exit as u32, s as u32, 0, 1);
                                        s = next;
                                    }
                                }
                                if hit {
                                    break 'fail;
                                }
                                i = exit;
                                continue;
                            }
                            let (e, n) = up_to(ops.get(i + 1), *upper as usize, enc, str, s);
                            if n < *lower as usize {
                                break 'fail;
                            }
                            if MODE >= Mode::ALL {
                                let mut lo = s;
                                if n == e - s {
                                    lo += *lower as usize;
                                } else {
                                    for _ in 0..*lower {
                                        lo += enc.mbc_enc_len(str, lo);
                                    }
                                }
                                let places = n - *lower as usize;
                                back_run!(
                                    lo,
                                    e,
                                    places,
                                    str.get(lo..e)
                                        .is_some_and(|t| core::str::from_utf8(t).is_ok()),
                                    2,
                                    exit
                                );
                                failed!(u64::from(n < *upper as usize));
                            }
                            s = e;
                            i = exit;
                        }

                        Op::PushStr1 { addr, c, next } => {
                            if s < end && byte(str, s) == *c {
                                if MODE >= Mode::ALL {
                                    other_way!(i.wrapping_add_signed(*addr as isize));
                                }
                                s += 1;
                                i = after(i, *next);
                            } else {
                                failed_for_all!(1);
                                i = i.wrapping_add_signed(*addr as isize);
                            }
                        }
                        Op::PushOrJumpExact1 { addr, c } => {
                            if s < end && byte(str, s) == *c {
                                if MODE >= Mode::ALL {
                                    other_way!(i.wrapping_add_signed(*addr as isize));
                                }
                                i += 1;
                            } else {
                                i = i.wrapping_add_signed(*addr as isize);
                            }
                        }
                        Op::PushOrJumpMem {
                            addr,
                            num,
                            c,
                            takes,
                            next,
                        } => {
                            if s < end && byte(str, s) == *c {
                                if MODE >= Mode::ALL {
                                    other_way!(i.wrapping_add_signed(*addr as isize));
                                    let [b, c] = mem[*num as usize];
                                    back!(
                                        START | (*num as u32) << KIND_BITS,
                                        if NEST { s as u32 } else { 0 },
                                        b as u32,
                                        c as u32,
                                        1
                                    );
                                }
                                mem[*num as usize] = [s, INVALID];
                                s += usize::from(*takes);
                                i = after(i, *next);
                            } else {
                                i = i.wrapping_add_signed(*addr as isize);
                            }
                        }
                        Op::PushIfPeekNext { addr, c } if MODE >= Mode::ALL => {
                            if s < end && byte(str, s) == *c {
                                if let (Mode::ALL, true, Some(Op::PushSet { first, other, .. })) =
                                    (MODE, NEST, ops.get(i + 1))
                                {
                                    if other.is_some_and(|d| d != *c)
                                        && !bitset_at(&first.set, u32::from(*c))
                                    {
                                        // neither way of that can match, and this is the last
                                        others += 2;
                                        i = i.wrapping_add_signed(*addr as isize);
                                        continue;
                                    }
                                }
                                other_way!(i.wrapping_add_signed(*addr as isize));
                            } else if MODE == Mode::ALL && NEST {
                                if let Some(Op::PushSet {
                                    addr,
                                    first,
                                    other: Some(d),
                                }) = ops.get(i + 1)
                                {
                                    if s < end
                                        && byte(str, s) == *d
                                        && !bitset_at(&first.set, u32::from(*d))
                                    {
                                        // only the other branch of that
                                        others += 1;
                                        i = (i + 1).wrapping_add_signed(*addr as isize);
                                        continue;
                                    }
                                }
                                let n = rounds(ops, i, *c, str.get(s..).unwrap_or_default());
                                if n != 0 {
                                    s += n;
                                    // here again, where the next character may be `c`
                                    continue;
                                }
                            }
                            i += 1;
                        }
                        Op::PushIfPeekNext { addr, c } => {
                            if s < end && byte(str, s) == *c {
                                // what comes next cannot start with it
                                others += 1;
                                i = i.wrapping_add_signed(*addr as isize);
                            } else {
                                i += 1;
                            }
                        }
                        Op::PushIfPeekNextLoop {
                            addr,
                            c,
                            disjoint: true,
                        } if MODE >= Mode::ALL => {
                            let (e, _, _) = body_run(ops.get(i + 1), enc, str, s);
                            if e < end && byte(str, e) == *c {
                                failed_for_all!(1);
                                s = e;
                                i = i.wrapping_add_signed(*addr as isize);
                            } else {
                                break 'fail;
                            }
                        }
                        Op::PushIfPeekNextLoop {
                            addr,
                            c,
                            disjoint: false,
                        } if MODE >= Mode::ALL => {
                            let exit = i.wrapping_add_signed(*addr as isize);
                            if MODE == Mode::KNOWN && i >= known.from {
                                loop {
                                    if hit_failed!(i, s) {
                                        break 'fail;
                                    }
                                    push_failed!(i, s);
                                    if s < end && byte(str, s) == *c {
                                        back!(ALT, exit as u32, s as u32, 0, 1);
                                    }
                                    match ops
                                        .get(i + 1)
                                        .and_then(|body| step_one(body, enc, str, s))
                                    {
                                        Some(next) => s = next,
                                        None => break 'fail,
                                    }
                                }
                            }
                            if let Some(peek) = ops
                                .get(i + 1)
                                .and_then(|body| peek_body_run(body, enc, str, s, end, *c))
                            {
                                if peek.times == 0 {
                                    break 'fail;
                                }
                                if peek.times == 1 {
                                    failed_for_all!(1);
                                    s = peek.last;
                                    i = exit;
                                    continue;
                                }
                                if peek.can_back {
                                    if peek.times >= 1 << (u32::BITS - KIND_BITS) {
                                        return LEFT;
                                    }
                                    let Some(prev_off) = last_byte(*c, &str[s..peek.last]) else {
                                        return LEFT;
                                    };
                                    let left = peek.times - 1;
                                    let kind = PEEK | (left as u32 - 1) << KIND_BITS;
                                    back!(kind, exit as u32, s as u32, (s + prev_off) as u32, left);
                                    failed_for_all!(1);
                                    s = peek.last;
                                    i = exit;
                                    continue;
                                }
                            }
                            loop {
                                if s < end && byte(str, s) == *c {
                                    other_way!(exit);
                                }
                                match ops.get(i + 1).and_then(|body| step_one(body, enc, str, s)) {
                                    Some(next) => s = next,
                                    None => break 'fail,
                                }
                            }
                        }
                        Op::PushIfPeekNextLoop { addr, c, .. } => {
                            let (e, _, _) = body_run(ops.get(i + 1), enc, str, s);
                            if e < end && byte(str, e) == *c {
                                others += 1;
                                s = e;
                                i = i.wrapping_add_signed(*addr as isize);
                            } else {
                                break 'fail;
                            }
                        }
                        Op::Push { addr } if MODE != Mode::NONE => {
                            other_way!(i.wrapping_add_signed(*addr as isize));
                            i += 1;
                        }
                        Op::PushLazy { addr, next, lazy } if MODE != Mode::NONE => {
                            let first = &lazy.first;
                            let by_character = i.wrapping_add_signed(*addr as isize);
                            // where to look whether it has failed, and to remember that it has
                            let mark = (s | (LAZY_MARKS - 1)) + 1;
                            let is_here = goes_on_here(reg, first, str, s, end);
                            if !is_here && lazy.after.steps() == 0 {
                                let to = match MODE {
                                    Mode::KNOWN => mark,
                                    _ => s
                                        .saturating_add(few_enough(
                                            retry_limit.saturating_add(1),
                                            others,
                                        ))
                                        .saturating_add(1),
                                };
                                let near = &str[..end.min(to)];
                                let mut e = skip_to(&lazy.stop, near, s);
                                if first.then != 0 {
                                    e = skip_to_two(reg, lazy, near, e);
                                }
                                if e != s {
                                    passed_lazily!((e - s) as u64);
                                    if MODE == Mode::ALL {
                                        light.passed = light.passed.saturating_add(e - s);
                                    }
                                    lazy_limit!();
                                    s = e;
                                    if MODE == Mode::KNOWN && s == mark {
                                        before = usize::MAX;
                                        continue;
                                    }
                                }
                            }
                            let (goes_on, takes) = match str.get(s) {
                                Some(&c) => (
                                    is_here
                                        || bitset_at(&first.set, u32::from(c))
                                            && (first.then == 0
                                                || can_go_on_from(reg, first, str, s)),
                                    bitset_at(&lazy.takes, u32::from(c)),
                                ),
                                None => (first.at_end, false),
                            };
                            if goes_on {
                                if takes {
                                    other_way!(by_character);
                                }
                                i = after(i, *next);
                                continue;
                            }
                            passed_lazily!(1);
                            lazy_groups(lazy, mem, &counts, s);
                            if !takes {
                                break 'fail;
                            }
                            if byte(str, s) < 0x80 {
                                s += 1;
                                if MODE == Mode::KNOWN && s == mark && lazy.after.steps() == 0 {
                                    before = usize::MAX;
                                }
                            } else if let (0, Some(body)) =
                                (lazy.after.steps(), ops.get(by_character))
                            {
                                let Some(next) = step_one(body, enc, str, s) else {
                                    break 'fail;
                                };
                                s = next;
                                if MODE == Mode::KNOWN && s >= mark {
                                    before = usize::MAX;
                                    continue;
                                }
                                if s >= end || byte(str, s) < 0x80 {
                                    continue;
                                }
                                let c = byte(str, s);
                                if bitset_at(&first.set, u32::from(c))
                                    && (first.then == 0 || can_go_on_from(reg, first, str, s))
                                {
                                    continue;
                                }
                                passed_lazily!(1);
                                lazy_groups(lazy, mem, &counts, s);
                                if !bitset_at(&lazy.takes, u32::from(c)) {
                                    break 'fail;
                                }
                                lazy_limit!();
                                let (e, passed, can) = if MODE == Mode::KNOWN {
                                    lazy_run::<true>(reg, body, lazy, str, s, end, mark)
                                } else {
                                    let most = few_enough(retry_limit.saturating_add(1), others);
                                    lazy_run::<false>(reg, body, lazy, str, s, end, most)
                                };
                                passed_lazily!(passed as u64);
                                if MODE == Mode::KNOWN {
                                    if e >= mark {
                                        before = usize::MAX;
                                    }
                                } else if MODE == Mode::ALL {
                                    let bytes = if matches!(
                                        body,
                                        Op::AnyChar | Op::AnyCharMl | Op::CClassNot { .. }
                                    ) {
                                        e.saturating_sub(s)
                                    } else {
                                        passed.saturating_mul(CHARACTER_PASSED)
                                    };
                                    light.passed = light.passed.saturating_add(bytes);
                                }
                                lazy_limit!();
                                s = e;
                                if can {
                                    continue;
                                }
                                lazy_groups(lazy, mem, &counts, s);
                                break 'fail;
                            } else {
                                // no closure: with one, `s` would be in memory for all operations
                                let step = match ops.get(by_character) {
                                    Some(body) => step_one(body, enc, str, s),
                                    None => None,
                                };
                                match step {
                                    Some(e) => s = e,
                                    None => break 'fail,
                                }
                            }
                            i = after(i, lazy.after);
                        }
                        Op::PushSet { addr, first, other }
                        | Op::PushMem {
                            addr, first, other, ..
                        } => {
                            let starts = if s < end {
                                bitset_at(&first.set, u32::from(byte(str, s)))
                            } else {
                                first.at_end
                            };
                            let exit = i.wrapping_add_signed(*addr as isize);
                            if starts {
                                if let (true, Some(Op::Str2 { c, d, next, .. })) =
                                    (MODE >= Mode::ALL, ops.get(i + 1))
                                {
                                    // `first` leaves room for the entry in any case
                                    if str.get(s..s + 2) == Some(&[*c, *d][..]) {
                                        other_way!(exit);
                                        s += 2;
                                        if MODE == Mode::KNOWN && i >= known.from {
                                            before = i + 1;
                                        }
                                        i = after(i + 1, *next);
                                    } else {
                                        failed_for_all!(1);
                                        i = exit;
                                    }
                                    continue;
                                }
                                match other {
                                    Some(c)
                                        if MODE == Mode::ALL
                                            && NEST
                                            && (s >= end || byte(str, s) != *c) => {}
                                    _ => other_way!(exit),
                                }
                                i += 1;
                                if let (true, Op::PushMem { num, .. }) = (MODE >= Mode::ALL, op) {
                                    // the operation after it, which starts the group
                                    let [b, c] = mem[*num as usize];
                                    back!(
                                        START | (*num as u32) << KIND_BITS,
                                        if NEST { s as u32 } else { 0 },
                                        b as u32,
                                        c as u32,
                                        1
                                    );
                                    mem[*num as usize] = [s, INVALID];
                                    i += 1;
                                }
                            } else {
                                failed_for_all!(1);
                                if MODE == Mode::ALL
                                    && NEST
                                    && other.is_some_and(|c| s >= end || byte(str, s) != c)
                                {
                                    break 'fail;
                                }
                                i = exit;
                            }
                        }
                        Op::PushTable { table, .. } => {
                            let branches = &table.branches[..];
                            let last = branches.len() - 1;
                            let j = if s < end {
                                usize::from(table.by_byte[usize::from(byte(str, s))])
                            } else {
                                last
                            };
                            failed_for_all!(j as u64);
                            if MODE != Mode::NONE && j < last {
                                other_way!(after(i, branches[j + 1]));
                            }
                            // the last has no push before it
                            i = after(i, branches[j]) + usize::from(j != last);
                            if MODE >= Mode::ALL && s < end {
                                if let Some(Op::Str1 { c, next }) = ops.get(i) {
                                    if *c != byte(str, s) {
                                        break 'fail;
                                    }
                                    s += 1;
                                    i = after(i, *next);
                                }
                            }
                        }

                        Op::Repeat { id, addr } if MODE != Mode::NONE => {
                            let id = *id as usize;
                            if MODE >= Mode::ALL {
                                back!(COUNT, id as u32, counts[id], 0, 1);
                            }
                            counts[id] = 0;
                            if reg.repeat_range[id].lower == 0 {
                                other_way!(i.wrapping_add_signed(*addr as isize));
                            }
                            i += 1;
                        }
                        Op::RepeatInc { id } if MODE != Mode::NONE => {
                            let id = *id as usize;
                            let prev = counts[id];
                            if MODE < Mode::ALL && !ways.count(id, prev, s) {
                                return LEFT;
                            }
                            let range = &reg.repeat_range[id];
                            let n = prev + 1;
                            counts[id] = n;
                            if i64::from(n) >= i64::from(range.upper) {
                                i += 1;
                            } else {
                                if i64::from(n) >= i64::from(range.lower) {
                                    other_way!(i + 1);
                                }
                                i = range.pcode;
                            }
                            // Match C's stack order (`STK_ALT` below `STK_REPEAT_INC`) so popping
                            // `ALT` on loop exit also pops `COUNT` instead of accumulating an
                            // extra entry per exited repeat loop.
                            if MODE >= Mode::ALL {
                                back!(COUNT, id as u32, prev, 0, 1);
                            }
                        }

                        Op::RepeatOneNg {
                            id,
                            addr,
                            lower,
                            upper,
                            follow,
                        } => {
                            let exit = i.wrapping_add_signed(*addr as isize);
                            if MODE < Mode::ALL {
                                // `only_one_pass` only admits `RepeatOneNg` when `lower == upper`
                                // or the body and exit are disjoint.
                                let (e, n) = up_to(ops.get(i + 1), *upper as usize, enc, str, s);
                                if n < *lower as usize {
                                    break 'fail;
                                }
                                s = e;
                                i = exit;
                                continue;
                            }
                            let Some(body) = ops.get(i + 1) else {
                                return LEFT;
                            };
                            let made = if MODE == Mode::KNOWN {
                                prefix_returns
                            } else {
                                others
                            };
                            let limit = few_enough(retry_limit.saturating_add(1), made);
                            let (new_s, n, fails, can_exit) = repeat_one_ng_light(
                                reg,
                                body,
                                follow,
                                enc,
                                str,
                                s,
                                *lower as usize,
                                *upper as usize,
                                limit,
                            );
                            if fails != 0 {
                                if follow.mem_end != 0 {
                                    mem[follow.mem_end as usize][1] = new_s;
                                }
                                passed_lazily!(fails as u64 * u64::from(follow.fails));
                                if MODE != Mode::KNOWN && others > retry_limit {
                                    return retry_err();
                                }
                            }
                            if !can_exit {
                                break 'fail;
                            }
                            s = new_s;
                            if n < *upper as usize {
                                let id = *id as usize;
                                back!(COUNT, id as u32, counts[id], 0, n + 1);
                                counts[id] = n as u32;
                                other_way!(i + 1);
                            }
                            i = exit;
                        }
                        Op::RepeatNg { id, addr } if MODE >= Mode::ALL => {
                            let id = *id as usize;
                            let range = &reg.repeat_range[id];
                            back!(COUNT, id as u32, counts[id], 0, 1);
                            counts[id] = 0;
                            if range.lower == 0 {
                                other_way!(i + 1);
                                i = i.wrapping_add_signed(*addr as isize);
                            } else {
                                i += 1;
                            }
                        }
                        Op::RepeatIncNg { id } if MODE >= Mode::ALL => {
                            let id = *id as usize;
                            back!(COUNT, id as u32, counts[id], 0, 1);
                            let range = &reg.repeat_range[id];
                            let mut n = counts[id] + 1;
                            counts[id] = n;
                            if i64::from(n) == i64::from(range.upper) {
                                i += 1;
                            } else if i64::from(n) >= i64::from(range.lower) {
                                if i >= 2 {
                                    if let Some(Op::RepeatOneNg {
                                        id: rid,
                                        upper,
                                        follow,
                                        ..
                                    }) = ops.get(i - 2)
                                    {
                                        if *rid as usize == id {
                                            let upper = *upper as usize;
                                            let made = if MODE == Mode::KNOWN {
                                                prefix_returns
                                            } else {
                                                others
                                            };
                                            let limit =
                                                few_enough(retry_limit.saturating_add(1), made);
                                            let (new_s, total, fails, can_exit) =
                                                repeat_inc_ng_light(
                                                    reg,
                                                    &ops[i - 1],
                                                    follow,
                                                    enc,
                                                    str,
                                                    s,
                                                    n as usize,
                                                    upper,
                                                    limit,
                                                );
                                            if fails != 0 {
                                                if follow.mem_end != 0 {
                                                    mem[follow.mem_end as usize][1] = new_s;
                                                }
                                                passed_lazily!(
                                                    fails as u64 * u64::from(follow.fails)
                                                );
                                                if MODE != Mode::KNOWN && others > retry_limit {
                                                    return retry_err();
                                                }
                                            }
                                            if !can_exit {
                                                break 'fail;
                                            }
                                            s = new_s;
                                            n = total as u32;
                                            counts[id] = n;
                                            if total == upper {
                                                i += 1;
                                                continue;
                                            }
                                        }
                                    }
                                }
                                other_way!(range.pcode);
                                i += 1;
                            } else {
                                i = range.pcode;
                            }
                        }

                        Op::Mark { id, save_pos } => {
                            if *save_pos {
                                if let Some(c) = OnePass::fused_lookahead(ops, i) {
                                    if s >= end || byte(str, s) != c {
                                        break 'fail;
                                    }
                                    i += 3;
                                    continue;
                                }
                            } else if let Some(c) = OnePass::fused_lookbehind(ops, i) {
                                if s == 0 || s > end {
                                    break 'fail;
                                }
                                let prev = byte(str, s - 1);
                                if prev != c {
                                    if UTF8 && prev & 0xc0 == 0x80 {
                                        let p = enc.left_adjust_char_head(str, 0, s - 1);
                                        if byte(str, p) != c {
                                            break 'fail;
                                        }
                                        s = p + 1;
                                    } else {
                                        break 'fail;
                                    }
                                }
                                i += 4;
                                continue;
                            }
                            if MODE >= Mode::ALL {
                                back!(MARK, *id as u32, s as u32, 0, 1);
                                i += 1;
                            } else if MODE == Mode::SOME {
                                if let Some((is_set, to)) = condition(ops, i, mem) {
                                    others += u64::from(!is_set);
                                    i = to;
                                    continue;
                                }
                                marks[*id as usize] = s;
                                ways.mark(*id as usize);
                                i += 1;
                            } else {
                                marks[*id as usize] = s;
                                i += 1;
                            }
                        }
                        Op::CutToMark { id, restore_pos } if MODE >= Mode::ALL => {
                            let Some(at) = cut(back_slice!(), &mut n_back, *id as u32) else {
                                return LEFT;
                            };
                            if *restore_pos {
                                s = at;
                            }
                            i += 1;
                        }
                        Op::PopToMark { id } if MODE >= Mode::ALL => loop {
                            let Some(k) = n_back.checked_sub(1) else {
                                return LEFT;
                            };
                            n_back = k;
                            let e = back_slice!()[k];
                            if e.kind == MARK && e.a == *id as u32 {
                                i += 1;
                                break;
                            }
                            undo(&e, mem, &mut counts, &mut calls);
                        },
                        Op::EmptyCheckStart { mem } if MODE >= Mode::ALL => {
                            back!(EMPTY, *mem as u32, s as u32, 0, 1);
                            i += 1;
                        }
                        Op::EmptyCheckEnd { mem } if MODE >= Mode::ALL => {
                            let id = *mem as u32;
                            let mut down = back_slice!()[..n_back].iter().rev();
                            let Some(e) = down.find(|e| e.kind == EMPTY && e.a == id) else {
                                return LEFT;
                            };
                            // an empty loop skips the next operation
                            i += if e.b as usize == s { 2 } else { 1 };
                        }
                        Op::SaveVal { .. } if MODE >= Mode::ALL => {
                            back!(KEEP, 0, s as u32, 0, 1);
                            i += 1;
                        }
                        Op::UpdateVar { .. } if MODE >= Mode::ALL => {
                            // a failure does not restore it
                            if let Some(e) = back_slice!()[..n_back]
                                .iter()
                                .rev()
                                .find(|e| e.kind == KEEP)
                            {
                                keep = e.b as usize;
                            }
                            i += 1;
                        }
                        Op::SaveVal { .. } if MODE == Mode::NONE => {
                            keep = s;
                            i += 1;
                        }
                        Op::UpdateVar { .. } if MODE == Mode::NONE => {
                            i += 1;
                        }
                        Op::CutToMark { id, restore_pos } if MODE == Mode::NONE => {
                            if *restore_pos {
                                s = marks[*id as usize];
                            }
                            i += 1;
                        }
                        Op::CutToMark { id, restore_pos } if MODE == Mode::SOME => {
                            if *restore_pos {
                                s = marks[*id as usize];
                            }
                            ways.cut(*id as usize);
                            i += 1;
                        }
                        // of a negative look ahead or behind that has matched
                        Op::PopToMark { id } if MODE == Mode::SOME => {
                            ways.cut(*id as usize);
                            i += 1;
                        }
                        Op::Fail => break 'fail,
                        // The `ALT` of a possessive loop or of a look ahead. In a look behind, where what comes
                        // before it is a `Fail`, it is the mark.
                        Op::Pop => {
                            if MODE >= Mode::ALL {
                                n_back = n_back.saturating_sub(1);
                            } else if MODE == Mode::SOME && !matches!(ops[i - 1], Op::Fail) {
                                ways.n = ways.n.saturating_sub(1);
                                ways.before_count = ways.before_count.min(ways.n);
                            }
                            i += 1;
                        }
                        Op::StepBackStart { initial, .. } => {
                            if *initial != 0 {
                                if *initial == 1
                                    && s > 0
                                    && (!UTF8 || byte(str, s - 1) & 0xc0 != 0x80)
                                {
                                    s -= 1;
                                } else {
                                    match onigenc_step_back(enc, str, 0, s, *initial as i32) {
                                        Some(p) => s = p,
                                        None => break 'fail,
                                    }
                                }
                            }
                            i += 1;
                        }

                        Op::CClassMixNot { bs, .. } if s < end && byte(str, s) < 0x80 => {
                            let takes = !bitset_at(bs, u32::from(byte(str, s)));
                            step!(takes.then_some(s + 1), Next::default());
                        }
                        Op::NoWord if s < end && byte(str, s) < 0x80 => {
                            step!(
                                (!ascii_word(byte(str, s))).then_some(s + 1),
                                Next::default()
                            );
                        }
                        Op::CClassMbNot { .. }
                        | Op::CClassMixNot { .. }
                        | Op::WordAscii
                        | Op::NoWord
                        | Op::NoWordAscii
                        | Op::WordBegin { .. }
                        | Op::WordEnd { .. } => step!(step(op, enc, str, s, end), Next::default()),

                        _ => return LEFT,
                    }
                }
            }

            // Single `'fail` handler: an operation failed, so backtrack or end the attempt.
            if MODE >= Mode::ALL {
                let found = loop {
                    let prev = n_back;
                    let hit_far = loop {
                        let Some(k) = n_back.checked_sub(1) else {
                            break None;
                        };
                        let Some(e) = back_slice!().get_mut(k) else {
                            break None;
                        };
                        if e.kind == ALT {
                            n_back = k;
                            others += 1;
                            break Some(Some((e.a as usize, e.b as usize)));
                        }
                        match e.kind & KIND {
                            FAILED if MODE == Mode::KNOWN => {
                                n_back = k;
                                break Some(None);
                            }
                            RUN => {
                                n_back = k;
                                let op_idx = e.a as usize;
                                let Some((addr, follow)) = loop_at(reg, op_idx) else {
                                    break Some(None);
                                };
                                let (lo, hi) = (e.b as usize, e.c as usize);
                                let place = if hi < end
                                    && follow.then == 0
                                    && bitset_at(&follow.set, u32::from(str[hi]))
                                {
                                    Some(hi)
                                } else {
                                    last_place_apart(reg, follow, str, lo, hi, end)
                                };
                                let passed = place.map_or(hi - lo + 1, |p| hi - p) as u64;
                                if MODE != Mode::KNOWN {
                                    others += passed;
                                } else if op_idx < known.from {
                                    prefix_returns += passed;
                                }
                                let Some(p) = place else {
                                    if follow.mem_end != 0 {
                                        mem[follow.mem_end as usize][1] = lo;
                                    }
                                    continue;
                                };
                                others += 1;
                                if p > lo {
                                    e.c = (p - 1) as u32;
                                    n_back = k + 1;
                                }
                                break Some(Some((op_idx.wrapping_add_signed(addr as isize), p)));
                            }
                            RUN_CHARS | PEEK => break None,
                            _ => {
                                n_back = k;
                                undo(e, mem, &mut counts, &mut calls);
                            }
                        }
                    };
                    let found = match hit_far {
                        Some(found) => found,
                        None if n_back == 0 => None,
                        None => {
                            let at = Way {
                                n_back,
                                others,
                                from: known.from,
                                prefix_returns,
                            };
                            let (found, way) = go_back_far::<MODE>(
                                reg,
                                str,
                                mem,
                                &mut counts,
                                &mut calls,
                                back_slice!(),
                                at,
                            );
                            (n_back, others) = (way.n_back, way.others);
                            prefix_returns = way.prefix_returns;
                            found
                        }
                    };
                    if MODE == Mode::ALL {
                        break found;
                    }
                    // Only mark `FAILED` when an entry was actually popped.
                    if let (Mode::KNOWN, None, true) = (MODE, found, n_back < prev) {
                        let e = work_back[n_back];
                        if e.kind == FAILED {
                            n_failed -= 1;
                            debug_assert!(n_failed <= n_back);
                            if PER_ATTEMPT {
                                let delta = if e.c < u32::MAX {
                                    c_retries.saturating_sub(u64::from(e.c))
                                } else {
                                    0
                                };
                                known.mark_failed_cost(e.a as usize, e.b as usize, delta);
                            } else {
                                known.mark_failed(e.a as usize, e.b as usize);
                            }
                            continue;
                        }
                    }
                    break found;
                };
                let Some(to) = found else {
                    break 'run longest;
                };
                if MODE == Mode::KNOWN {
                    // What is before `known.from` comes to the same places again and again. There it
                    // fails at once, but C goes on from each, so these count as well.
                    if to.0 < known.from || known.from != 0 && known.is_failed(to.0, to.1) {
                        prefix_returns += 1;
                    }
                    if prefix_returns > retry_limit {
                        return retry_err();
                    }
                    if PER_ATTEMPT {
                        c_retries = c_retries.saturating_add(1);
                        check_c_retries!();
                        if bounds.retry_limit_in_search != 0
                            && light.search_retries.saturating_add(others)
                                > bounds.retry_limit_in_search
                        {
                            return ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER as isize;
                        }
                    }
                    before = usize::MAX;
                } else {
                    returns += 1;
                    if others > retry_limit {
                        return if reg.known_from().is_some() {
                            OFTEN
                        } else {
                            retry_err()
                        };
                    }
                    if returns > MOST_RETURNS {
                        if reg.known_from().is_some() {
                            return OFTEN;
                        }
                        if returns > MOST_RETURNS_UNMEMOIZABLE {
                            return LEFT;
                        }
                    }
                }
                (i, s) = to;
                continue 'run;
            }
            if MODE == Mode::NONE || ways.n == 0 {
                break 'run ONIG_MISMATCH as isize;
            }
            ways.n -= 1;
            i = ways.to[ways.n];
            s = ways.s;
            if ways.n < ways.before_count {
                let [id, n] = ways.count;
                counts[id] = n as u32;
                ways.before_count = 0;
            }
            others += 1;
            if others > retry_limit {
                return retry_err();
            }
        };

        if MODE == Mode::KNOWN {
            if PER_ATTEMPT {
                light.per_attempt_work = light.per_attempt_work.saturating_add(others);
            }
            if bounds.retry_limit_in_search != 0 {
                let retries = if PER_ATTEMPT {
                    c_retries.max(others)
                } else {
                    prefix_returns
                };
                light.search_retries = light.search_retries.saturating_add(retries);
            }
            return r;
        }
        if MODE >= Mode::SOME && others != 0 {
            if bounds.retry_limit_in_search != 0 {
                light.search_retries = light.search_retries.saturating_add(others);
            }
            if others > retry_limit {
                return if MODE == Mode::ALL && reg.known_from().is_some() {
                    OFTEN
                } else {
                    retry_err()
                };
            }
        }
        if let (true, true, Some(more)) = (MORE, r == ONIG_MISMATCH as isize, more) {
            let next = start + enc.mbc_enc_len(str, start);
            let is_start = match &more.starts {
                Some(first) => !first.of_line && str.get(next..).is_some_and(|t| first.is_at(t)),
                None => true,
            };
            if is_start
                && (next < more.until.get()
                    || next < more.until_by_map && is_by_map(reg, str, next))
            {
                start = next;
                more.at.set(next);
                continue 'places;
            }
        }
        return r;
    }
}

/// Whether the optimization finds a start at `s` with the first byte that it looks at, and there are
/// only ASCII characters up to it.
#[inline(always)]
fn is_by_map(reg: &Regex, str: &[u8], s: usize) -> bool {
    match str.get(s..=s + reg.dist_min as usize) {
        Some(t @ [.., c]) => t.iter().all(|&c| c < 0x80) && bitset_at(&reg.map_set, u32::from(*c)),
        _ => false,
    }
}

/// Whether the character before `s` is the one that a loop has taken that has come to `s`: it ends
/// there, and none that starts before it reaches into it.
#[inline(never)]
fn is_clean_before(enc: Encoding, str: &[u8], s: usize) -> bool {
    if s == 0 || enc != Encoding::Utf8 {
        return true;
    }
    // one that is cut off goes past the end
    let Some(&c) = str.get(s - 1) else {
        return false;
    };
    let p = if c < 0x80 { s - 1 } else { char_before(str, s) };
    (c < 0x80 || s - p > 1 && p + enc.mbc_enc_len(str, p) == s)
        && (p.saturating_sub(MOST_BYTES - 1)..p)
            .all(|q| str[q] < 0xc0 || q + enc.mbc_enc_len(str, q) <= p)
}

/// Whether the 8 bytes before `s` are ASCII, which is enough for `is_clean_before`.
#[inline(always)]
fn is_ascii_before(str: &[u8], s: usize) -> bool {
    str.get(..s)
        .and_then(|t| t.last_chunk())
        .is_some_and(|t| u64::from_ne_bytes(*t) & 0x8080_8080_8080_8080 == 0)
}

/// The length of the longest character of UTF-8, as C takes it.
const MOST_BYTES: usize = 6;

/// Undoes what an entry stands for that is no place to go back to.
#[inline(always)]
fn undo(e: &Back, mem: &mut [[usize; 2]], counts: &mut [u32; MOST_REPEATS], calls: &mut Calls) {
    match e.kind & KIND {
        START | END | RESTORE => {
            mem[(e.kind >> KIND_BITS) as usize] = [decode_pos(e.b), decode_pos(e.c)];
        }
        CALL => {
            calls.last = decode_pos(e.b);
            calls.depth -= 1;
        }
        RETURN => {
            calls.last = decode_pos(e.b);
            calls.depth += 1;
        }
        COUNT => counts[e.a as usize] = e.b,
        _ => {}
    }
}

/// The groups that the way on of a `PushLazy` leaves behind that has failed at `s`.
#[inline(always)]
fn lazy_groups(lazy: &Lazy, mem: &mut [[usize; 2]], counts: &[u32; MOST_REPEATS], s: usize) {
    if lazy.first.mem_end != 0 {
        mem[lazy.first.mem_end as usize][1] = s;
    }
    if lazy.mem_start != 0 {
        let is_set = match lazy.if_below {
            Some((id, n)) => i64::from(counts[id as usize]) + 1 < i64::from(n),
            None => true,
        };
        if is_set {
            mem[lazy.mem_start as usize][0] = s;
        }
    }
}

/// The first place from `s` on with a byte of `stop`, or the end.
#[inline(always)]
fn skip_to(stop: &BitSet, str: &[u8], mut s: usize) -> usize {
    /// So many are looked at one at a time.
    const NEAR: usize = 8;

    let near = str.len().min(s + NEAR);
    while s < near {
        if bitset_at(stop, u32::from(byte(str, s))) {
            return s;
        }
        s += 1;
    }
    match str.get(s..) {
        Some(rest) if !rest.is_empty() => s + find_lazy_ascii_stop(stop, rest),
        _ => s,
    }
}

/// `can_go_on`, which `run` has no registers for.
#[inline(never)]
fn can_go_on_from(reg: &Regex, first: &Follow, str: &[u8], s: usize) -> bool {
    can_go_on(reg, first, str, s, str.len())
}

/// `skip_to` where two characters tell whether what comes after the loop can start, from where the
/// first one can.
#[inline(never)]
fn skip_to_two(reg: &Regex, lazy: &Lazy, str: &[u8], mut s: usize) -> usize {
    const NEAR: usize = 8;
    /// The first block that is looked through at once.
    const BLOCK: usize = 64;

    let Some(then) = second(reg, &lazy.first) else {
        return s;
    };

    let near = str.len().min(s + NEAR);
    while s < near {
        let c = u32::from(byte(str, s));
        if !bitset_at(&lazy.takes, c)
            || c >= 0x80
            || bitset_at(&lazy.first.set, c)
                && str
                    .get(s + 1)
                    .is_none_or(|&c| bitset_at(then, u32::from(c)))
        {
            return s;
        }
        s += 1;
    }
    let mut not_taken = lazy.takes.map(|w| !w);
    not_taken[4..].fill(0);
    let mut len = BLOCK;
    while let Some(rest) = str.get(s..).filter(|rest| rest.len() > 1) {
        let block = &rest[..rest.len().min(len)];
        let pair = crate::simd::find_pair(&lazy.stop, then, block);
        // the last byte only as the one that comes after another
        let n = pair.unwrap_or(block.len() - 1);
        // where a character is not taken it does not matter which one comes after it
        if let Some(n) = crate::simd::find(&not_taken, &block[..n]) {
            return s + n;
        }
        s += n;
        if pair.is_some() {
            return s;
        }
        len = len.saturating_mul(2);
    }
    s
}

/// Of the loop at `i`: where it goes on, and by what.
#[inline(always)]
fn loop_at(reg: &Regex, i: usize) -> Option<(i32, &Follow)> {
    Some(match reg.ops.get(i)? {
        Op::PushLoop { addr, follow } | Op::PushOrJumpLoop { addr, follow, .. } => (*addr, follow),
        Op::AnyCharStar { follow } | Op::AnyCharMlStar { follow } => (1, follow),
        Op::RepeatOne { addr, follow, .. } => (*addr, follow),
        _ => return None,
    })
}

/// How far `run` has come, of what a failure changes.
#[derive(Clone, Copy)]
struct Way {
    n_back: usize,
    others: u64,
    /// For `Mode::KNOWN`: `Known::from`, and what has been gone back to before it.
    from: usize,
    prefix_returns: u64,
}

/// `go_back`, for entries of all kinds. `at` is passed by value, so that it need not be in memory in `run`.
#[allow(clippy::too_many_arguments)] // as above
#[inline(never)]
fn go_back_far<const MODE: u8>(
    reg: &Regex,
    str: &[u8],
    mem: &mut [[usize; 2]],
    counts: &mut [u32; MOST_REPEATS],
    calls: &mut Calls,
    back: &mut [Back],
    mut at: Way,
) -> (Option<(usize, usize)>, Way) {
    let found = go_back_to::<MODE>(reg, str, mem, counts, calls, back, &mut at);
    (found, at)
}

#[allow(clippy::too_many_arguments)] // as above
#[inline(always)]
fn go_back_to<const MODE: u8>(
    reg: &Regex,
    str: &[u8],
    mem: &mut [[usize; 2]],
    counts: &mut [u32; MOST_REPEATS],
    calls: &mut Calls,
    back: &mut [Back],
    at: &mut Way,
) -> Option<(usize, usize)> {
    let Way {
        n_back,
        others,
        from,
        prefix_returns,
    } = at;
    loop {
        let k = n_back.checked_sub(1)?;
        let e = back.get_mut(k)?;
        *n_back = k;
        // the one there is most of
        if e.kind == ALT {
            *others += 1;
            return Some((e.a as usize, e.b as usize));
        }
        match e.kind & KIND {
            // `run` sees to it
            FAILED => return None,
            RUN | RUN_CHARS => {
                let op_idx = e.a as usize;
                let (addr, follow) = loop_at(reg, op_idx)?;
                let (lo, hi) = (e.b as usize, e.c as usize);
                let (place, passed) = if e.kind == RUN {
                    let place = last_place_apart(reg, follow, str, lo, hi, str.len());
                    (place, place.map_or(hi - lo + 1, |p| hi - p))
                } else {
                    last_char(reg, follow, str, lo, hi, str.len())
                };
                if MODE != Mode::KNOWN {
                    *others += passed as u64;
                } else if op_idx < *from {
                    *prefix_returns += passed as u64;
                }
                let Some(p) = place else {
                    // what the last failure leaves
                    if follow.mem_end != 0 {
                        mem[follow.mem_end as usize][1] = lo;
                    }
                    continue;
                };
                *others += 1;
                if p > lo {
                    e.c = if e.kind == RUN {
                        (p - 1) as u32
                    } else {
                        char_before(str, p) as u32
                    };
                    *n_back = k + 1;
                }
                return Some((op_idx.wrapping_add_signed(addr as isize), p));
            }
            PEEK => {
                let (p, left) = (e.c as usize, e.kind >> KIND_BITS);
                *others += 1;
                if left != 0 {
                    e.kind -= 1 << KIND_BITS;
                    let lo = e.b as usize;
                    e.c = (lo + last_byte(byte(str, p), str.get(lo..p)?)?) as u32;
                    *n_back = k + 1;
                }
                return Some((e.a as usize, p));
            }
            _ => undo(e, mem, counts, calls),
        }
    }
}

/// The last place of `c`.
#[inline]
fn last_byte(c: u8, str: &[u8]) -> Option<usize> {
    if str.len() >= 16 {
        crate::simd::rfind_byte(c, str)
    } else {
        str.iter().rposition(|&d| d == c)
    }
}

/// Decision for `Op::AnyChar(Ml)StarPeekNext` in `Mode::ALL` (and `Mode::KNOWN` before `from`).
enum PeekStep {
    Fail,
    Left,
    Go {
        next_s: usize,
        skipped: u64,
    },
    GoPush {
        next_s: usize,
        kind: u32,
        b: u32,
        c: u32,
        skipped: u64,
    },
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn peek_next_step(
    reg: &Regex,
    ops: &[Op],
    i: usize,
    enc: Encoding,
    ml: bool,
    str: &[u8],
    s: usize,
    c: u8,
) -> PeekStep {
    let end = str.len();
    let PeekRun {
        e,
        times,
        last,
        can_back,
    } = peek_run(enc, ml, str, s, c);
    if times == 0 {
        return if e < end {
            PeekStep::Fail
        } else {
            PeekStep::Go {
                next_s: e,
                skipped: 0,
            }
        };
    }
    let sure_end_match = reg.options & ONIG_OPTION_FIND_LONGEST == 0
        && (matches!(
            ops.get(i + 1..),
            Some([Op::Str1 { c: d, next }, Op::End, ..])
                if *d == c && *next == Next::default()
        ) || matches!(
            ops.get(i + 1..),
            Some([
                Op::MemEnd { next: mn, .. },
                Op::Str1 { c: d, next },
                Op::End,
                ..
            ]) if *d == c && *next == Next::default() && *mn == Next::default()
        ));
    if sure_end_match {
        return PeekStep::Go {
            next_s: last,
            skipped: 1,
        };
    }
    if times == 1 {
        return if e < end {
            PeekStep::Go {
                next_s: last,
                skipped: 1,
            }
        } else {
            PeekStep::GoPush {
                next_s: e,
                kind: ALT,
                b: last as u32,
                c: 0,
                skipped: 0,
            }
        };
    }
    if !can_back || times >= 1 << (u32::BITS - KIND_BITS) {
        return PeekStep::Left;
    }
    if e < end {
        let Some(prev_off) = last_byte(c, &str[s..last]) else {
            return PeekStep::Left;
        };
        let left = times - 1;
        return if left == 1 {
            PeekStep::GoPush {
                next_s: last,
                kind: ALT,
                b: (s + prev_off) as u32,
                c: 0,
                skipped: 1,
            }
        } else {
            PeekStep::GoPush {
                next_s: last,
                kind: PEEK | (left as u32 - 1) << KIND_BITS,
                b: s as u32,
                c: (s + prev_off) as u32,
                skipped: 1,
            }
        };
    }
    PeekStep::GoPush {
        next_s: e,
        kind: PEEK | (times as u32 - 1) << KIND_BITS,
        b: s as u32,
        c: last as u32,
        skipped: 0,
    }
}

/// Outcome of a single-pass `AnyChar(Ml)StarPeekNext` or `PushIfPeekNextLoop` scan from `s`.
pub(super) struct PeekRun {
    /// Position where the loop stopped (`<= right_range`).
    pub(super) e: usize,
    /// Number of visited character starts whose first byte is `c` (including `e` if `e < end`).
    pub(super) times: usize,
    /// Position of the last such character start (valid when `times > 0`).
    pub(super) last: usize,
    /// Whether every byte equal to `c` in `str[s..last]` is a visited character start, so `PEEK`
    /// or `find_byte` can safely reconstruct all pushed positions.
    pub(super) can_back: bool,
}

#[inline(never)]
pub(super) fn peek_run(enc: Encoding, ml: bool, str: &[u8], s: usize, c: u8) -> PeekRun {
    if enc == Encoding::Utf8 {
        let stop = if ml { None } else { Some(b'\n') };
        peek_run_utf8_stop(str, s, c, stop, true, 0, 0)
    } else if ml {
        peek_run_ascii::<true>(str, s, c)
    } else {
        peek_run_ascii::<false>(str, s, c)
    }
}

/// Single-pass SIMD scan for `PushIfPeekNextLoop { disjoint: false }` when `right_range <= str.len()`.
/// Returns `None` for bodies that require the scalar fallback.
#[inline(never)]
pub(super) fn peek_body_run(
    body: &Op,
    enc: Encoding,
    str: &[u8],
    s: usize,
    right_range: usize,
    c: u8,
) -> Option<PeekRun> {
    let hay = &str[..right_range];
    let e = match body {
        Op::Str1 { c: d, .. } => {
            let e = skip_byte(*d, hay, s, right_range);
            let looked_at = hay.get(s..right_range.min(e + 1)).unwrap_or_default();
            let (times, last) = crate::simd::count_and_last_byte(c, looked_at);
            return Some(PeekRun {
                e,
                times,
                last: last.map_or(0, |off| s + off),
                can_back: true,
            });
        }
        _ => {
            let (set, invert) = ascii_of(body)?;
            skip_ascii(set, invert, hay, s, right_range)
        }
    };
    if e >= right_range || byte(hay, e) < 0x80 {
        let looked_at = hay.get(s..right_range.min(e + 1)).unwrap_or_default();
        let (times, last) = crate::simd::count_and_last_byte(c, looked_at);
        return Some(PeekRun {
            e,
            times,
            last: last.map_or(0, |off| s + off),
            can_back: true,
        });
    }
    if enc != Encoding::Utf8 || c & 0xc0 == 0x80 {
        return None;
    }
    let (stop, is_any) = match body {
        Op::AnyChar => (Some(b'\n'), true),
        Op::AnyCharMl => (None, true),
        Op::CClassNot { bs, .. } if *bs == [0; BITSET_REAL_SIZE] => (None, false),
        Op::CClassNot { bs, .. } => (Some(only_byte(bs).filter(|&b| b < 0x80)?), false),
        _ => return None,
    };
    let (t0, l0) = if c < 0x80 && e > s {
        crate::simd::count_and_last_byte(c, &hay[s..e])
    } else {
        (0, None)
    };
    Some(peek_run_utf8_stop(
        hay,
        e,
        c,
        stop,
        is_any,
        t0,
        l0.map_or(0, |off| s + off),
    ))
}

#[inline(always)]
fn peek_run_utf8_stop(
    str: &[u8],
    s: usize,
    c: u8,
    stop: Option<u8>,
    is_any: bool,
    prior_times: usize,
    prior_last: usize,
) -> PeekRun {
    /// What is left is worth another scan from here on: more than the last scan can have left of
    /// well-formed text, which is less than a 64-byte block and a character.
    const AGAIN: usize = 68;
    /// So many bytes are looked at one at a time where a scan has stopped: the first number, and twice
    /// as many after each scan that has not come as far as that, up to the second.
    const STEP: usize = 32;
    const MOST: usize = 1024;

    let end = str.len();
    let mut times = 0;
    let mut last = prior_last;
    let is_trail = c & 0xc0 == 0x80;
    // whether there may be a `c` that no character starts with
    let mut is_hidden = false;

    let mut p = s;
    let mut step = STEP;
    'scan: while p < end {
        let rest = &str[p..];
        let mut done = 0;
        if rest.len() >= 16 {
            done = if is_trail {
                let (done, count) = crate::simd::scan_utf8_any(rest, stop);
                is_hidden |= count != done;
                done
            } else {
                let (done, count, found) = crate::simd::scan_utf8_peek(rest, c, stop);
                times += count;
                if let Some(pos) = found {
                    last = p + pos;
                }
                done
            };
            p += done;
        }
        // It has stopped at the end, at `stop`, or at what is not well-formed. After the last there
        // can be a long way to go. The loop has one bound only, as each byte comes through here.
        let near = if end - p < AGAIN {
            end
        } else {
            step = if done >= STEP {
                STEP
            } else {
                MOST.min(2 * step)
            };
            end.min(p + step)
        };
        while p < near {
            let b = byte(str, p);
            if b == c {
                times += 1;
                last = p;
            }
            if b < 0x80 {
                if Some(b) == stop {
                    break 'scan;
                }
                p += 1;
                continue;
            }
            let len = match str[p..end] {
                [0xc0..=0xdf, 0x80..=0xbf, ..] => 2,
                [0xe0..=0xef, 0x80..=0xbf, 0x80..=0xbf, ..] => 3,
                [0xf0..=0xf4, 0x80..=0xbf, 0x80..=0xbf, 0x80..=0xbf, ..] => 4,
                _ => {
                    let len = crate::enc::utf8::mbc_enc_len(b);
                    if is_any && p + len > end {
                        break 'scan;
                    }
                    is_hidden |= len > 1;
                    p += len;
                    continue;
                }
            };
            is_hidden |= is_trail;
            p += len;
        }
    }
    let total = prior_times + times;
    let can_back = total <= 1 || times == 0 || !is_hidden;
    PeekRun {
        e: p,
        times: total,
        last,
        can_back,
    }
}

#[inline(always)]
fn peek_run_ascii<const ML: bool>(str: &[u8], s: usize, c: u8) -> PeekRun {
    let end = str.len();
    let rest = str.get(s..).unwrap_or_default();
    let e = if ML {
        end
    } else {
        match crate::simd::find_byte(b'\n', rest) {
            Some(off) => s + off,
            None => end,
        }
    };
    let looked_at = str.get(s..end.min(e + 1)).unwrap_or_default();
    let (times, last) = crate::simd::count_and_last_byte(c, looked_at);
    PeekRun {
        e,
        times,
        last: last.map_or(0, |off| s + off),
        can_back: true,
    }
}

/// The step of an operation that takes one character.
#[inline]
pub(super) fn step_one(body: &Op, enc: Encoding, str: &[u8], s: usize) -> Option<usize> {
    if s >= str.len() {
        return None;
    }
    let c = byte(str, s);
    if c < 0x80 {
        if let Op::Str1 { c: d, .. } = body {
            return (c == *d).then_some(s + 1);
        }
        let (set, invert) = ascii_of(body)?;
        return ((set[usize::from(c >> 5)] ^ invert) & 1 << (c & 0x1f) != 0).then_some(s + 1);
    }
    match body {
        Op::Str1 { c: d, .. } => (c == *d).then_some(s + 1),
        _ => step_other(body, enc, str, s, str.len()),
    }
}

/// Up to where `body` can be repeated from `s` on, how often, and whether every character
/// consumed is structurally clean UTF-8 (or ASCII) so `char_before` finds its starts.
#[inline(always)]
fn body_run(body: Option<&Op>, enc: Encoding, str: &[u8], s: usize) -> (usize, usize, bool) {
    match body {
        Some(Op::Str1 { c, .. }) => {
            let e = skip_byte(*c, str, s, str.len());
            (e, e - s, true)
        }
        Some(body) => match ascii_of(body) {
            Some(ascii) => run_of(body, ascii, enc, str, s),
            None => (s, 0, true),
        },
        None => (s, 0, true),
    }
}

/// The same, for an operation that takes the ASCII characters `ascii`, as of `ascii_of`.
#[inline(always)]
fn run_of(
    body: &Op,
    ascii: (&Ascii, u32),
    enc: Encoding,
    str: &[u8],
    s: usize,
) -> (usize, usize, bool) {
    let e = skip_ascii(ascii.0, ascii.1, str, s, str.len());
    if e < str.len() && byte(str, e) >= 0x80 {
        run_on(body, ascii, enc, str, e, e - s)
    } else {
        (e, e - s, true)
    }
}

/// `run_of` from the first character that is not ASCII, after `n` that are.
#[inline(never)]
fn run_on(
    body: &Op,
    (set, invert): (&Ascii, u32),
    enc: Encoding,
    str: &[u8],
    mut s: usize,
    mut n: usize,
) -> (usize, usize, bool) {
    let end = str.len();
    let mut clean = true;
    loop {
        let (e, more) = chars(body, enc, str, s, end);
        (s, n) = (e, n + more);
        if s >= end || byte(str, s) < 0x80 {
            return (s, n, clean);
        }
        // not well-formed, or not one that it takes
        let next = match body {
            Op::AnyCharStar { .. } | Op::AnyCharMlStar { .. } => {
                Some(s + enc.mbc_enc_len(str, s)).filter(|&e| e <= end)
            }
            _ => step_other(body, enc, str, s, end),
        };
        let Some(next) = next else {
            return (s, n, clean);
        };
        clean = false;
        let e = skip_ascii(set, invert, str, next, end);
        n += 1 + e.saturating_sub(next);
        s = e.max(next);
        if s >= end || byte(str, s) < 0x80 {
            return (s, n, clean);
        }
    }
}

/// Out-of-line `Op::RepeatOneNg` execution for `Mode::ALL` in `one_pass::run`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn repeat_one_ng_light(
    reg: &Regex,
    body: &Op,
    follow: &Follow,
    enc: Encoding,
    str: &[u8],
    s: usize,
    lower: usize,
    upper: usize,
    limit: usize,
) -> (usize, usize, usize, bool) {
    let (e, n_lo) = up_to(Some(body), lower, enc, str, s);
    if n_lo < lower {
        return (e, n_lo, 0, false);
    }
    if lower == upper {
        return (e, lower, 0, true);
    }
    repeat_inc_ng_light(reg, body, follow, enc, str, e, lower, upper, limit)
}

/// Out-of-line `Op::RepeatIncNg` lazy scan for `Mode::ALL` in `one_pass::run`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn repeat_inc_ng_light(
    reg: &Regex,
    body: &Op,
    follow: &Follow,
    enc: Encoding,
    str: &[u8],
    s: usize,
    n: usize,
    upper: usize,
    limit: usize,
) -> (usize, usize, usize, bool) {
    let end = str.len();
    let max_steps = (upper - n).min(limit);
    let (new_s, steps, can_exit) = lazy_repeat_scan(reg, body, follow, enc, str, s, end, max_steps);
    let fails = steps + usize::from(!can_exit);
    let total = n + steps;
    if can_exit
        && total == upper
        && follow.mem_end == 0
        && follow.fails == 1
        && !can_be_at_follow(reg, follow, str, new_s, end)
    {
        return (new_s, total, fails, false);
    }
    (new_s, total, fails, can_exit)
}

/// `body_run`, but `most` times at the most.
#[inline(always)]
fn up_to(body: Option<&Op>, most: usize, enc: Encoding, str: &[u8], s: usize) -> (usize, usize) {
    let Some(body) = body else {
        return (s, 0);
    };
    let end = s + most.min(str.len() - s.min(str.len()));
    let mut e = match body {
        Op::Str1 { c, .. } => skip_byte(*c, str, s, end),
        _ => match ascii_of(body) {
            Some((set, invert)) => skip_ascii(set, invert, str, s, end),
            None => s,
        },
    };
    let mut n = e - s;
    if e < end && byte(str, e) >= 0x80 {
        while n < most {
            let Some(next) = step_one(body, enc, str, e) else {
                break;
            };
            (e, n) = (next, n + 1);
        }
    }
    (e, n)
}

/// The groups of a match, to the region.
pub(super) fn put_groups(region: &mut RegionRef<'_>, mem: &[[usize; 2]]) {
    let to = region.beg[1..].iter_mut().zip(&mut region.end[1..]);
    for ((beg, end), at) in to.zip(&mem[1..]) {
        if at[1] != INVALID {
            (*beg, *end) = (at[0] as isize, at[1] as isize);
        }
    }
}

/// The groups of a match, to the region, when `OnePass::all_groups_set()` proves every group
/// `1..=num_mem` was written with non-`INVALID` positions.
#[inline]
pub(super) fn put_groups_all(region: &mut RegionRef<'_>, mem: &[[usize; 2]]) {
    let len = mem.len().saturating_sub(1);
    let (Some(begs), Some(ends), Some(src)) = (
        region.beg.get_mut(1..1 + len),
        region.end.get_mut(1..1 + len),
        mem.get(1..1 + len),
    ) else {
        return;
    };
    for i in 0..len {
        let at = src[i];
        debug_assert!(at[0] != INVALID && at[1] != INVALID);
        begs[i] = at[0] as isize;
        ends[i] = at[1] as isize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_pos_roundtrip_and_invalid() {
        for pos in [
            0usize,
            1,
            123_456,
            MAX_BACK_POS,
            MAX_BACK_POS + MOST_BYTES,
            INVALID,
        ] {
            assert_eq!(decode_pos(pos as u32), pos);
        }
    }

    #[test]
    fn grow_back_slot_enforces_limits_and_chunks() {
        let mut back = Vec::new();
        let prefix = [Back {
            kind: ALT,
            a: 7,
            b: 11,
            c: 13,
        }; 3];
        let slice = grow_back_from(&mut back, &prefix, 3, 10).unwrap();
        assert_eq!(slice.len(), 10);
        assert_eq!(slice[2].a, 7);
        assert_eq!(slice[2].b, 11);
        assert_eq!(
            grow_back_from(&mut back, &[], 10, 10).unwrap_err(),
            ONIGERR_MATCH_STACK_LIMIT_OVER as isize
        );
        assert_eq!(
            grow_back_from(&mut back, &[], i32::MAX as usize, usize::MAX).unwrap_err(),
            LEFT
        );
        // Chunked growth caps each fill step at MAX_BACK_FILL_STEP.
        back.resize(MAX_BACK_FILL_STEP * 2, Back::default());
        let len_before = back.len();
        assert!(grow_back_from(&mut back, &[], len_before, usize::MAX).is_ok());
        assert_eq!(back.len(), len_before + MAX_BACK_FILL_STEP);
    }

    /// `peek_run_utf8_stop` against going from character to character, in texts with so much that is not
    /// well-formed that the scan starts again soon, late or never.
    #[test]
    fn peek_run_finds_what_a_walk_does() {
        const PIECES: [&[u8]; 14] = [
            b"a",
            b"x",
            b"x",
            b"\n",
            b"\xc3\xa9",
            b"\xe3\x81\x82",
            b"\xf0\x9f\x98\x80",
            b"\xff",
            b"\x80",
            b"\xc3",
            b"\xe3x",
            b"\xf0\x9fx",
            b"\xc1\x81",
            b"\xf5",
        ];
        let mut x = 7u32;
        let mut next = |n: usize| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (x >> 16) as usize % n
        };
        for _ in 0..if cfg!(miri) { 20 } else { 30_000 } {
            let mut str = Vec::new();
            for _ in 0..next(12) {
                let piece = PIECES[next(PIECES.len())];
                let n = [1, 1, 3, 20, 60][next(5)];
                (0..1 + next(n)).for_each(|_| str.extend_from_slice(piece));
            }
            let c = [b'x', b'a', b'\n', 0xc3, 0xe3, 0xff, 0x80, 0x81][next(8)];
            let stop = [None, Some(b'\n')][next(2)];
            let is_any = next(2) == 0;
            let start = next(str.len() + 1);
            // what was found before `start`, in ASCII
            let before = next(3);
            let run = peek_run_utf8_stop(&str, start, c, stop, is_any, before, 12345);

            let mut at = Vec::new();
            let mut can_hide = false;
            let mut p = start;
            while p < str.len() {
                if str[p] == c {
                    at.push(p);
                }
                let len = Encoding::Utf8.mbc_enc_len(&str, p);
                if Some(str[p]) == stop || is_any && p + len > str.len() {
                    break;
                }
                let is_whole = len > 1
                    && str
                        .get(p + 1..p + len)
                        .is_some_and(|t| t.iter().all(|b| b & 0xc0 == 0x80));
                can_hide |= len > 1 && (!is_whole || c & 0xc0 == 0x80);
                p += len;
            }
            let what = (
                start,
                c,
                stop,
                is_any,
                alloc::format!("{}", str.escape_ascii()),
            );
            let times = before + at.len();
            assert_eq!((run.e, run.times), (p, times), "{what:?}");
            assert_eq!(run.last, at.last().copied().unwrap_or(12345), "{what:?}");
            let can_back = times <= 1 || at.is_empty() || !can_hide;
            assert_eq!(run.can_back, can_back, "{what:?}");
            if let Some(&last) = at.last() {
                let bytes = (start..=last).filter(|&i| str[i] == c);
                if run.can_back && at.len() > 1 {
                    assert!(bytes.eq(at.iter().copied()), "{what:?}");
                }
            }
        }
    }
}
