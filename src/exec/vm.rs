//! `match_at`.

use super::callout::{CalloutData, Callouts, ONIG_CALLOUT_FAIL, ONIG_CALLOUT_SUCCESS};
use super::stack::*;
use super::{fill, Region};
use crate::compile::{CheckPositionType, Next, Op, Regex, StackPopLevel, TextSegmentBoundaryType};
use crate::enc::{
    onig_is_in_code_range, onigenc_egcb_is_break_position, onigenc_get_prev_char_head,
    onigenc_step_back, onigenc_wb_is_break_position, Encoding, ONIGENC_MBC_CASE_FOLD_MAXLEN,
};
use crate::parse::{
    SAVE_KEEP, SAVE_RIGHT_RANGE, SAVE_S, UPDATE_VAR_KEEP_FROM_STACK_LAST,
    UPDATE_VAR_RIGHT_RANGE_FROM_STACK, UPDATE_VAR_RIGHT_RANGE_FROM_S_STACK,
    UPDATE_VAR_RIGHT_RANGE_INIT, UPDATE_VAR_RIGHT_RANGE_TO_S, UPDATE_VAR_S_FROM_STACK,
};
use crate::simd;
use crate::types::*;

/// The byte code position of the entry at the bottom of the stack (`FinishCode`).
const FINISH: usize = usize::MAX;

/// `DEFAULT_SUBEXP_CALL_MAX_NEST_LEVEL`.
const MAX_NEST_LEVEL: u32 = DEFAULT_SUBEXP_CALL_MAX_NEST_LEVEL as u32;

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
    /// `mem_start_stk` and `mem_end_stk`: a stack index or a position, by
    /// `push_mem_start` and `push_mem_end`.
    pub(super) mem_start: &'a mut [usize],
    pub(super) mem_end: &'a mut [usize],
}

/// `PTR_NUM_SIZE`.
pub(super) fn ptr_num(reg: &Regex) -> usize {
    (reg.num_mem as usize + 1) * 2
}

/// The byte at `p`; zero past the end, which only a truncated character reaches.
#[inline(always)]
fn byte(s: &[u8], p: usize) -> u8 {
    match s.get(p) {
        Some(&c) => c,
        None => 0,
    }
}

