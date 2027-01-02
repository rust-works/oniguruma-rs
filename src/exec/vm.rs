//! `match_at`.

use super::callout::{CalloutData, Callouts, ONIG_CALLOUT_FAIL, ONIG_CALLOUT_SUCCESS};
use super::one_pass::{peek_body_run, peek_run, rounds_far, PeekRun};
use super::stack::*;
use super::{fill, Region};
use crate::compile::{
    CheckPositionType, Follow, Lazy, Next, Op, Regex, StackPopLevel, TextSegmentBoundaryType,
    OTHER_ROOM,
};
use crate::enc::{
    onigenc_egcb_is_break_position, onigenc_get_prev_char_head, onigenc_step_back,
    onigenc_wb_is_break_position, Encoding, Ranges, ONIGENC_MBC_CASE_FOLD_MAXLEN,
};
use crate::parse::{
    SAVE_KEEP, SAVE_RIGHT_RANGE, SAVE_S, UPDATE_VAR_KEEP_FROM_STACK_LAST,
    UPDATE_VAR_RIGHT_RANGE_FROM_STACK, UPDATE_VAR_RIGHT_RANGE_FROM_S_STACK,
    UPDATE_VAR_RIGHT_RANGE_INIT, UPDATE_VAR_RIGHT_RANGE_TO_S, UPDATE_VAR_S_FROM_STACK,
};
use crate::simd;
use crate::types::*;

/// `DEFAULT_SUBEXP_CALL_MAX_NEST_LEVEL`.
pub(super) const MAX_NEST_LEVEL: u32 = DEFAULT_SUBEXP_CALL_MAX_NEST_LEVEL as u32;

/// `MatchArg`: what the attempts of one search share.
pub(super) struct MatchArg<'a> {
    pub(super) reg: &'a Regex,
    pub(super) str: &'a [u8],
    pub(super) options: OnigOptionType,
    pub(super) region: Option<&'a mut Region>,
    /// The search start position, for `\G`.
    pub(super) start: usize,
    pub(super) stack: &'a mut Stack,
    pub(super) callout_data: &'a mut [CalloutData],
    pub(super) match_at_call_counter: u64,
    pub(super) match_stack_limit: u32,
    pub(super) retry_limit_in_match: u64,
    pub(super) retry_limit_in_search: u64,
    pub(super) retry_limit_in_search_counter: u64,
    /// For `ONIG_OPTION_FIND_LONGEST`.
    pub(super) best_len: isize,
    pub(super) best_s: usize,
    /// `mem_start_stk` and `mem_end_stk` of each group: a stack index or a position, by
    /// `push_mem_start` and `push_mem_end`.
    pub(super) mem: &'a mut [[usize; 2]],
    pub(super) now: Now,
}

/// What an attempt changes seldom. It is here and not in variables of `run` because there are
/// not enough registers, and what is used most is to have them.
pub(super) struct Now {
    /// How many more backtracks the limits allow.
    pub(super) backtracks_left: u64,
    /// See `Entry`.
    extra: usize,
    keep: usize,
    nest: u32,
    /// Error code returned if `backtracks_left` underflows.
    limit_err: i32,
    /// Stack index of the active `STK_CALL_FRAME`, or `INVALID` outside any call.
    call_frame: usize,
    best_len: isize,
    /// Start position of the current `match_at` attempt.
    sstart: usize,
    /// Initial `right_range` of the current `match_at` attempt.
    in_right_range: usize,
}

impl Default for Now {
    fn default() -> Self {
        Self {
            backtracks_left: 0,
            extra: 0,
            keep: 0,
            nest: 0,
            limit_err: 0,
            call_frame: INVALID,
            best_len: 0,
            sstart: 0,
            in_right_range: 0,
        }
    }
}

/// `PTR_NUM_SIZE`.
pub(super) fn ptr_num(reg: &Regex) -> usize {
    (reg.num_mem as usize + 1) * 2
}

/// The byte at `p`; zero past the end, which only a truncated character reaches.
#[inline(always)]
pub(super) fn byte(s: &[u8], p: usize) -> u8 {
    match s.get(p) {
        Some(&c) => c,
        None => 0,
    }
}

#[inline(never)]
pub(super) fn string_cmp_ic(
    enc: Encoding,
    flag: OnigCaseFoldType,
    s: &[u8],
    mut s1: usize,
    ps2: &mut usize,
    mblen: isize,
) -> bool {
    let mut buf1 = [0u8; ONIGENC_MBC_CASE_FOLD_MAXLEN];
    let mut buf2 = [0u8; ONIGENC_MBC_CASE_FOLD_MAXLEN];
    let mut s2 = *ps2;
    let end1 = s1.saturating_add_signed(mblen);
    let end2 = s2.saturating_add_signed(mblen);
    if end1 <= s.len() && end2 <= s.len() && end1.saturating_sub(s1) >= 8 {
        const HI: u64 = 0x8080_8080_8080_8080;
        const BIT5: u64 = 0x2020_2020_2020_2020;
        let (c1, _) = s[s1..end1].as_chunks::<8>();
        let (c2, _) = s[s2..end2].as_chunks::<8>();
        for (a, b) in c1.iter().zip(c2) {
            let x = u64::from_le_bytes(*a);
            let y = u64::from_le_bytes(*b);
            if (x | y) & HI != 0 {
                break;
            }
            let diff = x ^ y;
            if diff != 0 {
                if diff & !BIT5 != 0 {
                    return false;
                }
                let lo = x | BIT5;
                let ge_a = lo.wrapping_add(0x1f1f_1f1f_1f1f_1f1f);
                let gt_z = lo.wrapping_add(0x0505_0505_0505_0505);
                let is_alpha = (ge_a & !gt_z) & HI;
                if (diff << 2) & !is_alpha != 0 {
                    return false;
                }
            }
            s1 += 8;
            s2 += 8;
        }
    }
    while s1 < end1 {
        let (a, b) = (byte(s, s1), byte(s, s2));
        if (a | b).is_ascii() {
            // what the below comes to for these
            if !a.eq_ignore_ascii_case(&b) {
                return false;
            }
            s1 += 1;
            s2 += 1;
            if s2 >= end2 {
                if s1 < end1 {
                    return false;
                }
                break;
            }
            continue;
        }
        let len1 = enc.mbc_case_fold(flag, s, &mut s1, end1, &mut buf1);
        let len2 = enc.mbc_case_fold(flag, s, &mut s2, end2, &mut buf2);
        if len1 != len2 || buf1[..len1] != buf2[..len2] {
            return false;
        }
        if s2 >= end2 {
            if s1 < end1 {
                return false;
            }
            break;
        }
    }
    *ps2 = s2;
    true
}

/// `n` bytes at `a` and at `b` are the same.
#[inline]
pub(super) fn same_bytes(s: &[u8], a: usize, b: usize, n: isize) -> bool {
    let n = n.max(0) as usize;
    match (s.get(a..a.wrapping_add(n)), s.get(b..)) {
        (Some(&[x]), Some(&[y, ..])) => x == y,
        (Some(x), Some(y)) if y.len() >= n => crate::simd::eq_same_len(x, &y[..n]),
        _ => (0..n).all(|i| byte(s, a.wrapping_add(i)) == byte(s, b.wrapping_add(i))),
    }
}

/// What the stack searches need.
impl Stack {
    #[inline(always)]
    fn at(&self, i: usize) -> Entry {
        self.buf[i]
    }

    /// `STACK_AT(i)->u.mem.pstr`; C reads rubbish for an index that is none.
    #[inline]
    fn pstr_at(&self, i: usize) -> usize {
        self.buf.get(i).map_or(INVALID, |e| e.a)
    }

    /// The index of the topmost entry below `top` that `f` accepts, or 0, the bottom.
    #[inline]
    fn find_down(&self, f: impl FnMut(&Entry) -> bool) -> usize {
        self.buf[..self.top].iter().rposition(f).unwrap_or(0)
    }

    /// `STACK_GET_MEM_START`.
    #[cold]
    #[inline(never)]
    fn get_mem_start(&self, mnum: u32) -> usize {
        let buf = &self.buf[..self.top];
        let mut level = 0;
        let mut k = buf.len();
        while k > 0 {
            k -= 1;
            let e = buf[k];
            if e.kind == STK_RETURN {
                // Every group entered in a completed call has also ended there.
                k = k.min(e.a);
            } else if e.kind & STK_MASK_MEM_END_OR_MARK != 0 && e.zid == mnum {
                level += 1;
            } else if e.kind == STK_MEM_START && e.zid == mnum {
                if level == 0 {
                    return k;
                }
                level -= 1;
            }
        }
        0
    }

    /// `STACK_GET_SAVE_VAL_TYPE_LAST_ID`: the last saved value of this call level.
    #[cold]
    #[inline(never)]
    fn get_save_val(&self, stype: i32, sid: u32) -> Option<usize> {
        let buf = &self.buf[..self.top];
        let mut level = 0i32;
        let mut k = buf.len();
        while k > 0 {
            k -= 1;
            let e = buf[k];
            if e.kind == STK_SAVE_VAL && e.a == stype as usize && e.zid == sid {
                if level == 0 {
                    return Some(k);
                }
            } else if e.kind == STK_CALL_FRAME {
                level -= 1;
            } else if e.kind == STK_RETURN {
                if level == 0 {
                    // Inside a completed call `level` is strictly positive, returning to 0 at its frame.
                    k = k.min(e.a);
                } else {
                    level += 1;
                }
            }
        }
        None
    }

    /// `STACK_GET_REPEAT_COUNT`: the count of the innermost repeat `sid` of this call level.
    #[cold]
    #[inline(never)]
    fn repeat_count(&self, sid: u32) -> usize {
        let buf = &self.buf[..self.top];
        let mut k = buf.len();
        while k > 0 {
            k -= 1;
            let e = buf[k];
            if e.kind == STK_REPEAT_INC {
                if e.zid == sid {
                    return e.a;
                }
            } else if e.kind == STK_RETURN {
                // skip what that call left, down to its frame
                k = k.min(e.a);
            }
        }
        0
    }

    #[cold]
    #[inline(never)]
    fn empty_check_start(&self, sid: u32) -> usize {
        self.find_down(|e| e.kind == STK_EMPTY_CHECK_START && e.zid == sid)
    }

    /// The capture test of `STACK_EMPTY_CHECK_MEM`: whether the group that ends at `k` holds
    /// what it held before the start at `kk`.
    fn mem_unchanged(&self, k: Entry, kk: Entry) -> bool {
        kk.c != INVALID
            && !((self.pstr_at(kk.c) != k.a || self.pstr_at(kk.b) != self.pstr_at(k.b))
                && (self.pstr_at(k.b) != k.a || self.pstr_at(kk.b) != self.pstr_at(kk.c)))
    }

    /// `STACK_EMPTY_CHECK_MEM`: the repeat moved nowhere and changed no capture that matters.
    #[cold]
    #[inline(never)]
    fn empty_check_mem(&self, sid: u32, empty_status_mem: MemStatusType, s: usize) -> bool {
        let buf = &self.buf[..self.top];
        let klow = self.empty_check_start(sid);
        if buf[klow].a != s {
            return false;
        }
        let mut ms = empty_status_mem;
        let mut k = buf.len();
        while k > klow {
            k -= 1;
            let e = buf[k];
            if e.kind == STK_MEM_END && mem_status_limit_at(ms, e.zid as i32) {
                for &start in &buf[klow..k] {
                    if start.kind == STK_MEM_START && start.zid == e.zid {
                        if !self.mem_unchanged(e, start) {
                            return false;
                        }
                        ms &= !(1 << e.zid);
                        break;
                    }
                }
                if ms == 0 {
                    break;
                }
            }
        }
        true
    }

    /// `STACK_EMPTY_CHECK_MEM_REC`.
    #[cold]
    #[inline(never)]
    fn empty_check_mem_rec(&self, sid: u32, empty_status_mem: MemStatusType, s: usize) -> bool {
        let buf = &self.buf[..self.top];
        let mut level: i32 = 0;
        let mut klow = buf.len();
        while klow > 0 {
            klow -= 1;
            let low = buf[klow];
            if low.kind == STK_EMPTY_CHECK_START {
                if low.zid != sid {
                    continue;
                }
                if level != 0 {
                    level -= 1;
                    continue;
                }
                if low.a != s {
                    return false;
                }
                if empty_status_mem == 0 {
                    return true;
                }
                let mut ms = empty_status_mem;
                let mut k = buf.len();
                while k > klow {
                    k -= 1;
                    let e = buf[k];
                    if e.kind == STK_MEM_END {
                        if level == 0 && mem_status_limit_at(ms, e.zid as i32) {
                            // C also counts the recursion levels it passes here, and then
                            // puts the level back to 0.
                            for &start in &buf[klow + 1..k] {
                                if start.kind == STK_MEM_START && start.zid == e.zid {
                                    if !self.mem_unchanged(e, start) {
                                        return false;
                                    }
                                    ms &= !(1 << e.zid);
                                    break;
                                }
                            }
                            if ms == 0 {
                                break;
                            }
                        }
                    } else if e.kind == STK_EMPTY_CHECK_START {
                        if e.zid == sid {
                            level += 1;
                        }
                    } else if e.kind == STK_EMPTY_CHECK_END && e.zid == sid {
                        level -= 1;
                    }
                }
                return true;
            } else if low.kind == STK_EMPTY_CHECK_END && low.zid == sid {
                level += 1;
            }
        }
        true
    }

    /// `backref_match_at_nested_level`.
    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn backref_match_at_nested_level(
        &self,
        reg: &Regex,
        str: &[u8],
        ignore_case: bool,
        nest: i32,
        mems: &[i32],
        s: &mut usize,
    ) -> bool {
        let buf = &self.buf[..self.top];
        let send = str.len();
        let mut pend = INVALID;
        let mut level = 0;
        let mut k = buf.len();
        while k > 0 {
            k -= 1;
            let e = buf[k];
            if e.kind == STK_CALL_FRAME {
                level -= 1;
            } else if e.kind == STK_RETURN {
                level += 1;
            } else if level == nest {
                if e.kind == STK_MEM_START {
                    if mems.contains(&(e.zid as i32)) {
                        let pstart = e.a;
                        if pend != INVALID {
                            let n = pend as isize - pstart as isize;
                            if n > send as isize - *s as isize {
                                return false;
                            }
                            let mut ss = *s;
                            if ignore_case {
                                if !string_cmp_ic(
                                    reg.enc,
                                    reg.case_fold_flag,
                                    str,
                                    pstart,
                                    &mut ss,
                                    n,
                                ) {
                                    return false;
                                }
                            } else {
                                if !same_bytes(str, pstart, ss, n) {
                                    return false;
                                }
                                ss += n.max(0) as usize;
                            }
                            *s = ss;
                            return true;
                        }
                    }
                } else if e.kind == STK_MEM_END && mems.contains(&(e.zid as i32)) {
                    pend = e.a;
                }
            }
        }
        false
    }

    /// `backref_check_at_nested_level`.
    #[cold]
    #[inline(never)]
    fn backref_check_at_nested_level(&self, nest: i32, mems: &[i32]) -> bool {
        let buf = &self.buf[..self.top];
        let mut level = 0;
        let mut k = buf.len();
        while k > 0 {
            k -= 1;
            let e = buf[k];
            if e.kind == STK_CALL_FRAME {
                level -= 1;
            } else if e.kind == STK_RETURN {
                level += 1;
            } else if level == nest && e.kind == STK_MEM_END && mems.contains(&(e.zid as i32)) {
                return true;
            }
        }
        false
    }
}

/// `match_at`: tries the pattern at `sstart`. Returns the length matched, `ONIG_MISMATCH` or an
/// error code.
#[inline]
pub(super) fn match_at(msa: &mut MatchArg<'_>, in_right_range: usize, sstart: usize) -> isize {
    // One for each encoding, so that it is a constant in them: what depends on it is tested in
    // many operations, and would take up registers of the loop.
    match msa.reg.enc {
        Encoding::Ascii => match_at_in::<false>(msa, in_right_range, sstart),
        Encoding::Utf8 => match_at_in::<true>(msa, in_right_range, sstart),
    }
}

#[inline(never)]
fn match_at_in<const UTF8: bool>(
    msa: &mut MatchArg<'_>,
    in_right_range: usize,
    sstart: usize,
) -> isize {
    msa.match_at_call_counter += 1;

    let mut retry_limit_in_match = msa.retry_limit_in_match;
    if msa.retry_limit_in_search != 0 {
        let rem = msa
            .retry_limit_in_search
            .wrapping_sub(msa.retry_limit_in_search_counter);
        if rem < retry_limit_in_match {
            retry_limit_in_match = rem;
        }
    }

    msa.stack.match_start();
    let num_mem = msa.reg.num_mem as usize;
    if num_mem != 0 {
        fill(&mut msa.mem[1..=num_mem], [INVALID; 2]);
    }

    let limit_err = if retry_limit_in_match == msa.retry_limit_in_match {
        ONIGERR_RETRY_LIMIT_IN_MATCH_OVER
    } else {
        ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER
    };
    msa.now = Now {
        backtracks_left: retry_limit_in_match,
        extra: 0,
        keep: sstart,
        nest: 0,
        limit_err,
        call_frame: INVALID,
        best_len: ONIG_MISMATCH as isize,
        sstart,
        in_right_range,
    };
    let r = run::<UTF8>(msa);
    // An overflowing `stack_double` has saved the stack already, at the same size.
    if msa.retry_limit_in_search != 0 {
        // one more than there were at first is `u64::MAX`, after the last one failed
        let backtracks = retry_limit_in_match.wrapping_sub(msa.now.backtracks_left);
        msa.retry_limit_in_search_counter =
            msa.retry_limit_in_search_counter.wrapping_add(backtracks);
    }
    msa.stack.match_end();
    r
}

