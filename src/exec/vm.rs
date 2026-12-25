//! `match_at`.

use super::callout::{CalloutData, Callouts, ONIG_CALLOUT_FAIL, ONIG_CALLOUT_SUCCESS};
use super::stack::*;
use super::Region;
use crate::compile::{CheckPositionType, Op, Regex, StackPopLevel, TextSegmentBoundaryType};
use crate::enc::{
    onig_is_in_code_range, onigenc_egcb_is_break_position, onigenc_get_prev_char_head,
    onigenc_step_back, onigenc_wb_is_break_position, Encoding, ONIGENC_MBC_CASE_FOLD_MAXLEN,
};
use crate::parse::{
    SAVE_KEEP, SAVE_RIGHT_RANGE, SAVE_S, UPDATE_VAR_KEEP_FROM_STACK_LAST,
    UPDATE_VAR_RIGHT_RANGE_FROM_STACK, UPDATE_VAR_RIGHT_RANGE_FROM_S_STACK,
    UPDATE_VAR_RIGHT_RANGE_INIT, UPDATE_VAR_RIGHT_RANGE_TO_S, UPDATE_VAR_S_FROM_STACK,
};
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
    fn find_down(&self, mut f: impl FnMut(&Entry) -> bool) -> usize {
        let mut k = self.top;
        while k > 0 {
            k -= 1;
            if f(&self.buf[k]) {
                break;
            }
        }
        k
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
        let mut k = self.top;
        while k > 0 {
            k -= 1;
            let e = &self.buf[k];
            if e.kind == STK_REPEAT_INC {
                if e.zid == sid {
                    return e.a;
                }
            } else if e.kind == STK_RETURN {
                let mut level = -1;
                while k > 0 {
                    k -= 1;
                    if self.buf[k].kind == STK_CALL_FRAME {
                        level += 1;
                        if level == 0 {
                            break;
                        }
                    } else if self.buf[k].kind == STK_RETURN {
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
        msa.mem_start[1..=num_mem].fill(INVALID);
        msa.mem_end[1..=num_mem].fill(INVALID);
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
#[allow(unsafe_code, clippy::too_many_lines)]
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
    let has = |o: OnigOptionType| options & o != 0;

    let mut best_len: isize = ONIG_MISMATCH as isize;
    let mut keep = sstart;
    let mut s = sstart;
    let mut right_range = in_right_range;
    let mut pc = 0usize;
    let mut nest: u32 = 0;
    // `zid` of the entry last popped, which `StepBackNext` reads.
    let mut popped_zid = 0u32;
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
            if stk.top >= stk.lim {
                if let Err(err) = stk.grow(match_stack_limit) {
                    ret!(err);
                }
            }
            stk.buf[stk.top] = e;
            stk.top += 1;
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
            push!($kind, $mnum as u32, $s, msa.mem_start[m], msa.mem_end[m]);
        }};
    }
    macro_rules! restore_mem {
        ($e:expr) => {{
            msa.mem_start[$e.zid as usize] = $e.b;
            msa.mem_end[$e.zid as usize] = $e.c;
        }};
    }
    // `STACK_MEM_START` and `STACK_MEM_END`.
    macro_rules! mem_start_pos {
        ($i:expr) => {{
            let i = $i as usize;
            if mem_status_at(reg.push_mem_start, i as i32) {
                stk.pstr_at(msa.mem_start[i])
            } else {
                msa.mem_start[i]
            }
        }};
    }
    macro_rules! mem_end_pos {
        ($i:expr) => {{
            let i = $i as usize;
            if mem_status_at(reg.push_mem_end, i as i32) {
                stk.pstr_at(msa.mem_end[i])
            } else {
                msa.mem_end[i]
            }
        }};
    }
    // Whether group `mem` has both ends.
    macro_rules! mem_is_set {
        ($mem:expr) => {
            msa.mem_end[$mem] != INVALID && msa.mem_start[$mem] != INVALID
        };
    }

    push!(STK_ALT, 0, FINISH, 0, 0);

    'vm: loop {
        'fail: {
            debug_assert!(pc < ops.len());
            // SAFETY: `pc < ops.len()`. It starts at 0, and `ops` ends with `End`. From one
            // operation it goes to the next, the one after, or a jump, call or repeat target,
            // all of which `Regex::jumps_stay_inside` checked when the regex was compiled;
            // what is pushed to be popped here is one of those or `FINISH`, which ends the
            // match before the fetch; and `Return` asserts what it reads off the stack.
            match unsafe { ops.get_unchecked(pc) } {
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
                            if msa.mem_end[i] != INVALID {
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

                Op::Str { s: lit, .. } => {
                    let n = lit.len();
                    if s + n > right_range {
                        break 'fail;
                    }
                    if n == 1 {
                        if byte(str, s) != lit[0] {
                            break 'fail;
                        }
                    } else {
                        match str.get(s..s + n) {
                            Some(t) if t == &lit[..] => {}
                            Some(_) => break 'fail,
                            None => {
                                if (0..n).any(|i| byte(str, s + i) != lit[i]) {
                                    break 'fail;
                                }
                            }
                        }
                    }
                    s += n;
                    pc += 1;
                    continue 'vm;
                }

                Op::CClass { bs } => {
                    if s >= right_range {
                        break 'fail;
                    }
                    if !bitset_at(bs, u32::from(byte(str, s))) || enc.is_mbc_head(str, s) {
                        break 'fail;
                    }
                    s += 1;
                    pc += 1;
                    continue 'vm;
                }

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
                    pc += 1;
                    continue 'vm;
                }

                Op::CClassMix { bs, mb } => {
                    if s >= right_range {
                        break 'fail;
                    }
                    if enc.is_mbc_head(str, s) {
                        let len = enc.mbc_enc_len(str, s);
                        if s + len > right_range {
                            break 'fail;
                        }
                        let ss = s;
                        s += len;
                        if !onig_is_in_code_range(mb, enc.mbc_to_code(str, ss, s)) {
                            break 'fail;
                        }
                    } else {
                        if !bitset_at(bs, u32::from(byte(str, s))) {
                            break 'fail;
                        }
                        s += 1;
                    }
                    pc += 1;
                    continue 'vm;
                }

                Op::CClassNot { bs } => {
                    if s >= right_range || bitset_at(bs, u32::from(byte(str, s))) {
                        break 'fail;
                    }
                    s += enc.mbc_enc_len(str, s);
                    pc += 1;
                    continue 'vm;
                }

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
                    pc += 1;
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
                    pc += 1;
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
                    pc += 1;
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
                    pc += 1;
                    continue 'vm;
                }

                Op::AnyCharStar => {
                    pc += 1;
                    while s < right_range {
                        push_alt!(pc, s);
                        let n = enc.mbc_enc_len(str, s);
                        if s + n > right_range || enc.is_mbc_newline(str, s, end) {
                            break 'fail;
                        }
                        s += n;
                    }
                    continue 'vm;
                }

                Op::AnyCharMlStar => {
                    pc += 1;
                    while s < right_range {
                        push_alt!(pc, s);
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
                    pc += 1;
                    while s < right_range {
                        if c == byte(str, s) {
                            push_alt!(pc, s);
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
                    pc += 1;
                    while s < right_range {
                        if c == byte(str, s) {
                            push_alt!(pc, s);
                        }
                        let n = enc.mbc_enc_len(str, s);
                        if n > 1 && s + n > right_range {
                            break 'fail;
                        }
                        s += n;
                    }
                    continue 'vm;
                }

                Op::Word => {
                    if s >= right_range || !enc.is_mbc_word(str, s, end) {
                        break 'fail;
                    }
                    s += enc.mbc_enc_len(str, s);
                    pc += 1;
                    continue 'vm;
                }

                Op::WordAscii => {
                    if s >= right_range || !enc.is_mbc_word_ascii(str, s, end) {
                        break 'fail;
                    }
                    s += enc.mbc_enc_len(str, s);
                    pc += 1;
                    continue 'vm;
                }

                Op::NoWord => {
                    if s >= right_range || enc.is_mbc_word(str, s, end) {
                        break 'fail;
                    }
                    s += enc.mbc_enc_len(str, s);
                    pc += 1;
                    continue 'vm;
                }

                Op::NoWordAscii => {
                    if s >= right_range || enc.is_mbc_word_ascii(str, s, end) {
                        break 'fail;
                    }
                    s += enc.mbc_enc_len(str, s);
                    pc += 1;
                    continue 'vm;
                }

                Op::WordBoundary { mode } => {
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
                    pc += 1;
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
                    pc += 1;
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
                    pc += 1;
                    continue 'vm;
                }

                Op::WordEnd { mode } => {
                    let word = |p| is_word(enc, str, p, end, *mode);
                    if !onigenc_get_prev_char_head(enc, str, 0, s).is_some_and(word)
                        || (s != end && word(s))
                    {
                        break 'fail;
                    }
                    pc += 1;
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
                    pc += 1;
                    continue 'vm;
                }

                Op::BeginBuf => {
                    if s != 0 || has(ONIG_OPTION_NOTBOL | ONIG_OPTION_NOT_BEGIN_STRING) {
                        break 'fail;
                    }
                    pc += 1;
                    continue 'vm;
                }

                Op::EndBuf => {
                    if s != end || has(ONIG_OPTION_NOTEOL | ONIG_OPTION_NOT_END_STRING) {
                        break 'fail;
                    }
                    pc += 1;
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
                    pc += 1;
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
                    pc += 1;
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
                    pc += 1;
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
                    pc += 1;
                    continue 'vm;
                }

                Op::MemStartPush { num } => {
                    let m = *num as usize;
                    push_mem!(STK_MEM_START, *num, s);
                    msa.mem_start[m] = stk.top - 1;
                    msa.mem_end[m] = INVALID;
                    pc += 1;
                    continue 'vm;
                }

                Op::MemStart { num } => {
                    msa.mem_start[*num as usize] = s;
                    pc += 1;
                    continue 'vm;
                }

                Op::MemEndPush { num } => {
                    push_mem!(STK_MEM_END, *num, s);
                    msa.mem_end[*num as usize] = stk.top - 1;
                    pc += 1;
                    continue 'vm;
                }

                Op::MemEnd { num } => {
                    msa.mem_end[*num as usize] = s;
                    pc += 1;
                    continue 'vm;
                }

                Op::MemEndPushRec { num } => {
                    let m = *num as usize;
                    // before the mem-end is pushed
                    let si = stk.get_mem_start(*num as u32);
                    push_mem!(STK_MEM_END, *num, s);
                    msa.mem_end[m] = stk.top - 1;
                    msa.mem_start[m] = si;
                    pc += 1;
                    continue 'vm;
                }

                Op::MemEndRec { num } => {
                    let m = *num as usize;
                    msa.mem_end[m] = s;
                    let k = stk.get_mem_start(*num as u32);
                    msa.mem_start[m] = if mem_status_at(reg.push_mem_start, *num) {
                        k
                    } else {
                        stk.at(k).a
                    };
                    push!(STK_MEM_END_MARK, *num as u32, 0, 0, 0);
                    pc += 1;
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
                    pc += 1;
                    continue 'vm;
                }

                Op::BackrefNIc { n: mem } => {
                    let mem = *mem as usize;
                    if !mem_is_set!(mem) {
                        break 'fail;
                    }
                    let pstart = mem_start_pos!(mem);
                    let n = mem_end_pos!(mem) as isize - pstart as isize;
                    if n != 0
                        && (s as isize + n > right_range as isize
                            || !string_cmp_ic(enc, reg.case_fold_flag, str, pstart, &mut s, n))
                    {
                        break 'fail;
                    }
                    pc += 1;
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
                    pc += 1;
                    continue 'vm;
                }

                op
                @ (Op::BackrefWithLevel { ns, level } | Op::BackrefWithLevelIc { ns, level }) => {
                    let ic = matches!(op, Op::BackrefWithLevelIc { .. });
                    if !stk.backref_match_at_nested_level(reg, str, ic, *level, ns, &mut s) {
                        break 'fail;
                    }
                    pc += 1;
                    continue 'vm;
                }

                Op::BackrefCheck { ns } => {
                    if !ns.iter().any(|&mem| mem_is_set!(mem as usize)) {
                        break 'fail;
                    }
                    pc += 1;
                    continue 'vm;
                }

                Op::BackrefCheckWithLevel { ns, level } => {
                    if !stk.backref_check_at_nested_level(*level, ns) {
                        break 'fail;
                    }
                    pc += 1;
                    continue 'vm;
                }

                Op::EmptyCheckStart { mem } => {
                    push!(STK_EMPTY_CHECK_START, *mem as u32, s, 0, 0);
                    pc += 1;
                    continue 'vm;
                }

                // An empty loop skips the next instruction.
                Op::EmptyCheckEnd { mem } => {
                    let k = stk.empty_check_start(*mem as u32);
                    pc += if stk.at(k).a == s { 2 } else { 1 };
                    continue 'vm;
                }

                Op::EmptyCheckEndMemst {
                    mem,
                    empty_status_mem,
                } => {
                    let empty = stk.empty_check_mem(*mem as u32, *empty_status_mem, s);
                    pc += if empty { 2 } else { 1 };
                    continue 'vm;
                }

                Op::EmptyCheckEndMemstPush {
                    mem,
                    empty_status_mem,
                } => {
                    if stk.empty_check_mem_rec(*mem as u32, *empty_status_mem, s) {
                        pc += 2;
                    } else {
                        push!(STK_EMPTY_CHECK_END, *mem as u32, 0, 0, 0);
                        pc += 1;
                    }
                    continue 'vm;
                }

                Op::Jump { addr } => {
                    pc = rel(pc, *addr);
                    continue 'vm;
                }

                Op::Push { addr } => {
                    push_alt!(rel(pc, *addr), s);
                    pc += 1;
                    continue 'vm;
                }

                Op::PushSuper { addr } => {
                    push!(STK_SUPER_ALT, 0, rel(pc, *addr), s, 0);
                    pc += 1;
                    continue 'vm;
                }

                Op::Pop => {
                    stk.top -= 1;
                    pc += 1;
                    continue 'vm;
                }

                Op::PopToMark { id } => {
                    let id = *id as u32;
                    while stk.top > 0 {
                        stk.top -= 1;
                        let e = stk.at(stk.top);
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
                    pc += 1;
                    continue 'vm;
                }

                Op::PushOrJumpExact1 { addr, c } => {
                    if s < right_range && *c == byte(str, s) {
                        push_alt!(rel(pc, *addr), s);
                        pc += 1;
                    } else {
                        pc = rel(pc, *addr);
                    }
                    continue 'vm;
                }

                Op::PushIfPeekNext { addr, c } => {
                    if s < right_range && *c == byte(str, s) {
                        push_alt!(rel(pc, *addr), s);
                    }
                    pc += 1;
                    continue 'vm;
                }

                Op::Repeat { id, addr } => {
                    push!(STK_REPEAT_INC, *id as u32, 0, 0, 0);
                    if reg.repeat_range[*id as usize].lower == 0 {
                        push_alt!(rel(pc, *addr), s);
                    }
                    pc += 1;
                    continue 'vm;
                }

                Op::RepeatNg { id, addr } => {
                    push!(STK_REPEAT_INC, *id as u32, 0, 0, 0);
                    if reg.repeat_range[*id as usize].lower == 0 {
                        push_alt!(pc + 1, s);
                        pc = rel(pc, *addr);
                    } else {
                        pc += 1;
                    }
                    continue 'vm;
                }

                Op::RepeatInc { id } => {
                    let range = reg.repeat_range[*id as usize];
                    let n = stk.repeat_count(*id as u32) + 1;
                    if n as i64 >= i64::from(range.upper) {
                        // end of repeat
                        pc += 1;
                    } else if n as i64 >= i64::from(range.lower) {
                        push_alt!(pc + 1, s);
                        pc = range.pcode;
                    } else {
                        pc = range.pcode;
                    }
                    push!(STK_REPEAT_INC, *id as u32, n, 0, 0);
                    continue 'vm;
                }

                Op::RepeatIncNg { id } => {
                    let range = reg.repeat_range[*id as usize];
                    let n = stk.repeat_count(*id as u32) + 1;
                    push!(STK_REPEAT_INC, *id as u32, n, 0, 0);
                    if n as i64 == i64::from(range.upper) {
                        pc += 1;
                    } else if n as i64 >= i64::from(range.lower) {
                        push_alt!(range.pcode, s);
                        pc += 1;
                    } else {
                        pc = range.pcode;
                    }
                    continue 'vm;
                }

                Op::Call { addr } => {
                    if nest == MAX_NEST_LEVEL {
                        break 'fail;
                    }
                    nest += 1;
                    push!(STK_CALL_FRAME, 0, pc + 1, 0, 0);
                    pc = *addr;
                    continue 'vm;
                }

                Op::Return => {
                    let mut level = 0;
                    let k = stk.find_down(|e| {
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
                    pc = stk.at(k).a;
                    // no frame would be `FINISH`, at the bottom
                    assert!(pc < ops.len());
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
                    pc += 1;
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
                        push!(STK_ALT, *remaining, pc + 1, s, 0);
                        pc = rel(pc, *addr);
                    } else {
                        pc += 1;
                    }
                    continue 'vm;
                }

                Op::StepBackNext => {
                    let mut left = popped_zid; // remaining count
                    if left != INFINITE_LEN {
                        left = left.wrapping_sub(1);
                    }
                    match onigenc_step_back(enc, str, 0, s, 1) {
                        Some(p) => s = p,
                        None => break 'fail,
                    }
                    if left != 0 {
                        push!(STK_ALT, left, pc, s, 0);
                    }
                    pc += 1;
                    continue 'vm;
                }

                Op::CutToMark { id, restore_pos } => {
                    let id = *id as u32;
                    let mut k = stk.top;
                    while k > 0 {
                        k -= 1;
                        let e = &mut stk.buf[k];
                        if e.kind & STK_MASK_TO_VOID_TARGET != 0 {
                            if e.kind != STK_MARK {
                                e.kind = STK_VOID;
                            } else if e.zid == id {
                                e.kind = STK_VOID;
                                break;
                            }
                        }
                    }
                    if *restore_pos {
                        s = stk.at(k).b;
                    }
                    pc += 1;
                    continue 'vm;
                }

                Op::Mark { id, save_pos } => {
                    let pos = if *save_pos { s } else { 0 };
                    push!(STK_MARK, *id as u32, 0, pos, 0);
                    pc += 1;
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
                    pc += 1;
                    continue 'vm;
                }

                Op::UpdateVar { kind, id, clear } => {
                    match *kind {
                        UPDATE_VAR_KEEP_FROM_STACK_LAST => {
                            let mut found = false;
                            let k = stk.find_down(|e| {
                                found = e.kind == STK_SAVE_VAL && e.a == SAVE_KEEP as usize;
                                found
                            });
                            if found {
                                keep = stk.at(k).b;
                            }
                        }
                        UPDATE_VAR_S_FROM_STACK => {
                            if let Some(k) = stk.get_save_val(SAVE_S, *id as u32) {
                                s = stk.at(k).b;
                            }
                        }
                        UPDATE_VAR_RIGHT_RANGE_FROM_S_STACK | UPDATE_VAR_RIGHT_RANGE_FROM_STACK => {
                            let save_type = if *kind == UPDATE_VAR_RIGHT_RANGE_FROM_S_STACK {
                                SAVE_S
                            } else {
                                SAVE_RIGHT_RANGE
                            };
                            if let Some(k) = stk.get_save_val(save_type, *id as u32) {
                                right_range = stk.at(k).b;
                                if *clear {
                                    stk.buf[k].kind = STK_VOID;
                                }
                            }
                        }
                        UPDATE_VAR_RIGHT_RANGE_TO_S => right_range = s,
                        UPDATE_VAR_RIGHT_RANGE_INIT => right_range = in_right_range,
                        _ => {}
                    }
                    pc += 1;
                    continue 'vm;
                }

                // Callouts of contents have no function here.
                Op::CalloutContents { .. } => {
                    pc += 1;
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
                    pc += 1;
                    continue 'vm;
                }

                Op::Fail => {}

                Op::Finish => break 'vm,
            }
        }

        // fail
        match pop_level {
            StackPopLevel::Free => loop {
                stk.top -= 1;
                if stk.buf[stk.top].kind & STK_ALT_FLAG != 0 {
                    break;
                }
            },
            StackPopLevel::MemStart => loop {
                stk.top -= 1;
                let e = &stk.buf[stk.top];
                if e.kind & STK_ALT_FLAG != 0 {
                    break;
                } else if e.kind == STK_MEM_START {
                    restore_mem!(e);
                }
            },
            StackPopLevel::All => loop {
                stk.top -= 1;
                let e = &stk.buf[stk.top];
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
        let e = &stk.buf[stk.top];
        pc = e.a;
        s = e.b;
        popped_zid = e.zid;
        retries += 1;
        if retries > retry_limit_in_match {
            ret!(if retries > msa.retry_limit_in_match {
                ONIGERR_RETRY_LIMIT_IN_MATCH_OVER
            } else {
                ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER
            });
        }
        if pc == FINISH {
            if has(ONIG_OPTION_FIND_LONGEST) {
                best_len = ONIG_MISMATCH as isize;
            }
            break 'vm;
        }
    }

    ret!(best_len)
}

fn callouts<'a>(reg: &'a Regex, data: &'a mut [CalloutData], counter: u64) -> Callouts<'a> {
    Callouts { reg, data, counter }
}

#[inline]
fn rel(pc: usize, addr: i32) -> usize {
    pc.wrapping_add_signed(addr as isize)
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