#[inline]
fn string_cmp_ic(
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
    while s1 < end1 {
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
fn same_bytes(s: &[u8], a: usize, b: usize, n: isize) -> bool {
    let n = n.max(0) as usize;
    match (s.get(a..a.wrapping_add(n)), s.get(b..b.wrapping_add(n))) {
        (Some(x), Some(y)) => x == y,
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
    fn get_mem_start(&self, mnum: u32) -> usize {
        let mut level = 0;
        self.find_down(|e| {
            if e.kind & STK_MASK_MEM_END_OR_MARK != 0 && e.zid == mnum {
                level += 1;
            } else if e.kind == STK_MEM_START && e.zid == mnum {
                if level == 0 {
                    return true;
                }
                level -= 1;
            }
            false
        })
    }

    /// `STACK_GET_SAVE_VAL_TYPE_LAST_ID`: the last saved value of this call level.
    fn get_save_val(&self, stype: i32, sid: u32) -> Option<usize> {
        let mut level = 0;
        let mut found = false;
        let k = self.find_down(|e| {
            if e.kind == STK_SAVE_VAL && e.a == stype as usize && e.zid == sid {
                found = level == 0;
                return found;
            } else if e.kind == STK_CALL_FRAME {
                level -= 1;
            } else if e.kind == STK_RETURN {
                level += 1;
            }
            false
        });
        found.then_some(k)
    }

    /// `STACK_GET_REPEAT_COUNT`: the count of the innermost repeat `sid` of this call level.
    #[inline]
    fn repeat_count(&self, sid: u32) -> usize {
        let mut down = self.buf[..self.top].iter().rev();
        while let Some(e) = down.next() {
            if e.kind == STK_REPEAT_INC {
                if e.zid == sid {
                    return e.a;
                }
            } else if e.kind == STK_RETURN {
                // skip what that call left, down to its frame
                let mut level = -1;
                for e in down.by_ref() {
                    if e.kind == STK_CALL_FRAME {
                        level += 1;
                        if level == 0 {
                            break;
                        }
                    } else if e.kind == STK_RETURN {
                        level -= 1;
                    }
                }
            }
        }
        0
    }

    #[inline]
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
    fn empty_check_mem(&self, sid: u32, empty_status_mem: MemStatusType, s: usize) -> bool {
        let klow = self.empty_check_start(sid);
        if self.at(klow).a != s {
            return false;
        }
        let mut ms = empty_status_mem;
        let mut k = self.top;
        while k > klow {
            k -= 1;
            let e = self.at(k);
            if e.kind == STK_MEM_END && mem_status_limit_at(ms, e.zid as i32) {
                for kk in klow..k {
                    let start = self.at(kk);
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
    fn empty_check_mem_rec(&self, sid: u32, empty_status_mem: MemStatusType, s: usize) -> bool {
        let mut level: i32 = 0;
        let mut klow = self.top;
        while klow > 0 {
            klow -= 1;
            let low = self.at(klow);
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
                let mut k = self.top;
                while k > klow {
                    k -= 1;
                    let e = self.at(k);
                    if e.kind == STK_MEM_END {
                        if level == 0 && mem_status_limit_at(ms, e.zid as i32) {
                            // C also counts the recursion levels it passes here, and then
                            // puts the level back to 0.
                            for kk in klow + 1..k {
                                let start = self.at(kk);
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
        let send = str.len();
        let mut pend = INVALID;
        let mut level = 0;
        let mut k = self.top;
        while k > 0 {
            k -= 1;
            let e = self.at(k);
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
    fn backref_check_at_nested_level(&self, nest: i32, mems: &[i32]) -> bool {
        let mut level = 0;
        let mut k = self.top;
        while k > 0 {
            k -= 1;
            let e = self.at(k);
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
pub(super) fn match_at(msa: &mut MatchArg<'_>, in_right_range: usize, sstart: usize) -> isize {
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

    if let Err(e) = msa.stack.match_start(ptr_num(msa.reg)) {
        return e as isize;
    }
    let num_mem = msa.reg.num_mem as usize;
    if num_mem != 0 {
        fill(&mut msa.mem_start[1..=num_mem], INVALID);
        fill(&mut msa.mem_end[1..=num_mem], INVALID);
    }

    let mut retry_in_match_counter = 0u64;
    let r = run(
        msa,
        in_right_range,
        sstart,
        retry_limit_in_match,
        &mut retry_in_match_counter,
    );
    // An overflowing `stack_double` has saved the stack already, at the same size.
    if msa.retry_limit_in_search != 0 {
        msa.retry_limit_in_search_counter = msa
            .retry_limit_in_search_counter
            .wrapping_add(retry_in_match_counter);
    }
    msa.stack.match_end();
    r
}

/// The interpreter. An operation that succeeds goes on with `continue`; leaving the `match` is
/// failure, which pops the last alternative.
///
/// # Safety of the unchecked accesses
///
/// The loop keeps the stack's base, top and fill limit and the two capture arrays in locals, and
/// reads and writes through them without bounds checks. That rests on:
///
/// * `pc` points into `ops` at every fetch: [`Program::verify`](crate::compile::Program) has checked every jump, call and repeat
///   target and every fall through of the program, a position popped off the stack was pushed
///   from one of those (or is `FINISH`, which ends the match before the fetch), and `Return`
///   asserts what it reads.
/// * `top < lim <= buf.len()` at every write: `push!` calls `Stack::grow` when `top >= lim`,
///   which leaves `buf[top]` writable, and `buf` never shrinks.
/// * `1 <= top <= buf.len()` otherwise: the bottom entry is the `ALT` of `FINISH`, which no
///   operation can void or pop (`Pop`, `PopToMark` and `CutToMark` stop above it), so the
///   popping after a failure ends at it at the latest.
/// * group numbers below `num_mem + 1`, the length of both capture arrays: checked by
///   `verify` for the operations, and the numbers on the stack are those of operations.
#[allow(unsafe_code, clippy::too_many_lines)]
// into `match_at`, its one caller: as one function the two are better allocated registers, and
// an attempt that fails at once, which a scan makes at every position, costs a third less
#[inline(always)]
fn run(
    msa: &mut MatchArg<'_>,
    in_right_range: usize,
    sstart: usize,
    retry_limit_in_match: u64,
    retry_in_match_counter: &mut u64,
) -> isize {
    let reg = msa.reg;
    let str = msa.str;
    let end = str.len();
    let enc = reg.enc;
    let ops: &[Op] = &reg.ops;
    let options = msa.options;
    let pop_level = reg.stack_pop_level;
    let match_stack_limit = msa.match_stack_limit;
    let stk: &mut Stack = msa.stack;
    let n_mem = reg.num_mem as usize + 1;
    assert!(msa.mem_start.len() >= n_mem && msa.mem_end.len() >= n_mem);
    let mem_start = msa.mem_start.as_mut_ptr();
    let mem_end = msa.mem_end.as_mut_ptr();
    let mut base = stk.buf.as_mut_ptr();
    let mut top = stk.top;
    let mut lim = stk.lim;
    let has = |o: OnigOptionType| options & o != 0;

    let mut best_len: isize = ONIG_MISMATCH as isize;
    let mut keep = sstart;
    let mut s = sstart;
    let mut right_range = in_right_range;
    // The program is walked by pointer, and the stack holds positions in it as addresses, which
    // `first.with_addr` makes pointers into `ops` again.
    let first = ops.as_ptr();
    let at = |i: usize| first.wrapping_add(i);
    let mut pc = first;
    let mut nest: u32 = 0;
    let mut retries = 0u64;

    macro_rules! ret {
        ($r:expr) => {{
            *retry_in_match_counter = retries;
            return $r as isize;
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
            if top >= lim {
                stk.top = top;
                if let Err(err) = stk.grow(match_stack_limit) {
                    ret!(err);
                }
                base = stk.buf.as_mut_ptr();
                lim = stk.lim;
            }
            // SAFETY: `top < lim <= buf.len()`, or `grow` has just made `buf[top]` writable.
            unsafe { base.add(top).write(e) };
            top += 1;
        }};
    }
    // The entry at `$k`, which is below the top.
    macro_rules! entry {
        ($k:expr) => {{
            let k = $k;
            debug_assert!(k < stk.buf.len());
            // SAFETY: `k < top <= buf.len()`; or `k` is where the top was before a pop, one
            // below it.
            unsafe { *base.add(k) }
        }};
    }
    // The stack with its top written back, for the searches down it.
    macro_rules! stack {
        () => {{
            stk.top = top;
            &*stk
        }};
    }
    // `mem_start_stk[i]` and `mem_end_stk[i]`.
    macro_rules! start_of {
        ($i:expr) => {{
            let i: usize = $i;
            debug_assert!(i < n_mem);
            // SAFETY: `i < n_mem <= mem_start.len()`.
            unsafe { *mem_start.add(i) }
        }};
    }
    macro_rules! end_of {
        ($i:expr) => {{
            let i: usize = $i;
            debug_assert!(i < n_mem);
            // SAFETY: `i < n_mem <= mem_end.len()`.
            unsafe { *mem_end.add(i) }
        }};
    }
    macro_rules! set_start {
        ($i:expr, $v:expr) => {{
            let (i, v): (usize, usize) = ($i, $v);
            debug_assert!(i < n_mem);
            // SAFETY: `i < n_mem <= mem_start.len()`.
            unsafe { *mem_start.add(i) = v }
        }};
    }
    macro_rules! set_end {
        ($i:expr, $v:expr) => {{
            let (i, v): (usize, usize) = ($i, $v);
            debug_assert!(i < n_mem);
            // SAFETY: `i < n_mem <= mem_end.len()`.
            unsafe { *mem_end.add(i) = v }
        }};
    }
    macro_rules! push_alt {
        ($pc:expr, $s:expr) => {
            push!(STK_ALT, 0, $pc, $s, 0)
        };
    }
    macro_rules! push_mem {
        ($kind:expr, $mnum:expr, $s:expr) => {{
            let m = $mnum as usize;
            push!($kind, $mnum as u32, $s, start_of!(m), end_of!(m));
        }};
    }
    macro_rules! restore_mem {
        ($e:expr) => {{
            set_start!($e.zid as usize, $e.b);
            set_end!($e.zid as usize, $e.c);
        }};
    }
    // `STACK_MEM_START` and `STACK_MEM_END`.
    macro_rules! mem_start_pos {
        ($i:expr) => {{
            let i = $i as usize;
            if mem_status_at(reg.push_mem_start, i as i32) {
                stk.pstr_at(start_of!(i))
            } else {
                start_of!(i)
            }
        }};
    }
    macro_rules! mem_end_pos {
        ($i:expr) => {{
            let i = $i as usize;
            if mem_status_at(reg.push_mem_end, i as i32) {
                stk.pstr_at(end_of!(i))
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

    // Counts `$n` failures of which nothing else is left to do.
    macro_rules! backtracks {
        ($n:expr) => {{
            retries += $n;
            if retries > retry_limit_in_match {
                retries = retry_limit_in_match + 1;
                ret!(if retries > msa.retry_limit_in_match {
                    ONIGERR_RETRY_LIMIT_IN_MATCH_OVER
                } else {
                    ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER
                });
            }
        }};
    }

    push!(STK_ALT, 0, FINISH, 0, 0);

    // Where the dispatch lands in a 64-byte line decides how fast this loop runs on some
    // processors (a factor of 1.4 on a Zen 4), and by default that is up to the link. This
    // aligns the function's section, so that it is the same in every link of a build.
    #[cfg(all(any(target_arch = "x86_64", target_arch = "aarch64"), not(miri)))]
    // SAFETY: the directive emits only the padding instructions that fill to the boundary.
    unsafe {
        core::arch::asm!(".p2align 6", options(nomem, nostack, preserves_flags));
    }

    'vm: loop {
        'fail: {
            debug_assert!(ops.as_ptr_range().contains(&pc));
            // SAFETY: `pc` points into `ops`, see above.
            match unsafe { &*pc } {
                Op::End => {
                    if has(ONIG_OPTION_MATCH_WHOLE_STRING) && s != end {
                        break 'fail;
                    }
                    let n = s as isize - sstart as isize;
                    if n == 0 && has(ONIG_OPTION_FIND_NOT_EMPTY) {
                        best_len = ONIG_MISMATCH as isize;
                        break 'fail; // for retry
                    }

                    if has(ONIG_OPTION_FIND_LONGEST) {
                        if n <= best_len {
                            break 'fail;
                        }
                        if n > msa.best_len {
                            best_len = n;
                            msa.best_len = n;
                            msa.best_s = sstart;
                        } else if s >= in_right_range && msa.best_s == sstart {
                            ret!(best_len);
                        } else {
                            break 'fail;
                        }
                    } else {
                        best_len = n;
                    }

                    if let Some(region) = msa.region.as_deref_mut() {
                        if keep > s {
                            keep = s;
                        }
                        region.beg[0] = keep as isize;
                        region.end[0] = s as isize;
                        for i in 1..=reg.num_mem as usize {
                            if end_of!(i) != INVALID {
                                region.beg[i] = mem_start_pos!(i) as isize;
                                region.end[i] = mem_end_pos!(i) as isize;
                            } else {
                                region.beg[i] = ONIG_REGION_NOTPOS as isize;
                                region.end[i] = ONIG_REGION_NOTPOS as isize;
                            }
                        }
                    }

                    if has(ONIG_OPTION_FIND_LONGEST) {
                        break 'fail;
                    }
                    // default behavior: return first-matching result.
                    ret!(best_len);
                }

                Op::Str1 { c, next } => match step_byte(str, s, right_range, *c) {
                    Some(e) => {
                        s = e;
                        pc = go(pc, *next);
                        continue 'vm;
                    }
                    None => break 'fail,
                },

                Op::Str2 { c, d, next, .. } => {
                    if s + 2 > right_range || byte(str, s) != *c || byte(str, s + 1) != *d {
                        break 'fail;
                    }
                    s += 2;
                    pc = go(pc, *next);
                    continue 'vm;
                }

                Op::Str { s: lit, next, .. } => {
                    let n = lit.len();
                    if s + n > right_range {
                        break 'fail;
                    }
                    match str.get(s..s + n) {
                        Some(t) if simd::starts_with(t, lit) => {}
                        Some(_) => break 'fail,
                        None => {
                            if (0..n).any(|i| byte(str, s + i) != lit[i]) {
                                break 'fail;
                            }
                        }
                    }
                    s += n;
                    pc = go(pc, *next);
                    continue 'vm;
                }

                Op::CClass { bs, next } => match step_cclass(enc, str, s, right_range, bs) {
                    Some(e) => {
                        s = e;
                        pc = go(pc, *next);
                        continue 'vm;
                    }
                    None => break 'fail,
                },

                Op::CClassMb { mb } => {
                    if s >= right_range || !enc.is_mbc_head(str, s) {
                        break 'fail;
                    }
                    let len = enc.mbc_enc_len(str, s);
                    if s + len > right_range {
                        break 'fail;
                    }
                    let ss = s;
                    s += len;
                    if !onig_is_in_code_range(mb, enc.mbc_to_code(str, ss, s)) {
                        break 'fail;
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::CClassMix { bs, mb, next } => {
                    match step_mix(enc, str, s, right_range, bs, mb) {
                        Some(e) => {
                            s = e;
                            pc = go(pc, *next);
                            continue 'vm;
                        }
                        None => break 'fail,
                    }
                }

                Op::CClassNot { bs, next } => match step_cclass_not(enc, str, s, right_range, bs) {
                    Some(e) => {
                        s = e;
                        pc = go(pc, *next);
                        continue 'vm;
                    }
                    None => break 'fail,
                },

                Op::CClassMbNot { mb } => {
                    if s >= right_range {
                        break 'fail;
                    }
                    if !enc.is_mbc_head(str, s) {
                        s += 1;
                    } else {
                        let len = enc.mbc_enc_len(str, s);
                        if s + len > right_range {
                            s = end;
                        } else {
                            let ss = s;
                            s += len;
                            if onig_is_in_code_range(mb, enc.mbc_to_code(str, ss, s)) {
                                break 'fail;
                            }
                        }
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::CClassMixNot { bs, mb } => {
                    if s >= right_range {
                        break 'fail;
                    }
                    if enc.is_mbc_head(str, s) {
                        let len = enc.mbc_enc_len(str, s);
                        if s + len > right_range {
                            s = end;
                        } else {
                            let ss = s;
                            s += len;
                            if onig_is_in_code_range(mb, enc.mbc_to_code(str, ss, s)) {
                                break 'fail;
                            }
                        }
                    } else {
                        if bitset_at(bs, u32::from(byte(str, s))) {
                            break 'fail;
                        }
                        s += 1;
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::AnyChar => {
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

                Op::AnyCharStar => {
                    pc = pc.wrapping_add(1);
                    while s < right_range {
                        push_alt!(pc.addr(), s);
                        let n = enc.mbc_enc_len(str, s);
                        if s + n > right_range || enc.is_mbc_newline(str, s, end) {
                            break 'fail;
                        }
                        s += n;
                    }
                    continue 'vm;
                }

                Op::AnyCharMlStar => {
                    pc = pc.wrapping_add(1);
                    while s < right_range {
                        push_alt!(pc.addr(), s);
                        let n = enc.mbc_enc_len(str, s);
                        if n > 1 && s + n > right_range {
                            break 'fail;
                        }
                        s += n;
                    }
                    continue 'vm;
                }

                Op::AnyCharStarPeekNext { c } => {
                    let c = *c;
                    pc = pc.wrapping_add(1);
                    while s < right_range {
                        if c == byte(str, s) {
                            push_alt!(pc.addr(), s);
                        }
                        let n = enc.mbc_enc_len(str, s);
                        if s + n > right_range || enc.is_mbc_newline(str, s, end) {
                            break 'fail;
                        }
                        s += n;
                    }
                    continue 'vm;
                }

                Op::AnyCharMlStarPeekNext { c } => {
                    let c = *c;
                    pc = pc.wrapping_add(1);
                    while s < right_range {
                        if c == byte(str, s) {
                            push_alt!(pc.addr(), s);
                        }
                        let n = enc.mbc_enc_len(str, s);
                        if n > 1 && s + n > right_range {
                            break 'fail;
                        }
                        s += n;
                    }
                    continue 'vm;
                }

                Op::Word { next } => match step_word(enc, str, s, right_range) {
                    Some(e) => {
                        s = e;
                        pc = go(pc, *next);
                        continue 'vm;
                    }
                    None => break 'fail,
                },

                Op::WordAscii => {
                    if s >= right_range || !enc.is_mbc_word_ascii(str, s, end) {
                        break 'fail;
                    }
                    s += enc.mbc_enc_len(str, s);
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::NoWord => {
                    if s >= right_range || enc.is_mbc_word(str, s, end) {
                        break 'fail;
                    }
                    s += enc.mbc_enc_len(str, s);
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::NoWordAscii => {
                    if s >= right_range || enc.is_mbc_word_ascii(str, s, end) {
                        break 'fail;
                    }
                    s += enc.mbc_enc_len(str, s);
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::WordBoundary { mode } => {
                    if let Some((a, b)) = ascii_pair(str, s) {
                        if ascii_word(a) == ascii_word(b) {
                            break 'fail;
                        }
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }
                    let word = |p| is_word(enc, str, p, end, *mode);
                    match onigenc_get_prev_char_head(enc, str, 0, s) {
                        None => {
                            if s >= right_range || !word(s) {
                                break 'fail;
                            }
                        }
                        Some(sprev) => {
                            if s == end {
                                if !word(sprev) {
                                    break 'fail;
                                }
                            } else if word(s) == word(sprev) {
                                break 'fail;
                            }
                        }
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::NoWordBoundary { mode } => {
                    let word = |p| is_word(enc, str, p, end, *mode);
                    match onigenc_get_prev_char_head(enc, str, 0, s) {
                        None => {
                            if s < right_range && word(s) {
                                break 'fail;
                            }
                        }
                        Some(sprev) => {
                            if s == end {
                                if word(sprev) {
                                    break 'fail;
                                }
                            } else if word(s) != word(sprev) {
                                break 'fail;
                            }
                        }
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::WordBegin { mode } => {
                    let word = |p| is_word(enc, str, p, end, *mode);
                    if s >= right_range
                        || !word(s)
                        || onigenc_get_prev_char_head(enc, str, 0, s).is_some_and(word)
                    {
                        break 'fail;
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::WordEnd { mode } => {
                    let word = |p| is_word(enc, str, p, end, *mode);
                    if !onigenc_get_prev_char_head(enc, str, 0, s).is_some_and(word)
                        || (s != end && word(s))
                    {
                        break 'fail;
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::TextSegmentBoundary { kind, not } => {
                    let sprev = onigenc_get_prev_char_head(enc, str, 0, s);
                    let is_break = match kind {
                        TextSegmentBoundaryType::ExtendedGraphemeCluster => {
                            onigenc_egcb_is_break_position(enc, str, s, sprev, 0, end)
                        }
                        TextSegmentBoundaryType::Word => {
                            onigenc_wb_is_break_position(enc, str, s, sprev, 0, end)
                        }
                    };
                    if is_break == *not {
                        break 'fail;
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::BeginBuf => {
                    if s != 0 || has(ONIG_OPTION_NOTBOL | ONIG_OPTION_NOT_BEGIN_STRING) {
                        break 'fail;
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::EndBuf => {
                    if s != end || has(ONIG_OPTION_NOTEOL | ONIG_OPTION_NOT_END_STRING) {
                        break 'fail;
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::BeginLine => {
                    if s == 0 {
                        if has(ONIG_OPTION_NOTBOL) {
                            break 'fail;
                        }
                    } else if s == end
                        || !onigenc_get_prev_char_head(enc, str, 0, s)
                            .is_some_and(|p| enc.is_mbc_newline(str, p, end))
                    {
                        break 'fail;
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::EndLine => {
                    if s == end {
                        if has(ONIG_OPTION_NOTEOL) {
                            break 'fail;
                        }
                    } else if !enc.is_mbc_newline(str, s, end) {
                        break 'fail;
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::SemiEndBuf => {
                    if s != end
                        && !(enc.is_mbc_newline(str, s, end) && s + enc.mbc_enc_len(str, s) == end)
                    {
                        break 'fail;
                    }
                    if has(ONIG_OPTION_NOTEOL | ONIG_OPTION_NOT_END_STRING) {
                        break 'fail;
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::CheckPosition { kind } => {
                    match kind {
                        CheckPositionType::SearchStart => {
                            if s != msa.start || has(ONIG_OPTION_NOT_BEGIN_POSITION) {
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
                    set_start!(m, top - 1);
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
                    set_end!(*num as usize, top - 1);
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
                    set_end!(m, top - 1);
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
                        if s as isize + n > right_range as isize || !same_bytes(str, s, pstart, n) {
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
                    let mut swork = s;
                    if n != 0
                        && (s as isize + n > right_range as isize
                            || !string_cmp_ic(enc, reg.case_fold_flag, str, pstart, &mut swork, n))
                    {
                        break 'fail;
                    }
                    s = swork;
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                multi @ (Op::BackrefMulti { ns } | Op::BackrefMultiIc { ns }) => {
                    let ic = matches!(multi, Op::BackrefMultiIc { .. });
                    let mut found = false;
                    for &mem in ns.iter() {
                        let mem = mem as usize;
                        if !mem_is_set!(mem) {
                            continue;
                        }
                        let pstart = mem_start_pos!(mem);
                        let n = mem_end_pos!(mem) as isize - pstart as isize;
                        if n != 0 {
                            if s as isize + n > right_range as isize {
                                continue;
                            }
                            if ic {
                                let mut swork = s;
                                if !string_cmp_ic(
                                    enc,
                                    reg.case_fold_flag,
                                    str,
                                    pstart,
                                    &mut swork,
                                    n,
                                ) {
                                    continue;
                                }
                                s = swork;
                            } else {
                                if !same_bytes(str, s, pstart, n) {
                                    continue;
                                }
                                s += n.max(0) as usize;
                            }
                        }
                        found = true;
                        break;
                    }
                    if !found {
                        break 'fail;
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                op
                @ (Op::BackrefWithLevel { ns, level } | Op::BackrefWithLevelIc { ns, level }) => {
                    let ic = matches!(op, Op::BackrefWithLevelIc { .. });
                    let mut swork = s;
                    if !stack!().backref_match_at_nested_level(reg, str, ic, *level, ns, &mut swork)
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
                    let k = stack!().empty_check_start(*mem as u32);
                    pc = pc.wrapping_add(if entry!(k).a == s { 2 } else { 1 });
                    continue 'vm;
                }

                Op::EmptyCheckEndMemst {
                    mem,
                    empty_status_mem,
                } => {
                    let empty = stack!().empty_check_mem(*mem as u32, *empty_status_mem, s);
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

                // A greedy loop: each time round, the `ALT` that `Push` would leave and the
                // operation that follows it. It fails out of the loop as that would, with
                // the last `ALT` for the pop to take.
                Op::PushLoop { addr } => {
                    let exit = rel(pc, *addr).addr();
                    macro_rules! go_round {
                        ($step:expr) => {
                            loop {
                                push_alt!(exit, s);
                                match $step {
                                    Some(next) => s = next,
                                    None => break,
                                }
                            }
                        };
                    }
                    debug_assert!(ops.as_ptr_range().contains(&pc.wrapping_add(1)));
                    // SAFETY: `verify` checked that there is an operation after this one.
                    match unsafe { &*pc.wrapping_add(1) } {
                        Op::Str1 { c, .. } => go_round!(step_byte(str, s, right_range, *c)),
                        Op::CClass { bs, .. } => {
                            go_round!(step_cclass(enc, str, s, right_range, bs))
                        }
                        Op::CClassMix { bs, mb, .. } => {
                            go_round!(step_mix(enc, str, s, right_range, bs, mb))
                        }
                        Op::Word { .. } => go_round!(step_word(enc, str, s, right_range)),
                        Op::CClassNot { bs, .. } => {
                            go_round!(step_cclass_not(enc, str, s, right_range, bs))
                        }
                        // as a `Push`
                        _ => {
                            push_alt!(exit, s);
                            pc = pc.wrapping_add(1);
                            continue 'vm;
                        }
                    }
                    break 'fail;
                }

                // The same with a `Pop` after the step: each round leaves the stack as it was, so
                // only the last `ALT` is pushed.
                Op::PushPopLoop { addr } => {
                    let exit = rel(pc, *addr).addr();
                    debug_assert!(ops.as_ptr_range().contains(&pc.wrapping_add(1)));
                    // SAFETY: `verify` checked that there is an operation after this one.
                    let body = unsafe { &*pc.wrapping_add(1) };
                    match end_of_run(body, enc, str, s, right_range) {
                        Some(e) => {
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

                // The three below leave out an `ALT` that the operation after them would only take
                // off again; not where the stack is full, as pushing it makes that grow.
                Op::PushStr1 { addr, c, next } => {
                    let to = rel(pc, *addr);
                    match step_byte(str, s, right_range, *c) {
                        Some(e) => {
                            push_alt!(to.addr(), s);
                            s = e;
                            pc = go(pc, *next);
                        }
                        None if top < lim => {
                            backtracks!(1);
                            pc = to;
                        }
                        None => {
                            push_alt!(to.addr(), s);
                            break 'fail;
                        }
                    }
                    continue 'vm;
                }

                Op::PushSet { addr, set } => {
                    let to = rel(pc, *addr);
                    if (s < right_range && bitset_at(set, u32::from(byte(str, s)))) || top >= lim {
                        push_alt!(to.addr(), s);
                        pc = pc.wrapping_add(1);
                    } else {
                        backtracks!(1);
                        pc = to;
                    }
                    continue 'vm;
                }

                Op::PushTable { addr, table } => {
                    if top >= lim {
                        push_alt!(rel(pc, *addr).addr(), s);
                        pc = pc.wrapping_add(1);
                        continue 'vm;
                    }
                    let branches = &table.branches[..];
                    let j = if s < right_range {
                        usize::from(table.by_byte[usize::from(byte(str, s))])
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
                    push!(STK_SUPER_ALT, 0, rel(pc, *addr).addr(), s, 0);
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::Pop => {
                    // never the bottom entry
                    assert!(top > 1);
                    top -= 1;
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::PopToMark { id } => {
                    let id = *id as u32;
                    while top > 1 {
                        top -= 1;
                        let e = entry!(top);
                        if e.kind & STK_MASK_POP_HANDLED_TIL != 0 {
                            if e.kind == STK_MARK {
                                if e.zid == id {
                                    break;
                                }
                            } else if e.kind == STK_MEM_START || e.kind == STK_MEM_END {
                                restore_mem!(e);
                            } else if e.kind == STK_RETURN {
                                nest = nest.wrapping_add(1);
                            } else if e.kind == STK_CALL_FRAME {
                                nest = nest.wrapping_sub(1);
                            }
                            // No callout: this is the success of a negative assertion.
                        }
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::PushOrJumpExact1 { addr, c } => {
                    if s < right_range && *c == byte(str, s) {
                        push_alt!(rel(pc, *addr).addr(), s);
                        pc = pc.wrapping_add(1);
                    } else {
                        pc = rel(pc, *addr);
                    }
                    continue 'vm;
                }

                // Each time round, the `ALT` that `PushOrJumpExact1` would leave, and the byte that
                // it has seen and `Str1` takes. It leaves the loop by the jump.
                Op::PushOrJumpLoop { addr, c } => {
                    let exit = rel(pc, *addr);
                    while let Some(next) = step_byte(str, s, right_range, *c) {
                        push_alt!(exit.addr(), s);
                        s = next;
                    }
                    pc = exit;
                    continue 'vm;
                }

                Op::PushIfPeekNext { addr, c } => {
                    if s < right_range && *c == byte(str, s) {
                        push_alt!(rel(pc, *addr).addr(), s);
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::Repeat { id, addr } => {
                    push!(STK_REPEAT_INC, *id as u32, 0, 0, 0);
                    if reg.repeat_range[*id as usize].lower == 0 {
                        push_alt!(rel(pc, *addr).addr(), s);
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::RepeatNg { id, addr } => {
                    push!(STK_REPEAT_INC, *id as u32, 0, 0, 0);
                    if reg.repeat_range[*id as usize].lower == 0 {
                        push_alt!(pc.wrapping_add(1).addr(), s);
                        pc = rel(pc, *addr);
                    } else {
                        pc = pc.wrapping_add(1);
                    }
                    continue 'vm;
                }

                Op::RepeatInc { id } => {
                    let range = reg.repeat_range[*id as usize];
                    let zid = *id as u32;
                    let this = pc;
                    // as a rule the count is the entry at the top
                    let e = entry!(top - 1);
                    let mut n = if e.kind == STK_REPEAT_INC && e.zid == zid {
                        e.a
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
                                match step_byte(str, s, right_range, *c) {
                                    Some(next) => s = next,
                                    None => break 'fail,
                                }
                                continue;
                            }
                        }
                        continue 'vm;
                    }
                }

                Op::RepeatIncNg { id } => {
                    let range = reg.repeat_range[*id as usize];
                    let n = stack!().repeat_count(*id as u32) + 1;
                    push!(STK_REPEAT_INC, *id as u32, n, 0, 0);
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
                    if nest == MAX_NEST_LEVEL {
                        break 'fail;
                    }
                    nest += 1;
                    push!(STK_CALL_FRAME, 0, pc.wrapping_add(1).addr(), 0, 0);
                    pc = at(*addr);
                    continue 'vm;
                }

                Op::Return => {
                    let mut level = 0;
                    let k = stack!().find_down(|e| {
                        if e.kind == STK_CALL_FRAME {
                            if level == 0 {
                                return true;
                            }
                            level -= 1;
                        } else if e.kind == STK_RETURN {
                            level += 1;
                        }
                        false
                    });
                    let ret = entry!(k).a;
                    // no frame would be `FINISH`, at the bottom
                    assert!(ret != FINISH);
                    pc = first.with_addr(ret);
                    push!(STK_RETURN, 0, 0, 0, 0);
                    nest = nest.wrapping_sub(1);
                    continue 'vm;
                }

                Op::Move { n } => {
                    let n = *n;
                    if n < 0 {
                        match onigenc_step_back(enc, str, 0, s, -n) {
                            Some(p) => s = p,
                            None => break 'fail,
                        }
                    } else {
                        let mut left = n;
                        while left > 0 {
                            s += enc.mbc_enc_len(str, s);
                            if s > end || (s == end && left != 1) {
                                break 'fail;
                            }
                            left -= 1;
                        }
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::StepBackStart {
                    initial,
                    remaining,
                    addr,
                } => {
                    if *initial != 0 {
                        match onigenc_step_back(enc, str, 0, s, *initial as i32) {
                            Some(p) => s = p,
                            None => break 'fail,
                        }
                    }
                    if *remaining != 0 {
                        push!(STK_ALT, *remaining, pc.wrapping_add(1).addr(), s, 0);
                        pc = rel(pc, *addr);
                    } else {
                        pc = pc.wrapping_add(1);
                    }
                    continue 'vm;
                }

                Op::StepBackNext => {
                    // the remaining count, in the entry just popped, which is where the top
                    // is now (C reads `stk->zid`)
                    let mut left = stk.buf.get(top).map_or(0, |e| e.zid);
                    if left != INFINITE_LEN {
                        left = left.wrapping_sub(1);
                    }
                    match onigenc_step_back(enc, str, 0, s, 1) {
                        Some(p) => s = p,
                        None => break 'fail,
                    }
                    if left != 0 {
                        push!(STK_ALT, left, pc.addr(), s, 0);
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::CutToMark { id, restore_pos } => {
                    let id = *id as u32;
                    let mut k = top;
                    // the bottom entry is never a mark, and is not to be voided
                    while k > 1 {
                        k -= 1;
                        // SAFETY: `k < top <= buf.len()`.
                        let e = unsafe { &mut *base.add(k) };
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
                    if *restore_pos && k < top {
                        s = entry!(k).b;
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::Mark { id, save_pos } => {
                    let pos = if *save_pos { s } else { 0 };
                    push!(STK_MARK, *id as u32, 0, pos, 0);
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::SaveVal { kind, id } => {
                    match *kind {
                        SAVE_KEEP | SAVE_S => push!(STK_SAVE_VAL, *id as u32, *kind as usize, s, 0),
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
                        UPDATE_VAR_KEEP_FROM_STACK_LAST => {
                            let mut found = false;
                            let k = stack!().find_down(|e| {
                                found = e.kind == STK_SAVE_VAL && e.a == SAVE_KEEP as usize;
                                found
                            });
                            if found {
                                keep = entry!(k).b;
                            }
                        }
                        UPDATE_VAR_S_FROM_STACK => {
                            if let Some(k) = stack!().get_save_val(SAVE_S, *id as u32) {
                                s = entry!(k).b;
                            }
                        }
                        UPDATE_VAR_RIGHT_RANGE_FROM_S_STACK | UPDATE_VAR_RIGHT_RANGE_FROM_STACK => {
                            let save_type = if *kind == UPDATE_VAR_RIGHT_RANGE_FROM_S_STACK {
                                SAVE_S
                            } else {
                                SAVE_RIGHT_RANGE
                            };
                            if let Some(k) = stack!().get_save_val(save_type, *id as u32) {
                                right_range = entry!(k).b;
                                if *clear {
                                    // SAFETY: `k < top <= buf.len()`.
                                    unsafe { (*base.add(k)).kind = STK_VOID };
                                }
                            }
                        }
                        UPDATE_VAR_RIGHT_RANGE_TO_S => right_range = s,
                        UPDATE_VAR_RIGHT_RANGE_INIT => right_range = in_right_range,
                        _ => {}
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
                    let e = &reg.callouts[*num as usize - 1];
                    let in_ = e.in_;
                    if in_ & ONIG_CALLOUT_IN_PROGRESS != 0 {
                        let r = callouts(reg, msa.callout_data, msa.match_at_call_counter)
                            .call(*id, *num, false);
                        match r {
                            ONIG_CALLOUT_FAIL => break 'fail,
                            ONIG_CALLOUT_SUCCESS => {}
                            _ => ret!(if r > 0 { ONIGERR_INVALID_ARGUMENT } else { r }),
                        }
                    }
                    if in_ & ONIG_CALLOUT_IN_RETRACTION != 0 {
                        push!(STK_CALLOUT, *id as u32, *num as usize, 0, 0);
                    }
                    pc = pc.wrapping_add(1);
                    continue 'vm;
                }

                Op::Fail => {}

                Op::Finish => break 'vm,
            }
        }

        // fail
        match pop_level {
            StackPopLevel::Free => loop {
                top -= 1;
                if entry!(top).kind & STK_ALT_FLAG != 0 {
                    break;
                }
            },
            StackPopLevel::MemStart => loop {
                top -= 1;
                let e = entry!(top);
                if e.kind & STK_ALT_FLAG != 0 {
                    break;
                } else if e.kind == STK_MEM_START {
                    restore_mem!(e);
                }
            },
            StackPopLevel::All => loop {
                top -= 1;
                let e = entry!(top);
                if e.kind & STK_ALT_FLAG != 0 {
                    break;
                } else if e.kind & STK_MASK_POP_HANDLED != 0 {
                    match e.kind {
                        STK_MEM_START | STK_MEM_END => restore_mem!(e),
                        STK_RETURN => nest = nest.wrapping_add(1),
                        STK_CALL_FRAME => nest = nest.wrapping_sub(1),
                        STK_CALLOUT => {
                            let (id, num) = (e.zid as i32, e.a as i32);
                            let r = callouts(reg, msa.callout_data, msa.match_at_call_counter)
                                .call(id, num, true);
                            if r != ONIG_CALLOUT_FAIL && r != ONIG_CALLOUT_SUCCESS {
                                ret!(if r > 0 { ONIGERR_INVALID_ARGUMENT } else { r });
                            }
                        }
                        _ => {}
                    }
                }
            },
        }
        let e = entry!(top);
        let next = e.a;
        s = e.b;
        backtracks!(1);
        if next == FINISH {
            if has(ONIG_OPTION_FIND_LONGEST) {
                best_len = ONIG_MISMATCH as isize;
            }
            break 'vm;
        }
        pc = first.with_addr(next);
    }

    ret!(best_len)
}

fn callouts<'a>(reg: &'a Regex, data: &'a mut [CalloutData], counter: u64) -> Callouts<'a> {
    Callouts { reg, data, counter }
}

// The operations that take one character: where they leave off, or `None` for failure.

#[inline(always)]
fn step_byte(str: &[u8], s: usize, right_range: usize, c: u8) -> Option<usize> {
    (s < right_range && byte(str, s) == c).then(|| s + 1)
}

#[inline(always)]
fn step_cclass(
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
    let ok = bitset_at(bs, u32::from(c)) && (c < 0x80 || !enc.is_mbc_head(str, s));
    ok.then(|| s + 1)
}

#[inline(always)]
fn step_cclass_not(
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
        Some(s + enc.mbc_enc_len(str, s))
    }
}

#[inline(always)]
fn step_mix(
    enc: Encoding,
    str: &[u8],
    s: usize,
    right_range: usize,
    bs: &BitSet,
    mb: &[u32],
) -> Option<usize> {
    /// What is not ASCII.
    #[inline(never)]
    fn other(
        enc: Encoding,
        str: &[u8],
        s: usize,
        right_range: usize,
        bs: &BitSet,
        mb: &[u32],
    ) -> Option<usize> {
        if enc.is_mbc_head(str, s) {
            let next = s + enc.mbc_enc_len(str, s);
            (next <= right_range && onig_is_in_code_range(mb, enc.mbc_to_code(str, s, next)))
                .then_some(next)
        } else {
            bitset_at(bs, u32::from(byte(str, s))).then(|| s + 1)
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
fn step_word(enc: Encoding, str: &[u8], s: usize, right_range: usize) -> Option<usize> {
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

/// Where `body`, an operation that takes one character, first fails when it is repeated from `s`
/// on; `None` if it is not one that this knows.
///
/// Not in the matcher's loop: more code there makes other operations slower.
#[inline(never)]
fn end_of_run(body: &Op, enc: Encoding, str: &[u8], s: usize, right_range: usize) -> Option<usize> {
    /// After how many bytes to look for the end many bytes at a time.
    const NEAR: usize = 16;

    #[inline(always)]
    fn run(
        mut s: usize,
        step: impl Fn(usize) -> Option<usize>,
        skip: impl Fn(usize) -> usize,
    ) -> usize {
        let (mut wait, mut skip_at) = (NEAR, s + NEAR);
        while let Some(next) = step(s) {
            s = next;
            if s >= skip_at {
                let from = s;
                s = skip(s);
                // in text that is not ASCII it gets nowhere: try less often
                wait = if s - from < NEAR { wait * 2 } else { NEAR };
                skip_at = s + wait;
            }
        }
        s
    }

    let skip = |s| skip_ascii(body, str, s, right_range);
    Some(match body {
        Op::Str1 { c, .. } => run(s, |s| step_byte(str, s, right_range, *c), skip),
        Op::CClass { bs, .. } => run(s, |s| step_cclass(enc, str, s, right_range, bs), skip),
        Op::CClassMix { bs, mb, .. } => {
            run(s, |s| step_mix(enc, str, s, right_range, bs, mb), skip)
        }
        Op::Word { .. } => run(s, |s| step_word(enc, str, s, right_range), skip),
        Op::CClassNot { bs, .. } => run(s, |s| step_cclass_not(enc, str, s, right_range, bs), skip),
        _ => return None,
    })
}

/// The words of a `BitSet` that have the ASCII characters.
const ASCII_WORDS: usize = 4;

/// The ASCII characters of `Op::Word`.
const ASCII_WORD: [u32; ASCII_WORDS] = [0, 0x03ff_0000, 0x87ff_fffe, 0x07ff_fffe];

/// The first place at `s` or after it that has no ASCII character which `body` takes, or
/// `right_range`. `body` is as for `end_of_run`.
#[cold]
#[inline(never)]
fn skip_ascii(body: &Op, str: &[u8], s: usize, right_range: usize) -> usize {
    // what it does not take, and all that is not ASCII
    let mut stop: BitSet = [!0; BITSET_REAL_SIZE];
    match body {
        Op::Str1 { c, .. } if c.is_ascii() => bitset_clear_bit(&mut stop, u32::from(*c)),
        Op::CClass { bs, .. } | Op::CClassMix { bs, .. } => {
            for i in 0..ASCII_WORDS {
                stop[i] = !bs[i];
            }
        }
        Op::CClassNot { bs, .. } => stop[..ASCII_WORDS].copy_from_slice(&bs[..ASCII_WORDS]),
        Op::Word { .. } => {
            for i in 0..ASCII_WORDS {
                stop[i] = !ASCII_WORD[i];
            }
        }
        _ => return s,
    }
    let rest = str.get(s..right_range).unwrap_or(&[]);
    s + simd::find(&stop, rest).unwrap_or(rest.len())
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
fn ascii_pair(str: &[u8], s: usize) -> Option<(u8, u8)> {
    let (a, b) = (*str.get(s.wrapping_sub(1))?, *str.get(s)?);
    ((a | b) < 0x80).then_some((a, b))
}

#[inline(always)]
fn ascii_word(c: u8) -> bool {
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
        let bs = [ASCII_WORD, [0; 4]].concat();
        let bs: BitSet = bs.try_into().unwrap();
        for c in 0..128u8 {
            let word = step_word(Encoding::Utf8, &[c], 0, 1).is_some();
            assert_eq!(bitset_at(&bs, u32::from(c)), word, "{c:#x}");
        }
    }
}