/// The interpreter. An operation that succeeds goes on with `continue`; leaving the `match` is
/// failure, which pops the last alternative.
///
/// # Safety of the unchecked accesses
///
/// The loop keeps the stack's base, top and fill limit and the captures as pointers in locals, and
/// reads and writes through them without bounds checks. That rests on:
///
/// * `pc` points into `ops` at every fetch: [`Program::verify`](crate::compile::Program) has checked
///   that `ops` ends with `[.., Op::End, Op::Finish]`, that every jump, call, repeat target and
///   fall-through stays in `0..ops.len() - 1`, that a position popped off the stack was pushed
///   from one of those (or is the trailing `Op::Finish` sentinel, which ends the match), and
///   `Return` asserts that `call_frame` is in bounds and holds `STK_CALL_FRAME`.
/// * `stack_base` is derived from `msa.stack.buf.as_mut_ptr()` and refreshed (along with `mem`,
///   `top` and `lim`) after every call that borrows `msa` mutably (`grow`, `put_groups`,
///   `exec_backref_multi`, `update_var_from_stack`, `exec_callout_name`, `exec_callout_retract`).
/// * `top` is an entry of the stack's buffer at every write: it is below `lim`, or else `push!`
///   calls `Stack::grow`, which makes it one, and the buffer never shrinks.
/// * There is at least one entry below `top` otherwise: the bottom entry is the `ALT` of the
///   trailing `Op::Finish` sentinel, which no operation can void or pop (`Pop`, `PopToMark` and
///   `CutToMark` stop above it), so the popping after a failure ends at it at the latest.
/// * group numbers below `num_mem + 1`, the length of the captures, and repeat ids below
///   `repeat_range.len()`: checked by `verify` for the operations, and the numbers on the stack
///   are those of operations.
/// * `Op::PushLazy`'s `addr` points inside `0..ops.len() - 1`: checked by `verify`.
/// * `safe_end == right_range.min(end) <= str.len()` at all times (maintained via
///   `set_right_range!`), so `*str.get_unchecked(p)` is in bounds whenever `p < safe_end` (or
///   `p < end`).
#[allow(unsafe_code, clippy::too_many_lines)]
// into `match_at`, its one caller: as one function the two are better allocated registers, and
// an attempt that fails at once, which a scan makes at every position, costs a third less
#[inline(always)]
fn run<const UTF8: bool>(msa: &mut MatchArg<'_>) -> isize {
    let reg = msa.reg;
    let str = msa.str;
    let end = str.len();
    let enc = if UTF8 {
        Encoding::Utf8
    } else {
        Encoding::Ascii
    };
    let ops: &[Op] = &reg.ops;
    let pop_level = reg.stack_pop_level;
    let n_mem = reg.num_mem as usize + 1;
    assert!(msa.mem.len() >= n_mem);
    let mut mem = msa.mem.as_mut_ptr();
    // Read where it is used: the compiler would take the tests out of the loop, to where every
    // attempt makes them.
    macro_rules! has {
        ($o:expr) => {
            msa.options & ($o) != 0
        };
    }

    let mut s = msa.now.sstart;
    let mut right_range = msa.now.in_right_range;
    let mut safe_end = right_range.min(end);
    macro_rules! set_right_range {
        ($r:expr) => {{
            right_range = $r;
            safe_end = right_range.min(end);
        }};
    }
    // The program is walked by pointer, and the stack holds positions in it as addresses, which
    // `first.with_addr` makes pointers into `ops` again.
    let first = ops.as_ptr();
    let at = |i: usize| first.wrapping_add(i);
    let mut pc = first;
    // The stack, too: `stack_base` is the buffer start, `top` is where the next entry goes, and
    // `lim` where the room ends.
    let mut stack_base = msa.stack.buf.as_mut_ptr();
    let mut top = stack_base;
    let mut lim = stack_base.wrapping_add(msa.stack.lim);

    macro_rules! ret {
        ($r:expr) => {
            return $r as isize
        };
    }
    // The index of the entry at the pointer `$p`.
    macro_rules! index {
        ($p:expr) => {
            ($p.addr() - stack_base.addr()) / size_of::<Entry>()
        };
    }
    // After `extra` or the stack has changed.
    macro_rules! set_lim {
        () => {{
            let room = msa.stack.room(msa.now.extra);
            lim = stack_base.wrapping_add(room);
        }};
    }
    // After a cold helper borrowed `msa` mutably.
    macro_rules! refresh_ptrs {
        ($k:expr) => {{
            mem = msa.mem.as_mut_ptr();
            stack_base = msa.stack.buf.as_mut_ptr();
            top = stack_base.wrapping_add($k);
            set_lim!();
        }};
    }
    // Whether there is no room for `$n` entries more.
    macro_rules! lacks_room {
        ($n:expr) => {
            $n > entries_between(top.addr(), lim.addr())
        };
    }
    macro_rules! full {
        () => {
            top.addr() >= lim.addr()
        };
    }
    // Room for one entry more that stands for `$n` of C's, but `lim` is left to `set_lim!`.
    macro_rules! make_room {
        ($n:expr) => {{
            let k = index!(top);
            if let Err(err) = grow(msa, k, $n) {
                ret!(err);
            }
            mem = msa.mem.as_mut_ptr();
            stack_base = msa.stack.buf.as_mut_ptr();
            top = stack_base.wrapping_add(k);
        }};
    }
    macro_rules! grow {
        ($n:expr) => {{
            make_room!($n);
            set_lim!();
        }};
    }
    macro_rules! write {
        ($e:expr) => {{
            // SAFETY: `top` is below `lim`, or `grow` has just made it writable.
            unsafe { top.write($e) };
            top = top.wrapping_add(1);
        }};
    }
    macro_rules! push {
        ($kind:expr, $zid:expr, $a:expr, $b:expr, $c:expr) => {{
            let e = Entry {
                kind: $kind,
                zid: $zid,
                a: $a,
                b: $b,
                c: $c,
            };
            if full!() {
                grow!(1);
            }
            write!(e);
        }};
    }
    // The entry at the pointer `$p`.
    macro_rules! entry_at {
        ($p:expr) => {{
            let p: *mut Entry = $p;
            debug_assert!(index!(p) < msa.stack.buf.len());
            // SAFETY: `p` is below the top; or it is where the top was before a pop, one below
            // it.
            unsafe { &mut *p }
        }};
    }
    // The entry of index `$k`, which is below the top.
    macro_rules! entry {
        ($k:expr) => {{
            let k: usize = $k;
            *entry_at!(stack_base.wrapping_add(k))
        }};
    }
    // The stack with its top written back, for the searches down it.
    macro_rules! stack {
        () => {{
            msa.stack.top = index!(top);
            &*msa.stack
        }};
    }
    // `mem_start_stk[i]` and `mem_end_stk[i]`.
    macro_rules! group {
        ($i:expr) => {{
            let i: usize = $i;
            debug_assert!(i < n_mem);
            // SAFETY: `i < n_mem <= mem.len()`.
            unsafe { &mut *mem.add(i) }
        }};
    }
    macro_rules! start_of {
        ($i:expr) => {
            group!($i)[0]
        };
    }
    macro_rules! end_of {
        ($i:expr) => {
            group!($i)[1]
        };
    }
    macro_rules! set_start {
        ($i:expr, $v:expr) => {
            group!($i)[0] = $v
        };
    }
    macro_rules! set_end {
        ($i:expr, $v:expr) => {
            group!($i)[1] = $v
        };
    }
    macro_rules! push_alt {
        ($pc:expr, $s:expr) => {
            push!(STK_ALT, 0, $pc, $s, msa.now.extra)
        };
    }
    // An `ALT` for each byte from `$lo` up to `$hi`, but not for that, which go on at `$exit`.
    // `$used` is how many C has pushed. For an operation at `pc` that `Op::exit` knows.
    macro_rules! push_run {
        ($lo:expr, $hi:expr, $used:expr, $exit:expr) => {{
            let (lo, hi, used): (usize, usize, usize) = ($lo, $hi, $used);
            if lacks_room!(used) {
                grow!(used);
            }
            let n = hi - lo;
            if n == 1 {
                // there is room now, though past a limit `full!` can still say no
                write!(Entry {
                    kind: STK_ALT,
                    zid: 0,
                    a: $exit.addr(),
                    b: lo,
                    c: msa.now.extra,
                });
            } else if n > 1 {
                write!(Entry {
                    kind: STK_ALT_RUN,
                    zid: msa.now.extra as u32,
                    a: pc.addr(),
                    b: hi - 1,
                    c: lo,
                });
                msa.now.extra += n - 1;
                set_lim!();
            }
        }};
    }
    // The same for the `$n` characters from `$lo` up to `$e`, all of them pushed.
    macro_rules! push_chars {
        ($lo:expr, $e:expr, $n:expr, $exit:expr) => {{
            let (lo, e, n): (usize, usize, usize) = ($lo, $e, $n);
            if lacks_room!(n) {
                make_room!(n);
            }
            let is_one = n == 1;
            write!(Entry {
                kind: if is_one { STK_ALT } else { STK_ALT_RUN_CHARS },
                zid: (msa.now.extra + n - 1) as u32,
                a: if is_one { $exit.addr() } else { pc.addr() },
                b: if is_one { lo } else { char_before(str, e) },
                c: if is_one { msa.now.extra } else { lo },
            });
            msa.now.extra += n - 1;
            set_lim!();
        }};
    }
    macro_rules! push_mem {
        ($kind:expr, $mnum:expr, $s:expr) => {{
            let m = $mnum as usize;
            let [start, end] = *group!(m);
            push!($kind, $mnum as u32, $s, start, end);
        }};
    }
    macro_rules! restore_mem {
        ($e:expr) => {{
            *group!($e.zid as usize) = [$e.b, $e.c];
        }};
    }
    // `STACK_MEM_START` and `STACK_MEM_END`.
    macro_rules! mem_start_pos {
        ($i:expr) => {{
            let i = $i as usize;
            if mem_status_at(reg.push_mem_start, i as i32) {
                msa.stack.pstr_at(start_of!(i))
            } else {
                start_of!(i)
            }
        }};
    }
    macro_rules! mem_end_pos {
        ($i:expr) => {{
            let i = $i as usize;
            if mem_status_at(reg.push_mem_end, i as i32) {
                msa.stack.pstr_at(end_of!(i))
            } else {
                end_of!(i)
            }
        }};
    }
    // Whether group `mem` has both ends.
    macro_rules! mem_is_set {
        ($mem:expr) => {
            end_of!($mem) != INVALID && start_of!($mem) != INVALID
        };
    }

    // Whether to go to where the `Follow` is of, rather than count its failure.
    macro_rules! can_start {
        ($first:expr) => {
            if s < safe_end {
                // SAFETY: `s < safe_end <= str.len()`.
                bitset_at(&$first.set, u32::from(unsafe { *str.get_unchecked(s) }))
            } else if s < right_range {
                // `right_range` can be past the end, where C reads the byte after it, and where
                // what takes nothing can match all the same
                true
            } else {
                $first.at_end
            }
            || lacks_room!(usize::from($first.room))
        };
    }

    // Bottom-of-stack sentinel: popping it dispatches `Op::Finish` at `ops.len() - 1`.
    debug_assert!(matches!(ops.last(), Some(Op::Finish)));
    let finish_pc = first.wrapping_add(ops.len() - 1).addr();
    push!(STK_ALT, 0, finish_pc, 0, 0);

    // Where the dispatch lands in a 64-byte line decides how fast this loop runs on some
    // processors (a factor of 1.4 on a Zen 4), and by default that is up to the link. This
    // aligns the function's section, so that it is the same in every link of a build.
    #[cfg(all(any(target_arch = "x86_64", target_arch = "aarch64"), not(miri)))]
    // SAFETY: the directive emits only the padding instructions that fill to the boundary.
    unsafe {
        core::arch::asm!(".p2align 6", options(nomem, nostack, preserves_flags));
    }

    'retry_over: {
        // Counts `$n` failures of which nothing else is left to do.
        macro_rules! backtracks {
            ($n:expr) => {{
                let (left, over) = msa.now.backtracks_left.overflowing_sub($n);
                if over {
                    break 'retry_over;
                }
                msa.now.backtracks_left = left;
            }};
        }

        'vm: loop {
            'fail: {
                debug_assert!(ops.as_ptr_range().contains(&pc));
                // SAFETY: `pc` points into `ops`, see above.
                match unsafe { &*pc } {
                    Op::End => {
                        if has!(ONIG_OPTION_MATCH_WHOLE_STRING) && s != end {
                            break 'fail;
                        }
                        let sstart = msa.now.sstart;
                        let n = s as isize - sstart as isize;
                        if n == 0 && has!(ONIG_OPTION_FIND_NOT_EMPTY) {
                            msa.now.best_len = ONIG_MISMATCH as isize;
                            break 'fail; // for retry
                        }

                        if has!(ONIG_OPTION_FIND_LONGEST) {
                            if n <= msa.now.best_len {
                                break 'fail;
                            }
                            if n > msa.best_len {
                                msa.now.best_len = n;
                                msa.best_len = n;
                                msa.best_s = sstart;
                            } else if s >= msa.now.in_right_range && msa.best_s == sstart {
                                ret!(msa.now.best_len);
                            } else {
                                break 'fail;
                            }
                        } else {
                            msa.now.best_len = n;
                        }

                        if let Some(region) = msa.region.as_deref_mut() {
                            msa.now.keep = msa.now.keep.min(s);
                            region.beg[0] = msa.now.keep as isize;
                            region.end[0] = s as isize;
                            if reg.num_mem != 0 {
                                put_groups(msa);
                                if has!(ONIG_OPTION_FIND_LONGEST) {
                                    // it has read them through the reference, so what comes after a
                                    // match that is not the last needs pointers made after that
                                    let k = index!(top);
                                    refresh_ptrs!(k);
                                    break 'fail;
                                }
                                ret!(msa.now.best_len);
                            }
                        }

                        if has!(ONIG_OPTION_FIND_LONGEST) {
                            break 'fail;
                        }
                        // default behavior: return first-matching result.
                        ret!(msa.now.best_len);
                    }

                    Op::Str1 { c, next } => {
                        if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            if unsafe { *str.get_unchecked(s) } != *c {
                                break 'fail;
                            }
                            s += 1;
                            pc = go(pc, *next);
                            continue 'vm;
                        }
                        if s < right_range && *c == 0 {
                            s += 1;
                            pc = go(pc, *next);
                            continue 'vm;
                        }
                        break 'fail;
                    }

                    Op::Str2 { c, d, next, .. } => {
                        if s < safe_end.saturating_sub(1) {
                            // SAFETY: `s + 1 < safe_end <= str.len()`.
                            if unsafe {
                                *str.get_unchecked(s) != *c || *str.get_unchecked(s + 1) != *d
                            } {
                                break 'fail;
                            }
                            s += 2;
                            pc = go(pc, *next);
                            continue 'vm;
                        }
                        if s + 2 > right_range || byte(str, s) != *c || byte(str, s + 1) != *d {
                            break 'fail;
                        }
                        s += 2;
                        pc = go(pc, *next);
                        continue 'vm;
                    }

                    Op::Str { s: lit, next, .. } => {
                        let n = lit.len();
                        if s <= safe_end && n <= safe_end - s {
                            if !simd::eq_same_len(&str[s..s + n], lit) {
                                break 'fail;
                            }
                        } else if s + n > right_range || (0..n).any(|i| byte(str, s + i) != lit[i])
                        {
                            break 'fail;
                        }
                        s += n;
                        pc = go(pc, *next);
                        continue 'vm;
                    }

                    Op::CClass { bs, next } => {
                        if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            let c = unsafe { *str.get_unchecked(s) };
                            if bitset_at(bs, u32::from(c))
                                && (!UTF8 || c < 0x80 || enc.mbc_enc_len_byte(c) == 1)
                            {
                                s += 1;
                                pc = go(pc, *next);
                                continue 'vm;
                            }
                            break 'fail;
                        }
                        match step_cclass(enc, str, s, right_range, bs) {
                            Some(e) => {
                                s = e;
                                pc = go(pc, *next);
                                continue 'vm;
                            }
                            None => break 'fail,
                        }
                    }

                    Op::CClassMb { mb } => match step_mb(enc, str, s, right_range, mb) {
                        Some(e) => {
                            s = e;
                            pc = pc.wrapping_add(1);
                            continue 'vm;
                        }
                        None => break 'fail,
                    },

                    Op::CClassMix { bs, mb, next } => {
                        if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            let c = unsafe { *str.get_unchecked(s) };
                            if c < 0x80 {
                                if bitset_at(bs, u32::from(c)) {
                                    s += 1;
                                    pc = go(pc, *next);
                                    continue 'vm;
                                }
                                break 'fail;
                            }
                        }
                        match step_mix(enc, str, s, right_range, bs, mb) {
                            Some(e) => {
                                s = e;
                                pc = go(pc, *next);
                                continue 'vm;
                            }
                            None => break 'fail,
                        }
                    }

                    Op::CClassNot { bs, next } => {
                        if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            let c = unsafe { *str.get_unchecked(s) };
                            if bitset_at(bs, u32::from(c)) {
                                break 'fail;
                            }
                            s += if !UTF8 || c < 0x80 {
                                1
                            } else {
                                enc.mbc_enc_len_byte(c)
                            };
                            pc = go(pc, *next);
                            continue 'vm;
                        }
                        match step_cclass_not(enc, str, s, right_range, bs) {
                            Some(e) => {
                                s = e;
                                pc = go(pc, *next);
                                continue 'vm;
                            }
                            None => break 'fail,
                        }
                    }

                    op @ Op::CClassMbNot { .. } => {
                        if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            if unsafe { *str.get_unchecked(s) } < 0x80 {
                                s += 1;
                                pc = pc.wrapping_add(1);
                                continue 'vm;
                            }
                        }
                        match step(op, enc, str, s, right_range) {
                            Some(e) => {
                                s = e;
                                pc = pc.wrapping_add(1);
                                continue 'vm;
                            }
                            None => break 'fail,
                        }
                    }

                    op @ Op::CClassMixNot { bs, .. } => {
                        if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            let c = unsafe { *str.get_unchecked(s) };
                            if c < 0x80 {
                                if bitset_at(bs, u32::from(c)) {
                                    break 'fail;
                                }
                                s += 1;
                                pc = pc.wrapping_add(1);
                                continue 'vm;
                            }
                        }
                        match step(op, enc, str, s, right_range) {
                            Some(e) => {
                                s = e;
                                pc = pc.wrapping_add(1);
                                continue 'vm;
                            }
                            None => break 'fail,
                        }
                    }

                    Op::AnyChar => {
                        if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            let b = unsafe { *str.get_unchecked(s) };
                            if !UTF8 || b < 0x80 {
                                if b == b'\n' {
                                    break 'fail;
                                }
                                s += 1;
                                pc = pc.wrapping_add(1);
                                continue 'vm;
                            }
                            let n = enc.mbc_enc_len_byte(b);
                            if s + n > right_range {
                                break 'fail;
                            }
                            s += n;
                            pc = pc.wrapping_add(1);
                            continue 'vm;
                        }
                        if s >= right_range {
                            break 'fail;
                        }
                        let n = enc.mbc_enc_len(str, s);
                        if s + n > right_range || enc.is_mbc_newline(str, s, end) {
                            break 'fail;
                        }
                        s += n;
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::AnyCharMl => {
                        if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            let b = unsafe { *str.get_unchecked(s) };
                            if !UTF8 || b < 0x80 {
                                s += 1;
                                pc = pc.wrapping_add(1);
                                continue 'vm;
                            }
                            let n = enc.mbc_enc_len_byte(b);
                            if s + n > right_range {
                                break 'fail;
                            }
                            s += n;
                            pc = pc.wrapping_add(1);
                            continue 'vm;
                        }
                        if s >= right_range {
                            break 'fail;
                        }
                        let n = enc.mbc_enc_len(str, s);
                        if s + n > right_range {
                            break 'fail;
                        }
                        s += n;
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    star @ (Op::AnyCharStar { .. } | Op::AnyCharMlStar { .. }) => {
                        let set = if matches!(star, Op::AnyCharStar { .. }) {
                            &ASCII_NOT_NEWLINE
                        } else {
                            &ASCII_ALL
                        };
                        let exit = pc.wrapping_add(1);
                        let mut lo = s;
                        loop {
                            s = skip_ascii(set, 0, str, s, right_range);
                            if s >= right_range {
                                // out of the loop, which leaves no `ALT` here
                                if s > lo {
                                    push_run!(lo, s, s - lo, exit);
                                }
                                break;
                            }
                            let n = if !UTF8 || byte(str, s) < 0x80 {
                                1
                            } else {
                                let (e, n) = chars(star, enc, str, s, right_range);
                                if n != 0 {
                                    push_chars!(lo, e, s - lo + n, exit);
                                    (s, lo) = (e, e);
                                    continue;
                                }
                                enc.mbc_enc_len(str, s)
                            };
                            if byte(str, s) < 0x80 || s + n > right_range {
                                push_run!(lo, s, s - lo + 1, exit);
                                backtracks!(1);
                                break;
                            }
                            push_run!(lo, s + 1, s + 1 - lo, exit);
                            s += n;
                            lo = s;
                        }
                        pc = exit;
                        continue 'vm;
                    }

                    op @ (Op::AnyCharStarPeekNext { c } | Op::AnyCharMlStarPeekNext { c }) => {
                        let c = *c;
                        let ml = matches!(op, Op::AnyCharMlStarPeekNext { .. });
                        pc = pc.wrapping_add(1);
                        if right_range <= end && right_range.saturating_sub(s) >= 16 {
                            let PeekRun {
                                e,
                                times,
                                last,
                                can_back,
                            } = peek_run(enc, ml, &str[..right_range], s, c);
                            if times == 0 {
                                if e < right_range {
                                    break 'fail;
                                }
                                s = e;
                                continue 'vm;
                            }
                            if times == 1 {
                                if e < right_range {
                                    if !full!() {
                                        backtracks!(1);
                                        s = last;
                                        continue 'vm;
                                    }
                                    push_alt!(pc.addr(), last);
                                    break 'fail;
                                }
                                push_alt!(pc.addr(), last);
                                s = e;
                                continue 'vm;
                            }
                            if can_back {
                                if msa.now.extra == 0 {
                                    if lacks_room!(times) {
                                        make_room!(times);
                                    }
                                    let lo = s;
                                    if e < right_range {
                                        backtracks!(1);
                                        let rem_extra = times - 2;
                                        write!(Entry {
                                            kind: STK_ALT_PEEK | (u32::from(c) << 16),
                                            zid: rem_extra as u32,
                                            a: pc.addr(),
                                            b: last,
                                            c: lo,
                                        });
                                        msa.now.extra = rem_extra;
                                        set_lim!();
                                        s = last;
                                        continue 'vm;
                                    }
                                    let rem_extra = times - 1;
                                    write!(Entry {
                                        kind: STK_ALT_PEEK | (u32::from(c) << 16),
                                        zid: rem_extra as u32,
                                        a: pc.addr(),
                                        b: last + 1,
                                        c: lo,
                                    });
                                    msa.now.extra = rem_extra;
                                    set_lim!();
                                    s = e;
                                    continue 'vm;
                                }
                                let stop_at = last + 1;
                                let mut p = s;
                                while let Some(off) = simd::find_byte(c, &str[p..stop_at]) {
                                    p += off;
                                    push_alt!(pc.addr(), p);
                                    p += 1;
                                }
                                if e < right_range {
                                    break 'fail;
                                }
                                s = e;
                                continue 'vm;
                            }
                        }
                        while s < right_range {
                            let b = if s < safe_end {
                                // SAFETY: `s < safe_end <= str.len()`.
                                unsafe { *str.get_unchecked(s) }
                            } else {
                                0
                            };
                            if c == b {
                                push_alt!(pc.addr(), s);
                            }
                            if !UTF8 || b < 0x80 {
                                if !ml && b == b'\n' {
                                    break 'fail;
                                }
                                s += 1;
                            } else {
                                let n = enc.mbc_enc_len_byte(b);
                                if s + n > right_range {
                                    break 'fail;
                                }
                                s += n;
                            }
                        }
                        continue 'vm;
                    }

                    Op::Word { next } => {
                        if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            let c = unsafe { *str.get_unchecked(s) };
                            if c < 0x80 {
                                if ascii_word(c) {
                                    s += 1;
                                    pc = go(pc, *next);
                                    continue 'vm;
                                }
                                break 'fail;
                            }
                        }
                        match step_word(enc, str, s, right_range) {
                            Some(e) => {
                                s = e;
                                pc = go(pc, *next);
                                continue 'vm;
                            }
                            None => break 'fail,
                        }
                    }

                    op @ Op::NoWord => {
                        if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            let c = unsafe { *str.get_unchecked(s) };
                            if c < 0x80 {
                                if ascii_word(c) {
                                    break 'fail;
                                }
                                s += 1;
                                pc = pc.wrapping_add(1);
                                continue 'vm;
                            }
                        }
                        match step(op, enc, str, s, right_range) {
                            Some(e) => {
                                s = e;
                                pc = pc.wrapping_add(1);
                                continue 'vm;
                            }
                            None => break 'fail,
                        }
                    }

                    boundary @ (Op::WordBoundary { .. } | Op::NoWordBoundary { .. }) => {
                        let not = matches!(boundary, Op::NoWordBoundary { .. });
                        let ok = if s == 0 {
                            if s >= right_range {
                                not
                            } else if safe_end > 0 {
                                // SAFETY: `0 < safe_end <= str.len()`.
                                let b = unsafe { *str.get_unchecked(0) };
                                if !UTF8 || b < 0x80 {
                                    ascii_word(b) != not
                                } else {
                                    step(boundary, enc, str, s, right_range).is_some()
                                }
                            } else {
                                step(boundary, enc, str, s, right_range).is_some()
                            }
                        } else if s < end {
                            // SAFETY: `0 < s < end == str.len()`.
                            let a = unsafe { *str.get_unchecked(s - 1) };
                            // SAFETY: `s < end == str.len()`.
                            let b = unsafe { *str.get_unchecked(s) };
                            if !UTF8 || (a | b) < 0x80 {
                                (ascii_word(a) == ascii_word(b)) == not
                            } else {
                                step(boundary, enc, str, s, right_range).is_some()
                            }
                        } else if s == end {
                            // SAFETY: `s == end > 0 == str.len()`.
                            let a = unsafe { *str.get_unchecked(s - 1) };
                            if !UTF8 || a < 0x80 {
                                ascii_word(a) != not
                            } else {
                                step(boundary, enc, str, s, right_range).is_some()
                            }
                        } else {
                            step(boundary, enc, str, s, right_range).is_some()
                        };
                        if !ok {
                            break 'fail;
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    op @ Op::WordAscii => {
                        if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            let c = unsafe { *str.get_unchecked(s) };
                            if !UTF8 || c < 0x80 {
                                if ascii_word(c) {
                                    s += 1;
                                    pc = pc.wrapping_add(1);
                                    continue 'vm;
                                }
                                break 'fail;
                            }
                        }
                        match step(op, enc, str, s, right_range) {
                            Some(e) => {
                                s = e;
                                pc = pc.wrapping_add(1);
                                continue 'vm;
                            }
                            None => break 'fail,
                        }
                    }

                    op @ Op::NoWordAscii => {
                        if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            let c = unsafe { *str.get_unchecked(s) };
                            if !UTF8 || c < 0x80 {
                                if ascii_word(c) {
                                    break 'fail;
                                }
                                s += 1;
                                pc = pc.wrapping_add(1);
                                continue 'vm;
                            }
                        }
                        match step(op, enc, str, s, right_range) {
                            Some(e) => {
                                s = e;
                                pc = pc.wrapping_add(1);
                                continue 'vm;
                            }
                            None => break 'fail,
                        }
                    }

                    op @ Op::WordBegin { .. } => {
                        let ok = if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            let b = unsafe { *str.get_unchecked(s) };
                            if s == 0 {
                                if !UTF8 || b < 0x80 {
                                    ascii_word(b)
                                } else {
                                    step(op, enc, str, s, right_range).is_some()
                                }
                            } else {
                                // SAFETY: `0 < s < safe_end <= str.len()`.
                                let a = unsafe { *str.get_unchecked(s - 1) };
                                if !UTF8 || (a | b) < 0x80 {
                                    ascii_word(b) && !ascii_word(a)
                                } else {
                                    step(op, enc, str, s, right_range).is_some()
                                }
                            }
                        } else if s >= right_range {
                            false
                        } else {
                            step(op, enc, str, s, right_range).is_some()
                        };
                        if !ok {
                            break 'fail;
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    op @ Op::WordEnd { .. } => {
                        let ok = if s == 0 {
                            false
                        } else if s < end {
                            // SAFETY: `0 < s < end == str.len()`.
                            let a = unsafe { *str.get_unchecked(s - 1) };
                            // SAFETY: `s < end == str.len()`.
                            let b = unsafe { *str.get_unchecked(s) };
                            if !UTF8 || (a | b) < 0x80 {
                                ascii_word(a) && !ascii_word(b)
                            } else {
                                step(op, enc, str, s, right_range).is_some()
                            }
                        } else if s == end {
                            // SAFETY: `s == end > 0 == str.len()`.
                            let a = unsafe { *str.get_unchecked(s - 1) };
                            if !UTF8 || a < 0x80 {
                                ascii_word(a)
                            } else {
                                step(op, enc, str, s, right_range).is_some()
                            }
                        } else {
                            step(op, enc, str, s, right_range).is_some()
                        };
                        if !ok {
                            break 'fail;
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    op @ (Op::TextSegmentBoundary { .. } | Op::Move { .. }) => {
                        match step(op, enc, str, s, right_range) {
                            Some(e) => {
                                s = e;
                                pc = pc.wrapping_add(1);
                                continue 'vm;
                            }
                            None => break 'fail,
                        }
                    }

                    Op::BeginBuf => {
                        if s != 0 || has!(ONIG_OPTION_NOTBOL | ONIG_OPTION_NOT_BEGIN_STRING) {
                            break 'fail;
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::EndBuf => {
                        if s != end || has!(ONIG_OPTION_NOTEOL | ONIG_OPTION_NOT_END_STRING) {
                            break 'fail;
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::BeginLine => {
                        if s == 0 {
                            if has!(ONIG_OPTION_NOTBOL) {
                                break 'fail;
                            }
                        } else if s >= end {
                            break 'fail;
                        } else {
                            // SAFETY: `0 < s < end == str.len()`, so `s - 1 < str.len()`.
                            let prev = unsafe { *str.get_unchecked(s - 1) };
                            if prev != b'\n' {
                                if !UTF8 || prev & 0xc0 != 0x80 {
                                    break 'fail;
                                }
                                if !onigenc_get_prev_char_head(enc, str, 0, s)
                                    .is_some_and(|p| enc.is_mbc_newline(str, p, end))
                                {
                                    break 'fail;
                                }
                            }
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::EndLine => {
                        if s < end {
                            // SAFETY: `s < end == str.len()`.
                            if unsafe { *str.get_unchecked(s) } != b'\n' {
                                break 'fail;
                            }
                        } else if s != end || has!(ONIG_OPTION_NOTEOL) {
                            break 'fail;
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::SemiEndBuf => {
                        if s != end
                            && !(enc.is_mbc_newline(str, s, end)
                                && s + enc.mbc_enc_len(str, s) == end)
                        {
                            break 'fail;
                        }
                        if has!(ONIG_OPTION_NOTEOL | ONIG_OPTION_NOT_END_STRING) {
                            break 'fail;
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::CheckPosition { kind } => {
                        match kind {
                            CheckPositionType::SearchStart => {
                                if s != msa.start || has!(ONIG_OPTION_NOT_BEGIN_POSITION) {
                                    break 'fail;
                                }
                            }
                            CheckPositionType::CurrentRightRange => {
                                if s != right_range {
                                    break 'fail;
                                }
                            }
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::MemStartPush { num } => {
                        let m = *num as usize;
                        push_mem!(STK_MEM_START, *num, s);
                        set_start!(m, index!(top) - 1);
                        set_end!(m, INVALID);
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::MemStart { num } => {
                        set_start!(*num as usize, s);
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::MemEndPush { num, next } => {
                        push_mem!(STK_MEM_END, *num, s);
                        set_end!(*num as usize, index!(top) - 1);
                        pc = go(pc, *next);
                        continue 'vm;
                    }

                    Op::MemEnd { num, next } => {
                        set_end!(*num as usize, s);
                        pc = go(pc, *next);
                        continue 'vm;
                    }

                    Op::MemEndPushRec { num } => {
                        let m = *num as usize;
                        // before the mem-end is pushed
                        let si = stack!().get_mem_start(*num as u32);
                        push_mem!(STK_MEM_END, *num, s);
                        set_end!(m, index!(top) - 1);
                        set_start!(m, si);
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::MemEndRec { num } => {
                        let m = *num as usize;
                        set_end!(m, s);
                        let k = stack!().get_mem_start(*num as u32);
                        let start = if mem_status_at(reg.push_mem_start, *num) {
                            k
                        } else {
                            entry!(k).a
                        };
                        set_start!(m, start);
                        push!(STK_MEM_END_MARK, *num as u32, 0, 0, 0);
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    backref @ (Op::Backref1 | Op::Backref2 | Op::BackrefN { .. }) => {
                        let mem = match backref {
                            Op::Backref1 => 1,
                            Op::Backref2 => 2,
                            Op::BackrefN { n } => *n as usize,
                            _ => unreachable!(),
                        };
                        if !mem_is_set!(mem) {
                            break 'fail;
                        }
                        let pstart = mem_start_pos!(mem);
                        let n = mem_end_pos!(mem) as isize - pstart as isize;
                        if n != 0 {
                            if s as isize + n > right_range as isize
                                || !same_bytes(str, s, pstart, n)
                            {
                                break 'fail;
                            }
                            s += n.max(0) as usize;
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::BackrefNIc { n: mem } => {
                        let mem = *mem as usize;
                        if !mem_is_set!(mem) {
                            break 'fail;
                        }
                        let pstart = mem_start_pos!(mem);
                        let n = mem_end_pos!(mem) as isize - pstart as isize;
                        // a copy, as in the two below: a reference to `s` would keep it in memory
                        // rather than in a register, for every operation
                        if n != 0 {
                            if s as isize + n > right_range as isize {
                                break 'fail;
                            }
                            if n > 0 && s < safe_end && pstart < end {
                                // SAFETY: `s < safe_end <= str.len()` and `pstart < end == str.len()`.
                                let (a, b) =
                                    unsafe { (*str.get_unchecked(pstart), *str.get_unchecked(s)) };
                                if (a | b) < 0x80 {
                                    if !a.eq_ignore_ascii_case(&b) {
                                        break 'fail;
                                    }
                                    if n == 1 {
                                        s += 1;
                                        pc = pc.wrapping_add(1);
                                        continue 'vm;
                                    }
                                }
                            }
                            let mut swork = s;
                            if !string_cmp_ic(enc, reg.case_fold_flag, str, pstart, &mut swork, n) {
                                break 'fail;
                            }
                            s = swork;
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    multi @ (Op::BackrefMulti { ns } | Op::BackrefMultiIc { ns }) => {
                        let ic = matches!(multi, Op::BackrefMultiIc { .. });
                        let k = index!(top);
                        msa.stack.top = k;
                        let matched = exec_backref_multi(msa, ns, ic, s, right_range);
                        refresh_ptrs!(k);
                        let Some(next_s) = matched else {
                            break 'fail;
                        };
                        s = next_s;
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    op @ (Op::BackrefWithLevel { ns, level }
                    | Op::BackrefWithLevelIc { ns, level }) => {
                        let ic = matches!(op, Op::BackrefWithLevelIc { .. });
                        let mut swork = s;
                        if !stack!()
                            .backref_match_at_nested_level(reg, str, ic, *level, ns, &mut swork)
                        {
                            break 'fail;
                        }
                        s = swork;
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::BackrefCheck { ns } => {
                        if !ns.iter().any(|&mem| mem_is_set!(mem as usize)) {
                            break 'fail;
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::BackrefCheckWithLevel { ns, level } => {
                        if !stack!().backref_check_at_nested_level(*level, ns) {
                            break 'fail;
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::EmptyCheckStart { mem } => {
                        push!(STK_EMPTY_CHECK_START, *mem as u32, s, 0, 0);
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    // An empty loop skips the next instruction.
                    Op::EmptyCheckEnd { mem } => {
                        let zid = *mem as u32;
                        let e = *entry_at!(top.wrapping_sub(1));
                        let start = if e.kind == STK_EMPTY_CHECK_START && e.zid == zid {
                            e.a
                        } else {
                            let k = stack!().empty_check_start(zid);
                            entry!(k).a
                        };
                        pc = pc.wrapping_add(if start == s { 2 } else { 1 });
                        continue 'vm;
                    }

                    Op::EmptyCheckEndMemst {
                        mem,
                        empty_status_mem,
                    } => {
                        let zid = *mem as u32;
                        let e = *entry_at!(top.wrapping_sub(1));
                        let empty = if e.kind == STK_EMPTY_CHECK_START && e.zid == zid {
                            e.a == s
                        } else {
                            stack!().empty_check_mem(zid, *empty_status_mem, s)
                        };
                        pc = pc.wrapping_add(if empty { 2 } else { 1 });
                        continue 'vm;
                    }

                    Op::EmptyCheckEndMemstPush {
                        mem,
                        empty_status_mem,
                    } => {
                        if stack!().empty_check_mem_rec(*mem as u32, *empty_status_mem, s) {
                            pc = pc.wrapping_add(2);
                        } else {
                            push!(STK_EMPTY_CHECK_END, *mem as u32, 0, 0, 0);
                            pc = pc.wrapping_add(1);
                        }
                        continue 'vm;
                    }

                    Op::Jump { addr } => {
                        pc = rel(pc, *addr);
                        continue 'vm;
                    }

                    // A greedy loop: each time round, the `ALT` that `Push` would leave, and the
                    // operation that follows it. That fails in the end, which takes the last `ALT`
                    // off again.
                    Op::PushLoop { addr, .. } => {
                        let exit = rel(pc, *addr);
                        debug_assert!(ops.as_ptr_range().contains(&pc.wrapping_add(1)));
                        // SAFETY: `verify` checked that there is an operation after this one.
                        let body = unsafe { &*pc.wrapping_add(1) };
                        let mut lo = s;
                        if let Op::Str1 { c, .. } = body {
                            s = skip_byte(*c, str, s, right_range);
                        } else {
                            let Some((set, invert)) = ascii_of(body) else {
                                // as a `Push`
                                push_alt!(exit.addr(), s);
                                pc = pc.wrapping_add(1);
                                continue 'vm;
                            };
                            loop {
                                s = skip_ascii(set, invert, str, s, right_range);
                                if s >= right_range || byte(str, s) < 0x80 {
                                    break;
                                }
                                if UTF8 {
                                    let (e, n) = chars(body, enc, str, s, right_range);
                                    if n != 0 {
                                        push_chars!(lo, e, s - lo + n, exit);
                                        (s, lo) = (e, e);
                                        continue;
                                    }
                                }
                                let Some(next) = step_other(body, enc, str, s, right_range) else {
                                    break;
                                };
                                // a run of characters that comes next cannot take this in
                                push_run!(lo, s + 1, s + 1 - lo, exit);
                                (s, lo) = (next, next);
                            }
                        }
                        push_run!(lo, s, s - lo + 1, exit);
                        backtracks!(1);
                        pc = exit;
                        continue 'vm;
                    }

                    // The same with a `Pop` after the step: each round leaves the stack as it was, so
                    // only the last `ALT` is pushed, and the first: where the limit is below the size
                    // of a full stack, C lets one push through and refuses the next.
                    Op::PushPopLoop { addr } => {
                        let exit = rel(pc, *addr).addr();
                        debug_assert!(ops.as_ptr_range().contains(&pc.wrapping_add(1)));
                        // SAFETY: `verify` checked that there is an operation after this one.
                        let body = unsafe { &*pc.wrapping_add(1) };
                        match end_of_run(body, enc, str, s, right_range) {
                            Some(e) => {
                                if e != s {
                                    push_alt!(exit, s);
                                    top = top.wrapping_sub(1);
                                }
                                push_alt!(exit, e);
                                break 'fail;
                            }
                            // as a `Push`
                            None => {
                                push_alt!(exit, s);
                                pc = pc.wrapping_add(1);
                                continue 'vm;
                            }
                        }
                    }

                    Op::Push { addr } => {
                        push_alt!(rel(pc, *addr).addr(), s);
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    // The four below leave out what the failure of the operations after them would only
                    // take off again; not where there is no room for it, as it makes the stack grow.
                    Op::PushStr1 { addr, c, next } => {
                        let to = rel(pc, *addr);
                        let hit = if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            unsafe { *str.get_unchecked(s) == *c }
                        } else {
                            s < right_range && *c == 0
                        };
                        if hit {
                            push_alt!(to.addr(), s);
                            s += 1;
                            pc = go(pc, *next);
                        } else if !full!() {
                            backtracks!(1);
                            pc = to;
                        } else {
                            push_alt!(to.addr(), s);
                            break 'fail;
                        }
                        continue 'vm;
                    }

                    Op::PushSet { addr, first, .. } => {
                        let to = rel(pc, *addr);
                        if can_start!(first) {
                            push_alt!(to.addr(), s);
                            pc = pc.wrapping_add(1);
                        } else {
                            backtracks!(u64::from(first.fails));
                            pc = to;
                        }
                        continue 'vm;
                    }

                    Op::PushLazy { addr, lazy, .. } => {
                        let to = rel(pc, *addr);
                        let first = &lazy.first;
                        if !lazy.is_exact
                            || goes_on_here(reg, first, str, s, right_range)
                            || can_start!(first) && can_go_on(reg, first, str, s, right_range)
                            || lacks_room!(usize::from(first.room))
                        {
                            push_alt!(to.addr(), s);
                            pc = pc.wrapping_add(1);
                            continue 'vm;
                        }
                        // Most runs are short, and those not worth a call of `lazy_run`: these are the first
                        // characters of a loop, as long as they are ASCII.
                        let mut n = 1;
                        let mut run = Lazily::ByCharacter;
                        if lazy.after.steps() == 0 {
                            for left in (0..FEW_LAZY).rev() {
                                let c = match str.get(s) {
                                    Some(&c)
                                        if s < right_range
                                            && bitset_at(&lazy.takes, u32::from(c)) =>
                                    {
                                        c
                                    }
                                    // it fails there
                                    _ => break,
                                };
                                if c >= 0x80 {
                                    let near = str.get(s + 2..s + 6).unwrap_or_default();
                                    if !near.iter().any(|&c| bitset_at(&first.set, u32::from(c))) {
                                        run = Lazily::Far;
                                    }
                                    break;
                                }
                                s += 1;
                                if can_follow(first, str, s, right_range)
                                    && can_go_on(reg, first, str, s, right_range)
                                {
                                    run = Lazily::GoesOn;
                                    break;
                                }
                                n += 1;
                                if left == 0 {
                                    run = Lazily::Far;
                                }
                            }
                        }
                        if let Lazily::Far = run {
                            run = Lazily::ByCharacter;
                            debug_assert!(ops.as_ptr_range().contains(&to));
                            // SAFETY: `verify` checked `Op::PushLazy`'s `addr` is inside
                            // `0..ops.len() - 1`.
                            let body = unsafe { &*to };
                            // with those up to here these are more than there are left
                            let most = few_enough(msa.now.backtracks_left, 0);
                            let (e, passed, can) =
                                lazy_run::<false>(reg, body, lazy, str, s, right_range, most);
                            s = e;
                            n += passed as u64;
                            if can {
                                run = Lazily::GoesOn;
                            }
                        }
                        // The end of a group that the last failure leaves in C. Nothing can tell whether it is
                        // there: back references and conditions push the ends of their groups, and those are
                        // not `mem_end`. A match reads it only after the group has ended again: where there
                        // is another way, a round of a loop or a call around the group, its start is pushed,
                        // and as that comes off the stack it puts back the end from before.
                        if first.mem_end != 0 {
                            set_end!(first.mem_end as usize, s);
                        }
                        backtracks!(n * u64::from(first.fails));
                        if let Lazily::GoesOn = run {
                            push_alt!(to.addr(), s);
                            pc = pc.wrapping_add(1);
                        } else {
                            pc = to;
                        }
                        continue 'vm;
                    }

                    Op::PushMem {
                        addr, num, first, ..
                    } => {
                        let to = rel(pc, *addr);
                        if can_start!(first) {
                            push_alt!(to.addr(), s);
                            push_mem!(STK_MEM_START, *num, s);
                            *group!(*num as usize) = [index!(top) - 1, INVALID];
                            pc = pc.wrapping_add(2);
                        } else {
                            backtracks!(u64::from(first.fails));
                            pc = to;
                        }
                        continue 'vm;
                    }

                    Op::PushTable { addr, table } => {
                        // `right_range` can be past the end: `can_start`
                        if full!() || s >= end && s < right_range {
                            push_alt!(rel(pc, *addr).addr(), s);
                            pc = pc.wrapping_add(1);
                            continue 'vm;
                        }
                        let branches = &table.branches[..];
                        let j = if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            usize::from(
                                table.by_byte[usize::from(unsafe { *str.get_unchecked(s) })],
                            )
                        } else {
                            branches.len() - 1
                        };
                        backtracks!(j as u64);
                        debug_assert!(j < branches.len());
                        // SAFETY: `verify` checked the numbers in the table.
                        let branch = go(pc, *unsafe { branches.get_unchecked(j) });
                        if let Some(after) = branches.get(j + 1) {
                            push_alt!(go(pc, *after).addr(), s);
                            pc = branch.wrapping_add(1);
                        } else {
                            pc = branch;
                        }
                        continue 'vm;
                    }

                    Op::PushSuper { addr } => {
                        push!(STK_SUPER_ALT, 0, rel(pc, *addr).addr(), s, msa.now.extra);
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::Pop => {
                        // never the bottom entry
                        assert!(index!(top) > 1);
                        top = top.wrapping_sub(1);
                        // it is where a loop goes on whose body took one character, or a mark is
                        debug_assert!(entry_at!(top).kind & STK_ALT_RUN != STK_ALT_RUN);
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::PopToMark { id } => {
                        let id = *id as u32;
                        let bottom = stack_base.wrapping_add(1);
                        while top.addr() > bottom.addr() {
                            top = top.wrapping_sub(1);
                            let e = *entry_at!(top);
                            if e.kind & STK_MASK_POP_HANDLED_TIL != 0 {
                                if e.kind == STK_MARK {
                                    if e.zid == id {
                                        if msa.now.extra != e.a {
                                            msa.now.extra = e.a;
                                            set_lim!();
                                        }
                                        break;
                                    }
                                } else if e.kind == STK_MEM_START || e.kind == STK_MEM_END {
                                    restore_mem!(e);
                                } else if e.kind == STK_RETURN {
                                    msa.now.nest = msa.now.nest.wrapping_add(1);
                                    msa.now.call_frame = e.a;
                                } else if e.kind == STK_CALL_FRAME {
                                    msa.now.nest = msa.now.nest.wrapping_sub(1);
                                    msa.now.call_frame = e.b;
                                }
                                // No callout: this is the success of a negative assertion.
                            }
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::PushOrJumpExact1 { addr, c } => {
                        let hit = if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            unsafe { *str.get_unchecked(s) == *c }
                        } else {
                            s < right_range && *c == 0
                        };
                        if hit {
                            push_alt!(rel(pc, *addr).addr(), s);
                            pc = pc.wrapping_add(1);
                        } else {
                            pc = rel(pc, *addr);
                        }
                        continue 'vm;
                    }

                    Op::PushOrJumpMem {
                        addr,
                        num,
                        c,
                        takes,
                        next,
                    } => {
                        let hit = if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            unsafe { *str.get_unchecked(s) == *c }
                        } else {
                            s < right_range && *c == 0
                        };
                        if hit {
                            push_alt!(rel(pc, *addr).addr(), s);
                            push_mem!(STK_MEM_START, *num, s);
                            *group!(*num as usize) = [index!(top) - 1, INVALID];
                            s += usize::from(*takes);
                            pc = go(pc, *next);
                        } else {
                            pc = rel(pc, *addr);
                        }
                        continue 'vm;
                    }

                    // Each time round, the `ALT` that `PushOrJumpExact1` would leave, and the byte that
                    // it has seen and `Str1` takes. It leaves the loop by the jump.
                    Op::PushOrJumpLoop { addr, c, .. } => {
                        let exit = rel(pc, *addr);
                        let lo = s;
                        s = skip_byte(*c, str, s, right_range);
                        if s > lo {
                            push_run!(lo, s, s - lo, exit);
                        }
                        pc = exit;
                        continue 'vm;
                    }

                    Op::PushIfPeekNext { addr, c } => {
                        let c = *c;
                        if s < safe_end {
                            // SAFETY: `s < safe_end <= str.len()`.
                            let b = unsafe { *str.get_unchecked(s) };
                            if c == b {
                                if right_range <= end {
                                    // SAFETY: `verify` checked `code` ends with `Op::End`, so
                                    // `PushIfPeekNext` is before `End` and `pc + 1` is in `ops`.
                                    let next_op = unsafe { &*pc.wrapping_add(1) };
                                    if let Op::PushSet {
                                        first,
                                        other: Some(d),
                                        ..
                                    } = next_op
                                    {
                                        let room = usize::from(first.room.max(OTHER_ROOM)) + 1;
                                        if *d != c
                                            && !bitset_at(&first.set, u32::from(c))
                                            && !lacks_room!(room)
                                        {
                                            // Neither branch of `PushSet` can match `c`, so C pushes
                                            // this `ALT`, fails both branches (`first.fails + 1`
                                            // backtracks), and pops straight to `addr`.
                                            backtracks!(u64::from(first.fails) + 1);
                                            pc = rel(pc, *addr);
                                            continue 'vm;
                                        }
                                    }
                                }
                                push_alt!(rel(pc, *addr).addr(), s);
                                pc = pc.wrapping_add(1);
                                continue 'vm;
                            }
                            if right_range <= end && b < 0x80 {
                                // SAFETY: `verify` checked `code` ends with `Op::End`, so `pc + 1`
                                // is in `ops`.
                                let next_op = unsafe { &*pc.wrapping_add(1) };
                                if let Op::PushSet {
                                    addr: set_addr,
                                    first,
                                    other: Some(d),
                                } = next_op
                                {
                                    let d = *d;
                                    if b == d
                                        && !bitset_at(&first.set, u32::from(b))
                                        && !lacks_room!(usize::from(first.room))
                                    {
                                        backtracks!(u64::from(first.fails));
                                        pc = rel(pc.wrapping_add(1), *set_addr);
                                        continue 'vm;
                                    }
                                    // SAFETY: `pc + 1` is `Op::PushSet`, which is before `Op::End`,
                                    // so `pc + 2` is in `ops`.
                                    let n = match unsafe { &*pc.wrapping_add(2) } {
                                        Op::CClass { bs, next } if next.0 == -2 * Next::STEP => {
                                            vm_rounds(bs, false, c, d, &str[s..safe_end])
                                        }
                                        Op::CClassNot { bs, next } if next.0 == -2 * Next::STEP => {
                                            vm_rounds(bs, true, c, d, &str[s..safe_end])
                                        }
                                        _ => 0,
                                    };
                                    if n > 0 {
                                        let used = index!(top) + msa.now.extra;
                                        let n_use = dead_run_len(
                                            n,
                                            used,
                                            msa.stack.cap,
                                            msa.match_stack_limit,
                                            usize::from(OTHER_ROOM),
                                        );
                                        if n_use > 0 {
                                            let mut need_lim = n_use > 1;
                                            if lacks_room!(n_use) {
                                                make_room!(n_use);
                                                need_lim = true;
                                            }
                                            let old_extra = msa.now.extra;
                                            write!(Entry {
                                                kind: STK_ALT_DEAD,
                                                zid: 0,
                                                a: n_use,
                                                b: 0,
                                                c: old_extra,
                                            });
                                            msa.now.extra = old_extra + (n_use - 1);
                                            if need_lim {
                                                set_lim!();
                                            }
                                            s += n_use;
                                            continue 'vm;
                                        }
                                    }
                                }
                            }
                        } else if s < right_range && c == 0 {
                            push_alt!(rel(pc, *addr).addr(), s);
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::PushIfPeekNextLoop {
                        addr,
                        c,
                        disjoint: true,
                    } => {
                        let exit = rel(pc, *addr);
                        debug_assert!(ops.as_ptr_range().contains(&pc.wrapping_add(1)));
                        // SAFETY: `verify` checked that there is an operation after this one.
                        let body = unsafe { &*pc.wrapping_add(1) };
                        if let Some(e) = end_of_run(body, enc, str, s, right_range) {
                            if e < right_range && byte(str, e) == *c {
                                if !full!() {
                                    backtracks!(1);
                                    s = e;
                                    pc = exit;
                                    continue 'vm;
                                }
                                push_alt!(exit.addr(), e);
                            }
                            break 'fail;
                        }
                        if s < right_range && *c == byte(str, s) {
                            push_alt!(exit.addr(), s);
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::PushIfPeekNextLoop {
                        addr,
                        c,
                        disjoint: false,
                    } => {
                        let exit = rel(pc, *addr);
                        debug_assert!(ops.as_ptr_range().contains(&pc.wrapping_add(1)));
                        // SAFETY: `verify` checked that there is an operation after this one.
                        let body = unsafe { &*pc.wrapping_add(1) };
                        if right_range <= end {
                            if let Some(peek) = peek_body_run(body, enc, str, s, right_range, *c) {
                                if peek.times == 0 {
                                    break 'fail;
                                }
                                if peek.times == 1 {
                                    if !full!() {
                                        backtracks!(1);
                                        s = peek.last;
                                        pc = exit;
                                        continue 'vm;
                                    }
                                    push_alt!(exit.addr(), peek.last);
                                    break 'fail;
                                }
                                if peek.can_back {
                                    if msa.now.extra == 0 {
                                        if lacks_room!(peek.times) {
                                            make_room!(peek.times);
                                        }
                                        backtracks!(1);
                                        let rem_extra = peek.times - 2;
                                        write!(Entry {
                                            kind: STK_ALT_PEEK | (u32::from(*c) << 16),
                                            zid: rem_extra as u32,
                                            a: exit.addr(),
                                            b: peek.last,
                                            c: s,
                                        });
                                        msa.now.extra = rem_extra;
                                        set_lim!();
                                        s = peek.last;
                                        pc = exit;
                                        continue 'vm;
                                    }
                                    let stop_at = peek.last + 1;
                                    let mut p = s;
                                    while let Some(off) = simd::find_byte(*c, &str[p..stop_at]) {
                                        p += off;
                                        push_alt!(exit.addr(), p);
                                        p += 1;
                                    }
                                    break 'fail;
                                }
                            }
                        }
                        loop {
                            if s < right_range && *c == byte(str, s) {
                                push_alt!(exit.addr(), s);
                            }
                            let next = match body {
                                Op::Str1 { c: d, .. } => step_byte(str, s, right_range, *d),
                                _ => step_other(body, enc, str, s, right_range),
                            };
                            match next {
                                Some(e) => s = e,
                                None => break 'fail,
                            }
                        }
                    }

                    Op::Repeat { id, addr } => {
                        push!(STK_REPEAT_INC, *id as u32, 0, 0, 0);
                        debug_assert!((*id as usize) < reg.repeat_range.len());
                        // SAFETY: `verify` checked `*id < reg.repeat_range.len()`.
                        if unsafe { reg.repeat_range.get_unchecked(*id as usize) }.lower == 0 {
                            push_alt!(rel(pc, *addr).addr(), s);
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    // All of a greedy `{lower,upper}` at once. For each count, C has a
                    // `STK_REPEAT_INC` on the stack, and from `lower` on, unless it is `upper`, an
                    // `ALT` below that. Nothing reads the counts once the loop is left.
                    Op::RepeatOne {
                        id,
                        addr,
                        lower,
                        upper,
                        ..
                    } => {
                        let (lower, upper) = (*lower as usize, *upper as usize);
                        debug_assert!(ops.as_ptr_range().contains(&pc.wrapping_add(1)));
                        // SAFETY: `verify` checked that there is an operation after this one.
                        let body = unsafe { &*pc.wrapping_add(1) };
                        let most = s + upper.min(right_range.saturating_sub(s));
                        let run_res = if let Op::Str1 { c, .. } = body {
                            let e = skip_byte(*c, str, s, most);
                            Some((e, e - s, s + lower))
                        } else if let Some((set, invert)) = ascii_of(body) {
                            let e0 = skip_ascii(set, invert, str, s, most);
                            let n0 = e0 - s;
                            if e0 >= most || byte(str, e0) < 0x80 {
                                Some((e0, n0, s + lower))
                            } else if UTF8 {
                                chars_up_to(body, enc, str, s, e0, n0, right_range, lower, upper)
                            } else {
                                step_other(body, enc, str, e0, right_range)
                                    .is_none()
                                    .then_some((e0, n0, s + lower))
                            }
                        } else {
                            None
                        };
                        let Some((e, n, lo)) = run_res else {
                            // as a `Repeat`
                            push!(STK_REPEAT_INC, *id as u32, 0, 0, 0);
                            if lower == 0 {
                                push_alt!(rel(pc, *addr).addr(), s);
                            }
                            pc = pc.wrapping_add(1);
                            continue 'vm;
                        };

                        let alts = (n + usize::from(n < upper)).saturating_sub(lower);
                        let pushed = (n + 1).saturating_add(alts);
                        if lacks_room!(pushed) {
                            grow!(pushed);
                        }
                        if n < lower {
                            break 'fail;
                        }
                        let exit = rel(pc, *addr);
                        let first_extra = msa.now.extra + lower;
                        msa.now.extra += pushed;
                        if n < upper {
                            // back to the last `ALT`, which goes on here
                            backtracks!(1);
                            // and with it the count of the last time, but not that of `Repeat`
                            msa.now.extra -= if n == 0 { 1 } else { 2 };
                        }
                        let m = n - lower;
                        let all_ascii = e - s == n;
                        match m {
                            0 => {}
                            1 => {
                                write!(Entry {
                                    kind: STK_ALT,
                                    zid: 0,
                                    a: exit.addr(),
                                    b: if all_ascii {
                                        e - 1
                                    } else {
                                        char_before(str, e)
                                    },
                                    c: first_extra + usize::from(lower == 0),
                                });
                                msa.now.extra -= 1;
                            }
                            _ if all_ascii => {
                                write!(Entry {
                                    kind: STK_ALT_RUN,
                                    zid: first_extra as u32,
                                    a: pc.addr(),
                                    b: e - 1,
                                    c: s + lower,
                                });
                                msa.now.extra -= 1;
                            }
                            _ => {
                                write!(Entry {
                                    kind: STK_ALT_RUN_CHARS,
                                    zid: (first_extra + (m - 1) * 2) as u32,
                                    a: pc.addr(),
                                    b: char_before(str, e),
                                    c: lo,
                                });
                                msa.now.extra -= 1;
                            }
                        }
                        set_lim!();
                        s = e;
                        pc = exit;
                        continue 'vm;
                    }

                    Op::RepeatNg { id, addr } => {
                        push!(STK_REPEAT_INC, *id as u32, 0, 0, 0);
                        debug_assert!((*id as usize) < reg.repeat_range.len());
                        // SAFETY: `verify` checked `*id < reg.repeat_range.len()`.
                        if unsafe { reg.repeat_range.get_unchecked(*id as usize) }.lower == 0 {
                            push_alt!(pc.wrapping_add(1).addr(), s);
                            pc = rel(pc, *addr);
                        } else {
                            pc = pc.wrapping_add(1);
                        }
                        continue 'vm;
                    }

                    Op::RepeatOneNg {
                        id,
                        addr,
                        lower,
                        upper,
                        follow,
                    } => {
                        let (lower, upper) = (*lower as usize, *upper as usize);
                        let exit = rel(pc, *addr);
                        let body_pc = pc.wrapping_add(1);
                        debug_assert!(ops.as_ptr_range().contains(&body_pc));
                        // SAFETY: `verify` checked `i + 1 < len`.
                        let body = unsafe { &*body_pc };
                        let used = index!(top) + msa.now.extra;
                        let headroom = msa
                            .stack
                            .cap
                            .saturating_sub(used.saturating_add(2 + usize::from(follow.room)));
                        if right_range <= end && headroom >= lower {
                            let Some((new_s, n, fails, can_exit)) = repeat_one_ng_run(
                                reg,
                                body,
                                follow,
                                enc,
                                str,
                                s,
                                right_range,
                                lower,
                                upper,
                                headroom,
                            ) else {
                                break 'fail;
                            };
                            if fails != 0 {
                                if follow.mem_end != 0 {
                                    set_end!(follow.mem_end as usize, new_s);
                                }
                                backtracks!(fails as u64 * u64::from(follow.fails));
                            }
                            if !can_exit {
                                break 'fail;
                            }
                            s = new_s;
                            if n != 0 {
                                msa.now.extra += n;
                                set_lim!();
                            }
                            push!(STK_REPEAT_INC, *id as u32, n, 0, 0);
                            if n < upper {
                                push_alt!(body_pc.addr(), s);
                            }
                            pc = exit;
                            continue 'vm;
                        }
                        // Fallback when `right_range > end` or stack headroom is tight.
                        push!(STK_REPEAT_INC, *id as u32, 0, 0, 0);
                        if lower == 0 {
                            push_alt!(body_pc.addr(), s);
                            pc = exit;
                        } else {
                            pc = body_pc;
                        }
                        continue 'vm;
                    }

                    Op::RepeatInc { id } => {
                        debug_assert!((*id as usize) < reg.repeat_range.len());
                        // SAFETY: `verify` checked `*id < reg.repeat_range.len()`.
                        let range = *unsafe { reg.repeat_range.get_unchecked(*id as usize) };
                        let zid = *id as u32;
                        let this = pc;
                        // as a rule the count is at the top, or one below (e.g. under an `ALT` or group)
                        let e1 = *entry_at!(top.wrapping_sub(1));
                        let mut n = if e1.kind == STK_REPEAT_INC && e1.zid == zid {
                            e1.a
                        } else if e1.kind != STK_RETURN
                            && top.addr() > stack_base.wrapping_add(1).addr()
                        {
                            let e2 = *entry_at!(top.wrapping_sub(2));
                            if e2.kind == STK_REPEAT_INC && e2.zid == zid {
                                e2.a
                            } else {
                                stack!().repeat_count(zid)
                            }
                        } else {
                            stack!().repeat_count(zid)
                        };
                        loop {
                            n += 1;
                            if n as i64 >= i64::from(range.upper) {
                                // end of repeat
                                pc = this.wrapping_add(1);
                            } else if n as i64 >= i64::from(range.lower) {
                                push_alt!(this.wrapping_add(1).addr(), s);
                                pc = at(range.pcode);
                            } else {
                                pc = at(range.pcode);
                            }
                            push!(STK_REPEAT_INC, zid, n, 0, 0);
                            // A body of one byte that leads straight back here is matched
                            // without dispatching; it fails as it would.
                            if pc.wrapping_add(1) == this {
                                debug_assert!(ops.as_ptr_range().contains(&pc));
                                // SAFETY: `pc` is `range.pcode`, which `verify` checked.
                                if let Op::Str1 { c, .. } = unsafe { &*pc } {
                                    if s < safe_end {
                                        // SAFETY: `s < safe_end <= str.len()`.
                                        if unsafe { *str.get_unchecked(s) } != *c {
                                            break 'fail;
                                        }
                                        s += 1;
                                        continue;
                                    }
                                    if s < right_range && *c == 0 {
                                        s += 1;
                                        continue;
                                    }
                                    break 'fail;
                                }
                            }
                            continue 'vm;
                        }
                    }

                    Op::RepeatIncNg { id } => {
                        debug_assert!((*id as usize) < reg.repeat_range.len());
                        // SAFETY: `verify` checked `*id < reg.repeat_range.len()`.
                        let range = *unsafe { reg.repeat_range.get_unchecked(*id as usize) };
                        let zid = *id as u32;
                        let e1 = *entry_at!(top.wrapping_sub(1));
                        let n = if e1.kind == STK_REPEAT_INC && e1.zid == zid {
                            e1.a
                        } else if e1.kind != STK_RETURN
                            && top.addr() > stack_base.wrapping_add(1).addr()
                        {
                            let e2 = *entry_at!(top.wrapping_sub(2));
                            if e2.kind == STK_REPEAT_INC && e2.zid == zid {
                                e2.a
                            } else {
                                stack!().repeat_count(zid)
                            }
                        } else {
                            stack!().repeat_count(zid)
                        } + 1;
                        push!(STK_REPEAT_INC, zid, n, 0, 0);
                        if n as i64 == i64::from(range.upper) {
                            pc = pc.wrapping_add(1);
                        } else if n as i64 >= i64::from(range.lower) {
                            push_alt!(at(range.pcode).addr(), s);
                            pc = pc.wrapping_add(1);
                        } else {
                            pc = at(range.pcode);
                        }
                        continue 'vm;
                    }

                    Op::Call { addr } => {
                        if msa.now.nest == MAX_NEST_LEVEL {
                            break 'fail;
                        }
                        msa.now.nest += 1;
                        let prev = msa.now.call_frame;
                        push!(STK_CALL_FRAME, 0, pc.wrapping_add(1).addr(), prev, 0);
                        msa.now.call_frame = index!(top) - 1;
                        pc = at(*addr);
                        continue 'vm;
                    }

                    Op::Return => {
                        let k = msa.now.call_frame;
                        assert!(k < index!(top));
                        let frame = entry!(k);
                        assert_eq!(frame.kind, STK_CALL_FRAME);
                        msa.now.call_frame = frame.b;
                        pc = first.with_addr(frame.a);
                        push!(STK_RETURN, 0, k, 0, 0);
                        msa.now.nest = msa.now.nest.wrapping_sub(1);
                        continue 'vm;
                    }

                    Op::StepBackStart {
                        initial,
                        remaining,
                        addr,
                    } => {
                        if *initial != 0 {
                            let init = *initial as usize;
                            if init > s {
                                break 'fail;
                            }
                            if !UTF8 || (s <= end && str[s - init..s].iter().all(|&b| b < 0x80)) {
                                s -= init;
                            } else {
                                match onigenc_step_back(enc, str, 0, s, *initial as i32) {
                                    Some(p) => s = p,
                                    None => break 'fail,
                                }
                            }
                        }
                        if *remaining != 0 {
                            push!(
                                STK_ALT,
                                *remaining,
                                pc.wrapping_add(1).addr(),
                                s,
                                msa.now.extra
                            );
                            pc = rel(pc, *addr);
                        } else {
                            pc = pc.wrapping_add(1);
                        }
                        continue 'vm;
                    }

                    Op::StepBackNext => {
                        // the remaining count, in the entry just popped, which is where the top
                        // is now (C reads `stk->zid`)
                        let mut left = if !full!() {
                            entry_at!(top).zid
                        } else {
                            msa.stack.buf.get(index!(top)).map_or(0, |e| e.zid)
                        };
                        if left != INFINITE_LEN {
                            left = left.wrapping_sub(1);
                        }
                        if s == 0 {
                            break 'fail;
                        }
                        if !UTF8
                            || (s <= end && {
                                // SAFETY: `0 < s <= end == str.len()`, so `s - 1 < str.len()`.
                                unsafe { *str.get_unchecked(s - 1) < 0x80 }
                            })
                        {
                            s -= 1;
                        } else {
                            match onigenc_step_back(enc, str, 0, s, 1) {
                                Some(p) => s = p,
                                None => break 'fail,
                            }
                        }
                        if left != 0 {
                            push!(STK_ALT, left, pc.addr(), s, msa.now.extra);
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::CutToMark { id, restore_pos } => {
                        let id = *id as u32;
                        let mut k = top;
                        // the bottom entry is never a mark, and is not to be voided
                        let bottom = stack_base.wrapping_add(1);
                        while k.addr() > bottom.addr() {
                            k = k.wrapping_sub(1);
                            let e = entry_at!(k);
                            if e.kind & STK_MASK_TO_VOID_TARGET != 0 {
                                if e.kind != STK_MARK {
                                    e.kind = STK_VOID;
                                } else if e.zid == id {
                                    e.kind = STK_VOID;
                                    break;
                                }
                            }
                        }
                        // the compiler has always put a mark there; `k == top` is an empty stack
                        if *restore_pos && k.addr() < top.addr() {
                            s = entry_at!(k).b;
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::Mark { id, save_pos } => {
                        let pos = if *save_pos { s } else { 0 };
                        push!(STK_MARK, *id as u32, msa.now.extra, pos, 0);
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::SaveVal { kind, id } => {
                        match *kind {
                            SAVE_KEEP | SAVE_S => {
                                push!(STK_SAVE_VAL, *id as u32, *kind as usize, s, 0);
                            }
                            SAVE_RIGHT_RANGE => {
                                push!(
                                    STK_SAVE_VAL,
                                    *id as u32,
                                    SAVE_RIGHT_RANGE as usize,
                                    right_range,
                                    0
                                );
                            }
                            _ => {}
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::UpdateVar { kind, id, clear } => {
                        match *kind {
                            UPDATE_VAR_RIGHT_RANGE_TO_S => set_right_range!(s),
                            UPDATE_VAR_RIGHT_RANGE_INIT => set_right_range!(msa.now.in_right_range),
                            _ => {
                                let k = index!(top);
                                msa.stack.top = k;
                                let (ns, nr) = update_var_from_stack(
                                    msa,
                                    *kind,
                                    *id as u32,
                                    *clear,
                                    s,
                                    right_range,
                                );
                                refresh_ptrs!(k);
                                s = ns;
                                set_right_range!(nr);
                            }
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    // Callouts of contents have no function here.
                    Op::CalloutContents { .. } => {
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::CalloutName { num, id } => {
                        let k = index!(top);
                        let (r, push_ret) = exec_callout_name(msa, *num, *id);
                        refresh_ptrs!(k);
                        match r {
                            ONIG_CALLOUT_FAIL => break 'fail,
                            ONIG_CALLOUT_SUCCESS => {}
                            _ => ret!(r),
                        }
                        if push_ret {
                            push!(STK_CALLOUT, *id as u32, *num as usize, 0, 0);
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }

                    Op::Fail => {}

                    Op::Finish => {
                        if has!(ONIG_OPTION_FIND_LONGEST) {
                            msa.now.best_len = ONIG_MISMATCH as isize;
                        }
                        break 'vm;
                    }
                }
            }

            // fail: fast path when the topmost entry is a plain `STK_ALT`
            let p = top.wrapping_sub(1);
            let top_e = *entry_at!(p);
            if top_e.kind == STK_ALT {
                top = p;
                backtracks!(1);
                if p == stack_base {
                    ret!(ONIG_MISMATCH);
                }
                debug_assert!(msa.now.extra != 0 || top_e.c == 0);
                if msa.now.extra != 0 && top_e.c != msa.now.extra {
                    msa.now.extra = top_e.c;
                    set_lim!();
                }
                s = top_e.b;
                pc = first.with_addr(top_e.a);
                continue 'vm;
            }

            loop {
                // down to the last alternative
                match pop_level {
                    StackPopLevel::Free => loop {
                        top = top.wrapping_sub(1);
                        if entry_at!(top).kind & STK_ALT_FLAG != 0 {
                            break;
                        }
                    },
                    StackPopLevel::MemStart => loop {
                        top = top.wrapping_sub(1);
                        let e = entry_at!(top);
                        if e.kind & STK_ALT_FLAG != 0 {
                            break;
                        } else if e.kind == STK_MEM_START {
                            restore_mem!(e);
                        }
                    },
                    StackPopLevel::All => loop {
                        top = top.wrapping_sub(1);
                        let e = entry_at!(top);
                        if e.kind & STK_ALT_FLAG != 0 {
                            break;
                        } else if e.kind & STK_MASK_POP_HANDLED != 0 {
                            match e.kind {
                                STK_MEM_START | STK_MEM_END => restore_mem!(e),
                                STK_RETURN => {
                                    msa.now.nest = msa.now.nest.wrapping_add(1);
                                    msa.now.call_frame = e.a;
                                }
                                STK_CALL_FRAME => {
                                    msa.now.nest = msa.now.nest.wrapping_sub(1);
                                    msa.now.call_frame = e.b;
                                }
                                STK_CALLOUT => {
                                    let (id, num) = (e.zid as i32, e.a as i32);
                                    let k = index!(top);
                                    let err = exec_callout_retract(msa, id, num);
                                    refresh_ptrs!(k);
                                    if err != 0 {
                                        ret!(err);
                                    }
                                }
                                _ => {}
                            }
                        }
                    },
                }
                let e = entry_at!(top);
                if e.kind & STK_ALT_RUN != STK_ALT_RUN {
                    backtracks!(1);
                    if top == stack_base {
                        ret!(ONIG_MISMATCH);
                    }
                    debug_assert!(msa.now.extra != 0 || e.c == 0);
                    if msa.now.extra != 0 && e.c != msa.now.extra {
                        msa.now.extra = e.c;
                        set_lim!();
                    }
                    s = e.b;
                    pc = first.with_addr(e.a);
                    break;
                }

                if e.kind == STK_ALT_DEAD {
                    if msa.now.extra != e.c {
                        msa.now.extra = e.c;
                        set_lim!();
                    }
                    backtracks!(e.a as u64);
                    continue;
                }

                if e.kind & 0xffff == STK_ALT_PEEK {
                    let needle = (e.kind >> 16) as u8;
                    let lo = e.c;
                    let Some(off) = simd::rfind_byte(needle, &str[lo..e.b]) else {
                        ret!(ONIGERR_STACK_BUG);
                    };
                    let p = lo + off;
                    backtracks!(1);
                    if e.zid > 0 {
                        e.zid -= 1;
                        e.b = p;
                        msa.now.extra = e.zid as usize;
                        top = top.wrapping_add(1);
                    } else {
                        msa.now.extra = 0;
                    }
                    set_lim!();
                    s = p;
                    pc = first.with_addr(e.a);
                    break;
                }

                // Down the run to where what follows the loop can succeed: at the others it would
                // fail, and come back here.
                pc = first.with_addr(e.a);
                debug_assert!(ops.as_ptr_range().contains(&pc));
                // SAFETY: the address is that of the operation that pushed the entry.
                // `each` is how many entries C has for a place.
                // `under` is how many it has more under the first place than the entry has.
                let (addr, follow, each, under) = match unsafe { &*pc } {
                    Op::PushLoop { addr, follow } | Op::PushOrJumpLoop { addr, follow, .. } => {
                        (*addr, follow, 1, 0)
                    }
                    Op::AnyCharStar { follow } | Op::AnyCharMlStar { follow } => (1, follow, 1, 0),
                    Op::RepeatOne {
                        addr,
                        follow,
                        lower,
                        ..
                    } => (*addr, follow, 2, usize::from(*lower == 0)),
                    _ => ret!(ONIGERR_STACK_BUG),
                };
                let (lo, hi) = (e.c, e.b);
                msa.now.extra = e.zid as usize;
                if e.kind == STK_ALT_RUN_CHARS {
                    let (place, passed) = if follow.room != 0
                        && !has_room(
                            msa,
                            index!(top) + usize::from(hi == lo) * under,
                            follow.room,
                        ) {
                        (Some(hi), 0)
                    } else {
                        last_char(reg, follow, str, lo, hi, right_range)
                    };
                    if let Some(p) = place {
                        backtracks!(passed as u64 * u64::from(follow.fails) + 1);
                        msa.now.extra -= passed * each;
                        if p > lo {
                            e.zid = (msa.now.extra - each) as u32;
                            msa.now.extra -= 1;
                            e.b = char_before(str, p);
                            top = top.wrapping_add(1);
                        } else {
                            msa.now.extra += under;
                        }
                        set_lim!();
                        s = p;
                        pc = rel(pc, addr);
                        break;
                    }
                    backtracks!(passed as u64 * u64::from(follow.fails));
                    msa.now.extra -= (passed - 1) * each;
                    set_lim!();
                    if follow.mem_end != 0 {
                        set_end!(follow.mem_end as usize, lo);
                    }
                    continue;
                }
                let place = if (follow.room != 0
                    && !has_room(msa, index!(top) + (hi - lo) * each, follow.room))
                    || (hi < safe_end && follow.then == 0 && {
                        // SAFETY: `hi < safe_end <= str.len()`.
                        bitset_at(&follow.set, u32::from(unsafe { *str.get_unchecked(hi) }))
                    }) {
                    Some(hi)
                } else {
                    last_place_apart(reg, follow, str, lo, hi, right_range)
                };
                match place {
                    Some(p) => {
                        if p > lo {
                            e.b = p - 1;
                            top = top.wrapping_add(1);
                            msa.now.extra += (p - lo) * each - 1;
                        } else {
                            msa.now.extra += under;
                        }
                        set_lim!();
                        backtracks!((hi - p) as u64 * u64::from(follow.fails) + 1);
                        s = p;
                        pc = rel(pc, addr);
                        break;
                    }
                    None => {
                        set_lim!();
                        backtracks!((hi - lo + 1) as u64 * u64::from(follow.fails));
                        if follow.mem_end != 0 {
                            set_end!(follow.mem_end as usize, lo);
                        }
                    }
                }
            }
        }

        ret!(msa.now.best_len);
    }
    msa.now.backtracks_left = u64::MAX;
    ret!(msa.now.limit_err)
}

/// Counts consecutive ASCII bytes in `rest` matching the class (`bs`, `is_not`) that equal neither
/// `c` nor `d`, for compressing `PushIfPeekNext` + `PushSet { other: Some(d) }` loops.
#[inline]
fn vm_rounds(bs: &BitSet, is_not: bool, c: u8, d: u8, rest: &[u8]) -> usize {
    const NEAR: usize = 8;
    let near = rest.len().min(NEAR);
    let mut n = 0;
    while n < near {
        let b = rest[n];
        if b >= 0x80 || b == c || b == d || bitset_at(bs, u32::from(b)) == is_not {
            return n;
        }
        n += 1;
    }
    if n < rest.len() {
        let tail = &rest[n..];
        if tail.len() >= 16 {
            n += rounds_far(bs, is_not, c, d, tail);
        } else {
            while n < rest.len() {
                let b = rest[n];
                if b >= 0x80 || b == c || b == d || bitset_at(bs, u32::from(b)) == is_not {
                    break;
                }
                n += 1;
            }
        }
    }
    n
}

/// How many of `n` dead `ALT`s can be compressed into a single `STK_ALT_DEAD` while keeping at
/// least `other_room` entries of headroom below C's stack `cap`, so backtracking through them can
/// never trigger `stack_double`.
#[inline(always)]
fn dead_run_len(n: usize, used: usize, cap: usize, limit: u32, other_room: usize) -> usize {
    let need = used.saturating_add(n).saturating_add(other_room);
    if need <= cap {
        return n;
    }
    if limit != 0 && need > limit as usize {
        return cap.saturating_sub(used.saturating_add(other_room));
    }
    let mut next_cap = cap;
    let target = used.saturating_add(n);
    while next_cap < target {
        let Some(doubled) = next_cap.checked_mul(2) else {
            return n;
        };
        if doubled > u32::MAX as usize {
            return n;
        }
        next_cap = doubled;
    }
    if limit != 0 {
        next_cap = next_cap.min(limit as usize);
    }
    if need <= next_cap {
        n
    } else {
        next_cap.saturating_sub(used.saturating_add(other_room))
    }
}

/// How many entries there is room for from the address `top` up to `lim`, which can be below it.
///
/// To compare with that, and not the bytes of so many entries with the bytes that there are: where
/// addresses have 32 bits, a text can be so long that the entries for a run in it are more bytes
/// than a `usize` can say.
#[inline(always)]
fn entries_between(top: usize, lim: usize) -> usize {
    lim.saturating_sub(top) / size_of::<Entry>()
}

/// `Stack::grow` for `n` entries of C's above the `top` first ones.
///
/// It takes all of `msa` so that the compiler does not keep what is there in registers.
#[cold]
#[inline(never)]
fn grow(msa: &mut MatchArg<'_>, top: usize, n: usize) -> Result<(), i32> {
    msa.stack.top = top;
    msa.stack.extra = msa.now.extra;
    msa.stack.grow(n, msa.match_stack_limit)
}

/// Whether C's stack has room for `room` entries above `used` and those of `extra`.
#[inline(always)]
fn has_room(msa: &MatchArg<'_>, used: usize, room: u16) -> bool {
    used + msa.now.extra + usize::from(room) <= msa.stack.cap
}

fn callouts<'a>(reg: &'a Regex, data: &'a mut [CalloutData], counter: u64) -> Callouts<'a> {
    Callouts { reg, data, counter }
}

/// Outlined `Op::BackrefMulti` / `Op::BackrefMultiIc`.
#[cold]
#[inline(never)]
fn exec_backref_multi(
    msa: &mut MatchArg<'_>,
    ns: &[i32],
    ic: bool,
    s: usize,
    right_range: usize,
) -> Option<usize> {
    let reg = msa.reg;
    let str = msa.str;
    let stack = &*msa.stack;
    let mems = &*msa.mem;
    for &m in ns {
        let m = m as usize;
        let [start_stk, end_stk] = mems[m];
        if end_stk == INVALID || start_stk == INVALID {
            continue;
        }
        let pstart = if mem_status_at(reg.push_mem_start, m as i32) {
            stack.pstr_at(start_stk)
        } else {
            start_stk
        };
        let pend = if mem_status_at(reg.push_mem_end, m as i32) {
            stack.pstr_at(end_stk)
        } else {
            end_stk
        };
        let n = pend as isize - pstart as isize;
        if n != 0 {
            if s as isize + n > right_range as isize {
                continue;
            }
            if ic {
                let mut swork = s;
                if !string_cmp_ic(reg.enc, reg.case_fold_flag, str, pstart, &mut swork, n) {
                    continue;
                }
                return Some(swork);
            }
            if !same_bytes(str, s, pstart, n) {
                continue;
            }
            return Some(s + n.max(0) as usize);
        }
        return Some(s);
    }
    None
}

/// Outlined stack-search cases of `Op::UpdateVar`.
#[cold]
#[inline(never)]
fn update_var_from_stack(
    msa: &mut MatchArg<'_>,
    kind: i32,
    id: u32,
    clear: bool,
    mut s: usize,
    mut right_range: usize,
) -> (usize, usize) {
    match kind {
        UPDATE_VAR_KEEP_FROM_STACK_LAST => {
            let mut found = false;
            let k = msa.stack.find_down(|e| {
                found = e.kind == STK_SAVE_VAL && e.a == SAVE_KEEP as usize;
                found
            });
            if found {
                msa.now.keep = msa.stack.at(k).b;
            }
        }
        UPDATE_VAR_S_FROM_STACK => {
            if let Some(k) = msa.stack.get_save_val(SAVE_S, id) {
                s = msa.stack.at(k).b;
            }
        }
        UPDATE_VAR_RIGHT_RANGE_FROM_S_STACK | UPDATE_VAR_RIGHT_RANGE_FROM_STACK => {
            let save_type = if kind == UPDATE_VAR_RIGHT_RANGE_FROM_S_STACK {
                SAVE_S
            } else {
                SAVE_RIGHT_RANGE
            };
            if let Some(k) = msa.stack.get_save_val(save_type, id) {
                right_range = msa.stack.at(k).b;
                if clear {
                    msa.stack.buf[k].kind = STK_VOID;
                }
            }
        }
        _ => {}
    }
    (s, right_range)
}

/// Outlined `Op::CalloutName`: returns `(status_or_err, push_retraction)`.
#[cold]
#[inline(never)]
fn exec_callout_name(msa: &mut MatchArg<'_>, num: i32, id: i32) -> (i32, bool) {
    let e = &msa.reg.extra.callouts[num as usize - 1];
    let in_ = e.in_;
    if in_ & ONIG_CALLOUT_IN_PROGRESS != 0 {
        let r = callouts(msa.reg, msa.callout_data, msa.match_at_call_counter).call(id, num, false);
        if r != ONIG_CALLOUT_SUCCESS {
            return (
                if r == ONIG_CALLOUT_FAIL {
                    ONIG_CALLOUT_FAIL
                } else if r > 0 {
                    ONIGERR_INVALID_ARGUMENT
                } else {
                    r
                },
                false,
            );
        }
    }
    (ONIG_CALLOUT_SUCCESS, in_ & ONIG_CALLOUT_IN_RETRACTION != 0)
}

/// Outlined `STK_CALLOUT` retraction: returns 0 on continue, or a negative error code.
#[cold]
#[inline(never)]
fn exec_callout_retract(msa: &mut MatchArg<'_>, id: i32, num: i32) -> i32 {
    let r = callouts(msa.reg, msa.callout_data, msa.match_at_call_counter).call(id, num, true);
    if r != ONIG_CALLOUT_FAIL && r != ONIG_CALLOUT_SUCCESS {
        if r > 0 {
            ONIGERR_INVALID_ARGUMENT
        } else {
            r
        }
    } else {
        0
    }
}

/// The groups of a match, to the region.
#[inline(never)]
fn put_groups(msa: &mut MatchArg<'_>) {
    let (reg, stack) = (msa.reg, &*msa.stack);
    let Some(region) = msa.region.as_deref_mut() else {
        return;
    };
    let n = reg.num_mem as usize + 1;
    let to = region.beg[..n].iter_mut().zip(&mut region.end[..n]);
    if (reg.push_mem_start | reg.push_mem_end) == 0 {
        for ((beg, end), at) in to.zip(&msa.mem[..n]).skip(1) {
            (*beg, *end) = if at[1] != INVALID {
                (at[0] as isize, at[1] as isize)
            } else {
                (ONIG_REGION_NOTPOS as isize, ONIG_REGION_NOTPOS as isize)
            };
        }
        return;
    }
    for (i, ((beg, end), at)) in to.zip(&msa.mem[..n]).enumerate().skip(1) {
        let place = |pushed: MemStatusType, at: usize| {
            if mem_status_at(pushed, i as i32) {
                stack.pstr_at(at)
            } else {
                at
            }
        };
        (*beg, *end) = if at[1] != INVALID {
            (
                place(reg.push_mem_start, at[0]) as isize,
                place(reg.push_mem_end, at[1]) as isize,
            )
        } else {
            (ONIG_REGION_NOTPOS as isize, ONIG_REGION_NOTPOS as isize)
        };
    }
}

/// The operations that only look at the text and move in it, in general: `run` itself knows what
/// most of them do about ASCII. Apart, because all that is in `run` competes for the registers
/// of its loop.
#[inline(never)]
pub(super) fn step(
    op: &Op,
    enc: Encoding,
    str: &[u8],
    mut s: usize,
    right_range: usize,
) -> Option<usize> {
    let end = str.len();
    match op {
        Op::CClassMbNot { mb } => {
            if s >= right_range {
                return None;
            }
            let len = enc.mbc_enc_len(str, s);
            if len == 1 {
                s += 1;
            } else if s + len > right_range {
                s = end;
            } else {
                let ss = s;
                s += len;
                if mb.contains(enc.mbc_to_code(str, ss, s)) {
                    return None;
                }
            }
            Some(s)
        }

        Op::CClassMixNot { bs, mb } => {
            if s >= right_range {
                return None;
            }
            let c = byte(str, s);
            let len = enc.mbc_enc_len_byte(c);
            if len != 1 {
                if s + len > right_range {
                    s = end;
                } else {
                    let ss = s;
                    s += len;
                    if mb.contains(enc.mbc_to_code(str, ss, s)) {
                        return None;
                    }
                }
            } else {
                if bitset_at(bs, u32::from(c)) {
                    return None;
                }
                s += 1;
            }
            Some(s)
        }

        Op::WordAscii => {
            if s >= right_range || !enc.is_mbc_word_ascii(str, s, end) {
                return None;
            }
            s += enc.mbc_enc_len(str, s);
            Some(s)
        }

        Op::NoWord => {
            if s >= right_range || enc.is_mbc_word(str, s, end) {
                return None;
            }
            s += enc.mbc_enc_len(str, s);
            Some(s)
        }

        Op::NoWordAscii => {
            if s >= right_range || enc.is_mbc_word_ascii(str, s, end) {
                return None;
            }
            s += enc.mbc_enc_len(str, s);
            Some(s)
        }

        Op::WordBoundary { mode } => {
            let word = |p| is_word(enc, str, p, end, *mode);
            match onigenc_get_prev_char_head(enc, str, 0, s) {
                None => {
                    if s >= right_range || !word(s) {
                        return None;
                    }
                }
                Some(sprev) => {
                    if s == end {
                        if !word(sprev) {
                            return None;
                        }
                    } else if word(s) == word(sprev) {
                        return None;
                    }
                }
            }
            Some(s)
        }

        Op::NoWordBoundary { mode } => {
            let word = |p| is_word(enc, str, p, end, *mode);
            match onigenc_get_prev_char_head(enc, str, 0, s) {
                None => {
                    if s < right_range && word(s) {
                        return None;
                    }
                }
                Some(sprev) => {
                    if s == end {
                        if word(sprev) {
                            return None;
                        }
                    } else if word(s) != word(sprev) {
                        return None;
                    }
                }
            }
            Some(s)
        }

        Op::WordBegin { mode } => {
            let word = |p| is_word(enc, str, p, end, *mode);
            if s >= right_range
                || !word(s)
                || onigenc_get_prev_char_head(enc, str, 0, s).is_some_and(word)
            {
                return None;
            }
            Some(s)
        }

        Op::WordEnd { mode } => {
            let word = |p| is_word(enc, str, p, end, *mode);
            if !onigenc_get_prev_char_head(enc, str, 0, s).is_some_and(word)
                || (s != end && word(s))
            {
                return None;
            }
            Some(s)
        }

        Op::TextSegmentBoundary { kind, not } => {
            let prev = || onigenc_get_prev_char_head(enc, str, 0, s);
            let is_break = match kind {
                // what the below comes to between two of these
                TextSegmentBoundaryType::ExtendedGraphemeCluster
                    if ascii_pair(str, s).is_some() =>
                {
                    ascii_pair(str, s) != Some((b'\r', b'\n'))
                }
                TextSegmentBoundaryType::ExtendedGraphemeCluster => {
                    onigenc_egcb_is_break_position(enc, str, s, prev(), 0, end)
                }
                TextSegmentBoundaryType::Word => {
                    onigenc_wb_is_break_position(enc, str, s, prev(), 0, end)
                }
            };
            if is_break == *not {
                return None;
            }
            Some(s)
        }

        Op::Move { n } => {
            let n = *n;
            if n < 0 {
                s = onigenc_step_back(enc, str, 0, s, -n)?;
            } else {
                let mut left = n;
                while left > 0 {
                    s += enc.mbc_enc_len(str, s);
                    if s > end || (s == end && left != 1) {
                        return None;
                    }
                    left -= 1;
                }
            }
            Some(s)
        }

        _ => None,
    }
}

// The operations that take one character: where they leave off, or `None` for failure.

#[inline(always)]
pub(super) fn step_byte(str: &[u8], s: usize, right_range: usize, c: u8) -> Option<usize> {
    (s < right_range && byte(str, s) == c).then(|| s + 1)
}

#[inline(always)]
pub(super) fn step_mb(
    enc: Encoding,
    str: &[u8],
    s: usize,
    right_range: usize,
    mb: &Ranges,
) -> Option<usize> {
    if s >= right_range {
        return None;
    }
    let len = enc.mbc_enc_len(str, s);
    if len == 1 {
        return None;
    }
    let next = s + len;
    (next <= right_range && mb.contains(enc.mbc_to_code(str, s, next))).then_some(next)
}

#[inline(always)]
pub(super) fn step_cclass(
    enc: Encoding,
    str: &[u8],
    s: usize,
    right_range: usize,
    bs: &BitSet,
) -> Option<usize> {
    if s >= right_range {
        return None;
    }
    let c = byte(str, s);
    let ok = bitset_at(bs, u32::from(c)) && (c < 0x80 || enc.mbc_enc_len_byte(c) == 1);
    ok.then(|| s + 1)
}

#[inline(always)]
pub(super) fn step_cclass_not(
    enc: Encoding,
    str: &[u8],
    s: usize,
    right_range: usize,
    bs: &BitSet,
) -> Option<usize> {
    if s >= right_range {
        return None;
    }
    let c = byte(str, s);
    if bitset_at(bs, u32::from(c)) {
        None
    } else if c < 0x80 {
        Some(s + 1)
    } else {
        Some(s + enc.mbc_enc_len_byte(c))
    }
}

#[inline(always)]
pub(super) fn step_mix(
    enc: Encoding,
    str: &[u8],
    s: usize,
    right_range: usize,
    bs: &BitSet,
    mb: &Ranges,
) -> Option<usize> {
    /// What is not ASCII.
    #[inline(never)]
    fn other(
        enc: Encoding,
        str: &[u8],
        s: usize,
        right_range: usize,
        bs: &BitSet,
        mb: &Ranges,
    ) -> Option<usize> {
        let c = byte(str, s);
        let len = enc.mbc_enc_len_byte(c);
        if len != 1 {
            let next = s + len;
            (next <= right_range && mb.contains(enc.mbc_to_code(str, s, next))).then_some(next)
        } else {
            bitset_at(bs, u32::from(c)).then(|| s + 1)
        }
    }

    if s >= right_range {
        return None;
    }
    let c = byte(str, s);
    if c < 0x80 {
        bitset_at(bs, u32::from(c)).then(|| s + 1)
    } else {
        other(enc, str, s, right_range, bs, mb)
    }
}

#[inline(always)]
pub(super) fn step_word(enc: Encoding, str: &[u8], s: usize, right_range: usize) -> Option<usize> {
    #[inline(never)]
    fn other(enc: Encoding, str: &[u8], s: usize) -> Option<usize> {
        enc.is_mbc_word(str, s, str.len())
            .then(|| s + enc.mbc_enc_len(str, s))
    }

    if s >= right_range {
        return None;
    }
    let c = byte(str, s);
    if c < 0x80 {
        ascii_word(c).then(|| s + 1)
    } else {
        other(enc, str, s)
    }
}

/// The step of `body`, one of the operations that `ascii_of` knows, over what is not ASCII.
#[inline(never)]
pub(super) fn step_other(
    body: &Op,
    enc: Encoding,
    str: &[u8],
    s: usize,
    right_range: usize,
) -> Option<usize> {
    match body {
        Op::CClass { bs, .. } => step_cclass(enc, str, s, right_range, bs),
        Op::CClassMix { bs, mb, .. } => step_mix(enc, str, s, right_range, bs, mb),
        Op::CClassNot { bs, .. } => step_cclass_not(enc, str, s, right_range, bs),
        Op::CClassMb { mb } => step_mb(enc, str, s, right_range, mb),
        Op::Word { .. } => step_word(enc, str, s, right_range),
        Op::AnyChar | Op::AnyCharMl => {
            let newline = matches!(body, Op::AnyChar) && byte(str, s) == b'\n';
            let e = s + enc.mbc_enc_len(str, s);
            (s < right_range && !newline && e <= right_range).then_some(e)
        }
        _ => step(body, enc, str, s, right_range),
    }
}

/// Up to where `body`, an operation as for `step_other` or a `.*`, takes the characters from `s`
/// on, and how many those are: ASCII and well-formed ones of more bytes only, whose starts
/// `char_before` finds again.
#[inline(never)]
pub(super) fn chars(
    body: &Op,
    enc: Encoding,
    str: &[u8],
    s: usize,
    right_range: usize,
) -> (usize, usize) {
    #[inline(always)]
    fn scan(
        str: &[u8],
        mut s: usize,
        right_range: usize,
        (set, invert): (&Ascii, u32),
        takes: impl Fn(u8, OnigCodePoint) -> bool,
    ) -> (usize, usize) {
        let trail = |c: u8| OnigCodePoint::from(c & 0x3f);
        let str = str.get(..right_range).unwrap_or(str);
        let mut n = 0;
        while let Some(rest @ &[a, ..]) = str.get(s..) {
            let len = if a < 0x80 {
                if (set[usize::from(a >> 5)] ^ invert) & 1 << (a & 0x1f) == 0 {
                    break;
                }
                1
            } else {
                let (len, code) = match *rest {
                    [0xc0..=0xdf, b @ 0x80..=0xbf, ..] => {
                        (2, OnigCodePoint::from(a & 0x1f) << 6 | trail(b))
                    }
                    [0xe0..=0xef, b @ 0x80..=0xbf, c @ 0x80..=0xbf, ..] => (
                        3,
                        OnigCodePoint::from(a & 0x0f) << 12 | trail(b) << 6 | trail(c),
                    ),
                    [0xf0..=0xf4, b @ 0x80..=0xbf, c @ 0x80..=0xbf, d @ 0x80..=0xbf, ..] => (
                        4,
                        OnigCodePoint::from(a & 0x07) << 18
                            | trail(b) << 12
                            | trail(c) << 6
                            | trail(d),
                    ),
                    _ => break,
                };
                if !takes(a, code) {
                    break;
                }
                len
            };
            s += len;
            n += 1;
        }
        (s, n)
    }

    #[inline(always)]
    fn scan_any(str: &[u8], mut s: usize, right_range: usize, stop: Option<u8>) -> (usize, usize) {
        let str = str.get(..right_range).unwrap_or(str);
        let mut n = 0;
        if let Some(rest) = str.get(s..) {
            if rest.len() >= 16 {
                let (done, count) = crate::simd::scan_utf8_any(rest, stop);
                s += done;
                n += count;
            }
        }
        while let Some(rest @ &[a, ..]) = str.get(s..) {
            let len = if a < 0x80 {
                if Some(a) == stop {
                    break;
                }
                1
            } else {
                match *rest {
                    [0xc0..=0xdf, 0x80..=0xbf, ..] => 2,
                    [0xe0..=0xef, 0x80..=0xbf, 0x80..=0xbf, ..] => 3,
                    [0xf0..=0xf4, 0x80..=0xbf, 0x80..=0xbf, 0x80..=0xbf, ..] => 4,
                    _ => break,
                }
            };
            s += len;
            n += 1;
        }
        (s, n)
    }

    #[inline(always)]
    fn scan_not(str: &[u8], mut s: usize, right_range: usize, bs: &BitSet) -> (usize, usize) {
        let str = str.get(..right_range).unwrap_or(str);
        let mut n = 0;
        if let Some(rest) = str.get(s..) {
            if rest.len() >= 16 {
                let (done, count) = crate::simd::scan_utf8_set(rest, bs);
                s += done;
                n += count;
            }
        }
        while let Some(rest @ &[a, ..]) = str.get(s..) {
            if bitset_at(bs, u32::from(a)) {
                break;
            }
            let len = if a < 0x80 {
                1
            } else {
                match *rest {
                    [0xc0..=0xdf, 0x80..=0xbf, ..] => 2,
                    [0xe0..=0xef, 0x80..=0xbf, 0x80..=0xbf, ..] => 3,
                    [0xf0..=0xf4, 0x80..=0xbf, 0x80..=0xbf, 0x80..=0xbf, ..] => 4,
                    _ => break,
                }
            };
            s += len;
            n += 1;
        }
        (s, n)
    }

    if enc != Encoding::Utf8 {
        return (s, 0);
    }
    let Some(ascii) = ascii_of(body) else {
        return (s, 0);
    };
    match body {
        Op::AnyCharStar { .. } | Op::AnyChar => scan_any(str, s, right_range, Some(b'\n')),
        Op::AnyCharMlStar { .. } | Op::AnyCharMl => scan_any(str, s, right_range, None),
        Op::CClassMix { mb, .. } | Op::CClassMb { mb } => {
            scan(str, s, right_range, ascii, |_, code| mb.contains(code))
        }
        Op::CClassMixNot { mb, .. } | Op::CClassMbNot { mb } => {
            scan(str, s, right_range, ascii, |_, code| !mb.contains(code))
        }
        Op::CClassNot { bs, .. } => {
            if *bs == [0; BITSET_REAL_SIZE] {
                scan_any(str, s, right_range, None)
            } else if let Some(stop) = only_byte(bs).filter(|&b| b < 0x80) {
                scan_any(str, s, right_range, Some(stop))
            } else {
                scan_not(str, s, right_range, bs)
            }
        }
        Op::Word { .. } => scan(str, s, right_range, ascii, |_, code| enc.is_code_word(code)),
        Op::NoWord => scan(str, s, right_range, ascii, |_, code| {
            !enc.is_code_word(code)
        }),
        // one that is longer than it has to be can stand for an ASCII character
        Op::NoWordAscii => scan(str, s, right_range, ascii, |_, code| {
            u8::try_from(code).map_or(true, |c| !ascii_word(c))
        }),
        _ => (s, 0),
    }
}

/// Bounded UTF-8 character scan for `Op::RepeatOne`: continues from `(e, n)` (after `n` ASCII
/// bytes starting at `s`) up to `upper` characters, tracking the byte offset `lo` of the
/// `lower`-th character. Returns `None` if a malformed UTF-8 sequence is encountered that
/// `step_other` would accept (falling back to `Op::Repeat` for exact parity).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn chars_up_to(
    body: &Op,
    enc: Encoding,
    str: &[u8],
    s: usize,
    mut e: usize,
    mut n: usize,
    right_range: usize,
    lower: usize,
    upper: usize,
) -> Option<(usize, usize, usize)> {
    let (set, invert) = ascii_of(body)?;
    let cap = right_range.min(str.len());
    let mut lo = if n >= lower { s + lower } else { 0 };

    if n >= lower {
        let rem = upper - n;
        if rem >= 16 && cap.saturating_sub(e) >= 16 {
            let slice = &str[e..cap.min(e.saturating_add(rem))];
            let (done, count) = match body {
                Op::AnyChar => simd::scan_utf8_any(slice, Some(b'\n')),
                Op::AnyCharMl => simd::scan_utf8_any(slice, None),
                Op::CClassNot { bs, .. } if *bs == [0; BITSET_REAL_SIZE] => {
                    simd::scan_utf8_any(slice, None)
                }
                Op::CClassNot { bs, .. } => {
                    if let Some(stop) = only_byte(bs).filter(|&b| b < 0x80) {
                        simd::scan_utf8_any(slice, Some(stop))
                    } else {
                        simd::scan_utf8_set(slice, bs)
                    }
                }
                _ => (0, 0),
            };
            e += done;
            n += count;
        }
    }

    let trail = |c: u8| OnigCodePoint::from(c & 0x3f);
    let bounded = &str[..cap];
    while n < upper {
        let Some(rest @ &[a, ..]) = bounded.get(e..) else {
            if e < right_range && step_other(body, enc, str, e, right_range).is_some() {
                return None;
            }
            break;
        };
        let len = if a < 0x80 {
            if (set[usize::from(a >> 5)] ^ invert) & 1 << (a & 0x1f) == 0 {
                break;
            }
            1
        } else {
            let (len, code) = match *rest {
                [0xc0..=0xdf, b @ 0x80..=0xbf, ..] => {
                    (2, OnigCodePoint::from(a & 0x1f) << 6 | trail(b))
                }
                [0xe0..=0xef, b @ 0x80..=0xbf, c @ 0x80..=0xbf, ..] => (
                    3,
                    OnigCodePoint::from(a & 0x0f) << 12 | trail(b) << 6 | trail(c),
                ),
                [0xf0..=0xf4, b @ 0x80..=0xbf, c @ 0x80..=0xbf, d @ 0x80..=0xbf, ..] => (
                    4,
                    OnigCodePoint::from(a & 0x07) << 18 | trail(b) << 12 | trail(c) << 6 | trail(d),
                ),
                _ => {
                    if step_other(body, enc, str, e, right_range).is_some() {
                        return None;
                    }
                    break;
                }
            };
            let takes = match body {
                Op::AnyChar | Op::AnyCharMl => true,
                Op::CClass { .. } => false,
                Op::CClassMix { mb, .. } | Op::CClassMb { mb } => mb.contains(code),
                Op::CClassMixNot { mb, .. } | Op::CClassMbNot { mb } => !mb.contains(code),
                Op::CClassNot { bs, .. } => !bitset_at(bs, u32::from(a)),
                Op::Word { .. } => enc.is_code_word(code),
                Op::NoWord => !enc.is_code_word(code),
                _ => {
                    if step_other(body, enc, str, e, right_range).is_some() {
                        return None;
                    }
                    break;
                }
            };
            if !takes {
                break;
            }
            len
        };
        if n == lower {
            lo = e;
        }
        e += len;
        n += 1;
    }
    Some((e, n, lo))
}

/// If `set` has exactly one bit set, returns that byte.
#[inline]
pub(super) fn only_byte(set: &BitSet) -> Option<u8> {
    let mut found = None;
    for (w, &bits) in set.iter().enumerate() {
        if bits != 0 {
            if found.is_some() || bits & (bits - 1) != 0 {
                return None;
            }
            found = Some((w as u8) * 32 + bits.trailing_zeros() as u8);
        }
    }
    found
}

/// The start of the character that ends at `p`, one that `chars` has passed.
#[inline]
pub(super) fn char_before(str: &[u8], p: usize) -> usize {
    let mut p = p - 1;
    while p > 0 && byte(str, p) & 0xc0 == 0x80 {
        p -= 1;
    }
    p
}

/// `last_place` for characters, and how many there are after it.
#[inline(never)]
pub(super) fn last_char(
    reg: &Regex,
    follow: &Follow,
    str: &[u8],
    lo: usize,
    hi: usize,
    right_range: usize,
) -> (Option<usize>, usize) {
    let then = second(reg, follow);
    // it is one character long at least, so before the end
    let can = |p: usize| {
        can_follow(follow, str, p, right_range) && can_go_on(reg, follow, str, p, right_range)
    };
    let (mut p, mut n) = (hi, 0);
    for _ in 0..BY_ONE {
        if can(p) {
            return (Some(p), n);
        }
        n += 1;
        if p <= lo {
            return (None, n);
        }
        p = char_before(str, p);
    }

    // Further away, for the bytes that start a character and that there are fewer of: those that
    // come after the one that follows the loop, or those that it starts with. In clean UTF-8
    // (which `STK_ALT_RUN_CHARS`/`RUN_CHARS` guarantees), lead bytes `0xc0..=0xf4` only appear at
    // character starts, so sparse non-ASCII sets can use SIMD too.
    let starts = |set: &BitSet| {
        let mut set = *set;
        set[4..6].fill(0);
        set[7] &= 0x001f_ffff;
        let mb = set[6].count_ones() + set[7].count_ones();
        (mb <= 4).then_some(set)
    };
    let weight = |set: &BitSet| {
        let ascii: u32 = set[..4].iter().map(|w| w.count_ones()).sum();
        let mb = set[6].count_ones() + set[7].count_ones();
        ascii + mb * 4
    };
    let after = then.and_then(starts);
    let first = starts(&follow.set);
    let (use_after, set) = match (after, first) {
        (Some(a), Some(f)) if weight(&a) <= weight(&f) => (true, a),
        (_, Some(f)) => (false, f),
        (Some(a), None) => (true, a),
        (None, None) => loop {
            if can(p) {
                return (Some(p), n);
            }
            n += 1;
            if p <= lo {
                return (None, n);
            }
            p = char_before(str, p);
        },
    };
    let starts_in = |t: &[u8]| {
        t.iter()
            .map(|&c| usize::from((c as i8) >= -64))
            .sum::<usize>()
    };
    // the places from `p` on have been passed, except `p` itself
    if can(p) {
        return (Some(p), n);
    }
    n += 1;
    if set == [0; BITSET_REAL_SIZE] {
        return (None, n + starts_in(&str[lo..p]));
    }
    let single = only_byte(&set);
    let rfind_in = |hay: &[u8]| match single {
        Some(c) => crate::simd::rfind_byte(c, hay),
        None => crate::simd::rfind(&set, hay),
    };
    while p > lo {
        let found = if use_after {
            rfind_in(&str[lo + 1..=p]).map(|q| char_before(str, lo + 1 + q))
        } else {
            rfind_in(&str[lo..p]).map(|q| lo + q)
        };
        let Some(q) = found else {
            return (None, n + starts_in(&str[lo..p]));
        };
        n += starts_in(&str[q + 1..p]);
        if can(q) {
            return (Some(q), n);
        }
        n += 1;
        p = q;
    }
    (None, n)
}

/// So many places are looked at one after another before a call for the rest is worth it.
const BY_ONE: usize = 8;

/// So many characters of a lazy loop, before a call of `lazy_run` is.
const FEW_LAZY: usize = 4;

/// How it goes on from a lazy loop, where what comes after it cannot match.
enum Lazily {
    /// With the next character of the loop.
    ByCharacter,
    /// The same, and there can be many of them.
    Far,
    /// With what comes after it, which can match here.
    GoesOn,
}

/// The words of a `BitSet` that have the ASCII characters.
pub(super) type Ascii = [u32; 4];

/// The ASCII characters of `Op::Word`.
const ASCII_WORD: Ascii = [0, 0x03ff_0000, 0x87ff_fffe, 0x07ff_fffe];
pub(super) const ASCII_ALL: Ascii = [!0; 4];
pub(super) const ASCII_NOT_NEWLINE: Ascii = [!(1 << 0x0a), !0, !0, !0];

/// The ASCII characters that `body` takes, an operation for one character of a class: those of
/// the first with the bits of the second flipped.
#[inline(always)]
pub(super) fn ascii_of(body: &Op) -> Option<(&Ascii, u32)> {
    let (bs, invert) = match body {
        Op::CClass { bs, .. } | Op::CClassMix { bs, .. } => (bs, 0),
        Op::CClassNot { bs, .. } => (bs, !0),
        Op::Word { .. } | Op::WordAscii => return Some((&ASCII_WORD, 0)),
        Op::NoWord | Op::NoWordAscii => return Some((&ASCII_WORD, !0)),
        Op::CClassMixNot { bs, .. } => (bs, !0),
        Op::CClassMb { .. } => return Some((&ASCII_ALL, !0)),
        Op::CClassMbNot { .. } | Op::AnyCharMl | Op::AnyCharMlStar { .. } => {
            return Some((&ASCII_ALL, 0))
        }
        Op::AnyChar | Op::AnyCharStar { .. } => return Some((&ASCII_NOT_NEWLINE, 0)),
        _ => return None,
    };
    Some((bs.first_chunk()?, invert))
}

/// How many bytes to look at one at a time before looking at many at a time.
const NEAR: usize = 16;

/// The first place from `s` on that has a byte of `stop`, or `right_range`, which is past the end
/// of the text in a backward search from a character that is cut off there.
fn find_stop(stop: &BitSet, str: &[u8], s: usize, right_range: usize) -> usize {
    let end = right_range.min(str.len());
    let rest = str.get(s..end).unwrap_or(&[]);
    if let Some(i) = simd::find(stop, rest) {
        return s + i;
    }
    let past = s + rest.len();
    if past < right_range && !bitset_at(stop, u32::from(byte(str, past))) {
        // they are all the same there
        return right_range;
    }
    past
}

/// The first place from `s` on that has no ASCII character of `set`, as `ascii_of` gives it, or
/// `right_range`.
#[inline(always)]
pub(super) fn skip_ascii(
    set: &Ascii,
    invert: u32,
    str: &[u8],
    mut s: usize,
    right_range: usize,
) -> usize {
    #[cold]
    #[inline(never)]
    fn far(set: &Ascii, invert: u32, str: &[u8], s: usize, right_range: usize) -> usize {
        let ascii_stop = [
            !(set[0] ^ invert),
            !(set[1] ^ invert),
            !(set[2] ^ invert),
            !(set[3] ^ invert),
        ];
        if let Some((c1, c2)) = simd::up_to_two_ascii(&ascii_stop) {
            let end = right_range.min(str.len());
            let rest = str.get(s..end).unwrap_or(&[]);
            if let Some(i) = simd::find_non_ascii_or_bytes(c1, c2, rest) {
                return s + i;
            }
            let past = s + rest.len();
            if past < right_range {
                let b = byte(str, past);
                if b < 0x80 && Some(b) != c1 && Some(b) != c2 {
                    return right_range;
                }
            }
            return past;
        }
        // what is not in it, and all that is not ASCII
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
        find_stop(&stop, str, s, right_range)
    }

    let end = right_range.min(str.len());
    if s < end {
        let near = end.min(s + NEAR);
        for &c in &str[s..near] {
            if c >= 0x80 || (set[usize::from(c >> 5)] ^ invert) & 1 << (c & 0x1f) == 0 {
                return s;
            }
            s += 1;
        }
    }
    if s < right_range {
        far(set, invert, str, s, right_range)
    } else {
        s
    }
}

/// The first place from `s` on that has not the byte `c`, or `right_range`.
#[inline(always)]
pub(super) fn skip_byte(c: u8, str: &[u8], mut s: usize, right_range: usize) -> usize {
    #[cold]
    #[inline(never)]
    fn far(c: u8, str: &[u8], s: usize, right_range: usize) -> usize {
        let end = right_range.min(str.len());
        let rest = str.get(s..end).unwrap_or(&[]);
        if let Some(i) = simd::find_not_byte(c, rest) {
            return s + i;
        }
        let past = s + rest.len();
        if past < right_range && byte(str, past) == c {
            return right_range;
        }
        past
    }

    let end = right_range.min(str.len());
    if s < end {
        let near = end.min(s + NEAR);
        for &b in &str[s..near] {
            if b != c {
                return s;
            }
            s += 1;
        }
    }
    if s < right_range {
        far(c, str, s, right_range)
    } else {
        s
    }
}

/// Where `body` first fails when it is repeated from `s` on; `None` if it is not one that this
/// knows.
#[inline(never)]
fn end_of_run(
    body: &Op,
    enc: Encoding,
    str: &[u8],
    mut s: usize,
    right_range: usize,
) -> Option<usize> {
    if let Op::Str1 { c, .. } = body {
        return Some(skip_byte(*c, str, s, right_range));
    }
    let (set, invert) = ascii_of(body)?;
    loop {
        s = skip_ascii(set, invert, str, s, right_range);
        if s >= right_range || byte(str, s) < 0x80 {
            return Some(s);
        }
        let (e, n) = chars(body, enc, str, s, right_range);
        if n != 0 {
            s = e;
            continue;
        }
        match step_other(body, enc, str, s, right_range) {
            Some(next) => s = next,
            None => return Some(s),
        }
    }
}

/// The last place from `lo` to `hi`, characters of one byte, where what follows the loop can succeed.
#[inline(always)]
pub(super) fn last_place(
    reg: &Regex,
    follow: &Follow,
    str: &[u8],
    lo: usize,
    hi: usize,
    right_range: usize,
) -> Option<usize> {
    // Most are short, or can go on from the first place: nothing is to be kept for a call.
    if let (true, Some(t)) = (hi < right_range, str.get(lo..=hi)) {
        if let (0, 0..BY_ONE) = (follow.then, hi - lo) {
            let mut n = t.len();
            while let Some(&c) = n.checked_sub(1).and_then(|n| t.get(n)) {
                n -= 1;
                if bitset_at(&follow.set, u32::from(c)) {
                    return Some(lo + n);
                }
            }
            return None;
        }
        if can_be_at(follow, second(reg, follow), str, hi, right_range) {
            return Some(hi);
        }
    }
    last_place_far(reg, follow, str, lo, hi, right_range)
}

/// `last_place` for `run`, which would have too few registers with it in there.
#[inline(never)]
pub(super) fn last_place_apart(
    reg: &Regex,
    follow: &Follow,
    str: &[u8],
    lo: usize,
    hi: usize,
    right_range: usize,
) -> Option<usize> {
    last_place(reg, follow, str, lo, hi, right_range)
}

/// `last_place` for all others.
#[inline(never)]
fn last_place_far(
    reg: &Regex,
    follow: &Follow,
    str: &[u8],
    lo: usize,
    hi: usize,
    right_range: usize,
) -> Option<usize> {
    let then = second(reg, follow);
    let can = |p: usize| can_be_at(follow, then, str, p, right_range);
    let near = lo.max((hi + 1).saturating_sub(BY_ONE));
    if let Some(p) = (near..=hi).rev().find(|&p| can(p)) {
        return Some(p);
    }
    if near == lo {
        return None;
    }
    // from here on there is a byte in the range after each place
    match (then, str.get(lo..=near)) {
        (_, None) => (lo..near).rev().find(|&p| can(p)),
        _ if near >= right_range => (lo..near).rev().find(|&p| can(p)),
        (None, Some(t)) => crate::simd::rfind(&follow.set, &t[..near - lo]).map(|p| lo + p),
        (Some(then), Some(t)) => crate::simd::rfind_pair(&follow.set, then, t).map(|p| lo + p),
    }
}

/// Whether what `follow` is of can succeed at `p`, a place that a loop has come to, by the byte
/// there and the one after it.
#[inline(always)]
fn can_be_at(
    follow: &Follow,
    then: Option<&BitSet>,
    str: &[u8],
    p: usize,
    right_range: usize,
) -> bool {
    can_follow(follow, str, p, right_range)
        // a byte that is not ASCII can be a character for the loop, and only a part of one for
        // what comes after it
        && then.is_none_or(|then| {
            str.get(p).is_none_or(|&c| c >= 0x80) || can_then(then, str, p + 1, right_range)
        })
}

/// Whether what `follow` is of can succeed at `p`, by the byte there.
#[inline(always)]
fn can_follow(follow: &Follow, str: &[u8], p: usize, right_range: usize) -> bool {
    if p < right_range {
        // past the end anything can be
        str.get(p)
            .is_none_or(|&c| bitset_at(&follow.set, u32::from(c)))
    } else {
        follow.at_end
    }
}

/// Whether it can go on at `p`, after its first character.
#[inline(always)]
fn can_then(then: &BitSet, str: &[u8], p: usize, right_range: usize) -> bool {
    p >= right_range || str.get(p).is_none_or(|&c| bitset_at(then, u32::from(c)))
}

/// Offset of the first byte in `rest` matching `stop`, using `find_non_ascii_or_bytes` when
/// `stop` stops on all non-ASCII bytes and at most two ASCII bytes.
#[cold]
#[inline(never)]
pub(super) fn find_lazy_ascii_stop(stop: &BitSet, rest: &[u8]) -> usize {
    if stop[4..] == [!0; 4] {
        if let Some((c1, c2)) = simd::up_to_two_ascii(&[stop[0], stop[1], stop[2], stop[3]]) {
            return simd::find_non_ascii_or_bytes(c1, c2, rest).unwrap_or(rest.len());
        }
    }
    simd::find(stop, rest).unwrap_or(rest.len())
}

/// Offset of the first byte in `block[1..]` matching the 2-byte `(stop, then)` pair, clamped by
/// the first non-ASCII or non-`takes` byte in `block[1..]`. `block.len() >= 16` and `block[0]` is
/// already known to be ASCII and in `takes`. Scans exponentially growing blocks so a nearby
/// non-`takes` delimiter (such as `\n` or `/`) does not trigger a full-haystack `find_pair` scan.
#[cold]
#[inline(never)]
fn find_lazy_ascii_pair(stop: &BitSet, then_set: &BitSet, takes: &BitSet, block: &[u8]) -> usize {
    const BLOCK: usize = 64;
    let not_taken: BitSet = [!takes[0], !takes[1], !takes[2], !takes[3], !0, !0, !0, !0];
    let mut pos = 1;
    let mut len = BLOCK;
    while block.len() - pos > 1 {
        let slice = &block[pos..block.len().min(pos.saturating_add(len))];
        let pair = simd::find_pair(stop, then_set, slice);
        let n = pair.unwrap_or(slice.len() - 1);
        let nt = find_lazy_ascii_stop(&not_taken, &slice[..n]);
        if nt < n {
            return pos + nt;
        }
        pos += n;
        if pair.is_some() {
            return pos;
        }
        len = len.saturating_mul(2);
    }
    pos
}

/// Goes on in a lazy loop from `s`, where what follows it, `lazy.first`, has failed: to the next
/// place where that can succeed, or the last one that `body`, which takes one character, comes to.
/// How often it has failed on the way, that last place included, and whether it can succeed there.
/// It goes no further than to the first place from `most` on, as if it could there, if it
/// `HAS_MARK`, and else than until it has failed `most` times, which is 1 or more.
#[inline(never)]
pub(super) fn lazy_run<const HAS_MARK: bool>(
    reg: &Regex,
    body: &Op,
    lazy: &Lazy,
    str: &[u8],
    mut s: usize,
    right_range: usize,
    most: usize,
) -> (usize, usize, bool) {
    let follow = &lazy.first;
    let ascii = ascii_of(body);
    let then = second(reg, follow);
    let cap_end = right_range.min(str.len());
    let utf8_stop: Option<BitSet> = if reg.enc == Encoding::Utf8 {
        match body {
            Op::AnyChar => {
                let mut st = follow.set;
                bitset_set_bit(&mut st, u32::from(b'\n'));
                Some(st)
            }
            Op::AnyCharMl => Some(follow.set),
            Op::CClassNot { bs, .. } => Some(core::array::from_fn(|w| follow.set[w] | bs[w])),
            _ => None,
        }
    } else {
        None
    };
    let mut n = 0;
    while s < right_range {
        let Some(&c) = str.get(s) else {
            break;
        };
        let limit_end = if HAS_MARK {
            cap_end.min(most)
        } else {
            cap_end.min(s.saturating_add(most.saturating_sub(n)))
        };
        if limit_end.saturating_sub(s) >= 16 {
            let (bytes, chars) = if c < 0x80 {
                if !bitset_at(&lazy.stop, u32::from(c)) {
                    let off = find_lazy_ascii_stop(&lazy.stop, &str[s..limit_end]);
                    (off, off)
                } else if let Some(then_set) = then {
                    let next_b = str[s + 1];
                    if next_b < 0x80
                        && bitset_at(&lazy.takes, u32::from(c))
                        && bitset_at(&lazy.takes, u32::from(next_b))
                    {
                        let off = find_lazy_ascii_pair(
                            &lazy.stop,
                            then_set,
                            &lazy.takes,
                            &str[s..limit_end],
                        );
                        (off, off)
                    } else {
                        (0, 0)
                    }
                } else {
                    (0, 0)
                }
            } else if let Some(ref stop_set) = utf8_stop {
                if !bitset_at(stop_set, u32::from(c)) {
                    simd::scan_utf8_set(&str[s..limit_end], stop_set)
                } else {
                    (0, 0)
                }
            } else {
                (0, 0)
            };
            if bytes > 0 {
                s += bytes;
                n += chars - 1;
                if HAS_MARK && s >= most
                    || can_follow(follow, str, s, right_range)
                        && then.is_none_or(|_| can_go_on(reg, follow, str, s, right_range))
                {
                    return (s, n, true);
                }
                n += 1;
                if !HAS_MARK && n >= most {
                    break;
                }
                continue;
            }
        }
        let next = match (ascii, body) {
            (Some((set, invert)), _) if c < 0x80 => {
                ((set[usize::from(c >> 5)] ^ invert) & 1 << (c & 0x1f) != 0).then_some(s + 1)
            }
            (_, Op::Str1 { c: d, .. }) => (c == *d).then_some(s + 1),
            _ => step_other(body, reg.enc, str, s, right_range),
        };
        let Some(next) = next else {
            break;
        };
        s = next;
        if HAS_MARK && s >= most
            || can_follow(follow, str, s, right_range)
                && then.is_none_or(|_| can_go_on(reg, follow, str, s, right_range))
        {
            return (s, n, true);
        }
        n += 1;
        if !HAS_MARK && n >= most {
            break;
        }
    }
    (s, n, false)
}

/// Whether `follow` can succeed at `p` by its first byte and optional second byte (`Follow::then`).
#[inline(always)]
pub(super) fn can_be_at_follow(
    reg: &Regex,
    follow: &Follow,
    str: &[u8],
    p: usize,
    right_range: usize,
) -> bool {
    can_be_at(follow, second(reg, follow), str, p, right_range)
}

/// Out-of-line bounded lazy repeat execution for `Op::RepeatOneNg` in `vm::run`.
/// Returns `None` if mandatory `lower` iterations fail, or `Some((new_s, n, fails, can_exit))`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn repeat_one_ng_run(
    reg: &Regex,
    body: &Op,
    follow: &Follow,
    enc: Encoding,
    str: &[u8],
    s: usize,
    right_range: usize,
    lower: usize,
    upper: usize,
    headroom: usize,
) -> Option<(usize, usize, usize, bool)> {
    let mut cur = s;
    let mut n = 0usize;
    if lower != 0 {
        let most = cur.saturating_add(lower).min(right_range);
        let e0 = if let Op::Str1 { c, .. } = body {
            skip_byte(*c, str, cur, most)
        } else if let Some((set, invert)) = ascii_of(body) {
            skip_ascii(set, invert, str, cur, most)
        } else {
            cur
        };
        n = e0 - cur;
        cur = e0;
        while n < lower {
            let next = match body {
                Op::Str1 { c, .. } => step_byte(str, cur, right_range, *c),
                _ => step_other(body, enc, str, cur, right_range),
            };
            let next = next?;
            cur = next;
            n += 1;
        }
    }
    let rem = (upper - n).min(headroom - n);
    let (new_s, steps, can_exit) = if rem != 0 {
        lazy_repeat_scan(reg, body, follow, enc, str, cur, right_range, rem)
    } else {
        (cur, 0, true)
    };
    let fails = steps + usize::from(!can_exit);
    let total = n + steps;
    if can_exit
        && total == upper
        && follow.mem_end == 0
        && follow.fails == 1
        && !can_be_at(follow, second(reg, follow), str, new_s, right_range)
    {
        return Some((new_s, total, fails, false));
    }
    Some((new_s, total, fails, can_exit))
}

/// Scans up to `max_steps` characters of `body` in a bounded lazy loop (`Op::RepeatOneNg`),
/// stopping at the first position where `follow` can succeed, or where `body` fails.
///
/// Requires `right_range <= str.len()`.
///
/// Returns `(new_s, steps, can_exit)`:
/// - `steps` (`<= max_steps`) characters were consumed, each after `follow` failed at its start.
/// - `can_exit == true`: either `follow` can succeed at `new_s`, or `steps == max_steps`.
/// - `can_exit == false`: `follow` failed at `new_s` AND `body` failed at `new_s` (so `follow`
///   failed `steps + 1` times in total, and the loop cannot match).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn lazy_repeat_scan(
    reg: &Regex,
    body: &Op,
    follow: &Follow,
    enc: Encoding,
    str: &[u8],
    mut s: usize,
    right_range: usize,
    max_steps: usize,
) -> (usize, usize, bool) {
    let then = second(reg, follow);
    let ascii = ascii_of(body);
    let mut steps = 0;
    loop {
        if steps == max_steps {
            return (s, steps, true);
        }
        if s >= right_range {
            return (s, steps, follow.at_end);
        }
        if let Some((set, invert)) = ascii {
            let lim = right_range.min(s.saturating_add(max_steps - steps));
            while s < lim {
                let c = str[s];
                if c >= 0x80 {
                    break;
                }
                if bitset_at(&follow.set, u32::from(c))
                    && then.is_none_or(|t| can_then(t, str, s + 1, right_range))
                {
                    return (s, steps, true);
                }
                if (set[usize::from(c >> 5)] ^ invert) & (1 << (c & 0x1f)) == 0 {
                    return (s, steps, false);
                }
                s += 1;
                steps += 1;
            }
            if steps == max_steps {
                return (s, steps, true);
            }
            if s >= right_range {
                return (s, steps, follow.at_end);
            }
        } else if let Op::Str1 { c: d, .. } = *body {
            let lim = right_range.min(s.saturating_add(max_steps - steps));
            while s < lim {
                let c = str[s];
                if bitset_at(&follow.set, u32::from(c))
                    && (c >= 0x80 || then.is_none_or(|t| can_then(t, str, s + 1, right_range)))
                {
                    return (s, steps, true);
                }
                if c != d {
                    return (s, steps, false);
                }
                s += 1;
                steps += 1;
            }
            if steps == max_steps {
                return (s, steps, true);
            }
            if s >= right_range {
                return (s, steps, follow.at_end);
            }
        }
        if can_follow(follow, str, s, right_range)
            && then.is_none_or(|_| can_go_on(reg, follow, str, s, right_range))
        {
            return (s, steps, true);
        }
        let next = match body {
            Op::Str1 { c: d, .. } => step_byte(str, s, right_range, *d),
            _ => step_other(body, enc, str, s, right_range),
        };
        let Some(next) = next else {
            return (s, steps, false);
        };
        s = next;
        steps += 1;
    }
}

/// How many places a lazy loop may pass at once with `made` of `all` backtracks: with these made as well,
/// each of them one or more, it is `all` or more.
#[inline(always)]
pub(super) fn few_enough(all: u64, made: u64) -> usize {
    usize::try_from(all.saturating_sub(made).max(1)).unwrap_or(usize::MAX)
}

/// Whether there is an ASCII character at `s` that `follow` can start with, and after it one that it
/// can go on with. If not, that says nothing.
#[inline(always)]
pub(super) fn goes_on_here(
    reg: &Regex,
    follow: &Follow,
    str: &[u8],
    s: usize,
    right_range: usize,
) -> bool {
    let (Some(&c), Some(&d)) = (str.get(s), str.get(s + 1)) else {
        return false;
    };
    s + 1 < right_range
        && c < 0x80
        && bitset_at(&follow.set, u32::from(c))
        && (follow.then == 0
            || second(reg, follow).is_none_or(|then| bitset_at(then, u32::from(d))))
}

/// Whether what `follow` is of can go on after the character at `s`, as far as that is known.
#[inline(always)]
pub(super) fn can_go_on(
    reg: &Regex,
    follow: &Follow,
    str: &[u8],
    s: usize,
    right_range: usize,
) -> bool {
    follow.then == 0
        || second(reg, follow).is_none_or(|then| {
            str.get(s).is_none_or(|&c| {
                let n = if c < 0x80 {
                    1
                } else {
                    reg.enc.mbc_enc_len(str, s)
                };
                can_then(then, str, s + n, right_range)
            })
        })
}

/// The bytes that `Follow::then` stands for.
#[inline(always)]
pub(super) fn second<'a>(reg: &'a Regex, follow: &Follow) -> Option<&'a BitSet> {
    reg.seconds.get(usize::from(follow.then).wrapping_sub(1))
}

#[inline]
fn rel(pc: *const Op, addr: i32) -> *const Op {
    pc.wrapping_offset(addr as isize)
}

#[inline(always)]
fn go(pc: *const Op, next: Next) -> *const Op {
    pc.wrapping_byte_offset(next.0 as isize)
}

/// The bytes on both sides of `s`, if both are ASCII characters.
#[inline(always)]
pub(super) fn ascii_pair(str: &[u8], s: usize) -> Option<(u8, u8)> {
    let (a, b) = (*str.get(s.wrapping_sub(1))?, *str.get(s)?);
    ((a | b) < 0x80).then_some((a, b))
}

#[inline(always)]
pub(super) fn ascii_word(c: u8) -> bool {
    c < 0x80 && ASCII_WORD[usize::from(c >> 5)] & 1 << (c & 0x1f) != 0
}

/// `IS_MBC_WORD_ASCII_MODE`.
#[inline]
fn is_word(enc: Encoding, s: &[u8], p: usize, end: usize, ascii: bool) -> bool {
    if ascii {
        enc.is_mbc_word_ascii(s, p, end)
    } else {
        enc.is_mbc_word(s, p, end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_word_has_the_ascii_characters_of_word() {
        for c in 0..128u8 {
            let word = Encoding::Utf8.is_mbc_word(&[c], 0, 1);
            assert_eq!(ascii_word(c), word, "{c:#x}");
        }
    }

    /// As many entries as are 2^32 bytes, or 2^64, and a few: the bytes would be few.
    #[test]
    fn room_is_counted_in_entries() {
        let size = size_of::<Entry>();
        let n = usize::MAX / size + 2;
        assert!(n.wrapping_mul(size) < 2 * size);
        assert_eq!(entries_between(4096, 4096 + 100 * size), 100);
        assert!(n > entries_between(4096, 4096 + 100 * size));
        assert_eq!(entries_between(4096 + size, 4096), 0);
    }
}
