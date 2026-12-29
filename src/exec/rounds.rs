//! The rounds of greedy loops over single characters. C pushes an `ALT` in each round; where the
//! rounds are as many bytes long as each other, one entry of the stack stands for them all.
//!
//! What the limits make visible is C's: `Stack::hidden` counts the entries that are not there, and
//! each round that is popped is a retry.
//!
//! Not in the matcher's loop: more code there makes other operations slower.

use super::stack::*;
use super::vm::{
    byte, skip_ascii, step_byte, step_cclass, step_cclass_not, step_mix, step_word, FINISH,
};
use crate::compile::Op;
use crate::enc::Encoding;
use crate::simd;
use crate::types::*;

/// After how many bytes the matcher's loop leaves the rounds to the functions here. For fewer it is
/// faster to push an `ALT` for each.
pub(super) const FAR: usize = 16;

/// After how many bytes to look for the end many bytes at a time.
const NEAR: usize = 16;

/// The text and what a push needs to know.
#[derive(Clone, Copy)]
pub(super) struct Text<'a> {
    pub(super) enc: Encoding,
    pub(super) str: &'a [u8],
    pub(super) right_range: usize,
    pub(super) match_stack_limit: u32,
}

/// The operation that a loop goes on with: its address, as the stack has it, and its index.
#[derive(Clone, Copy)]
pub(super) struct Exit {
    pub(super) addr: usize,
    pub(super) index: usize,
}

/// Goes round from `s` until `step` fails, which gives `INVALID`, or gets to `stop` or beyond, which
/// gives where. There is an `ALT` of `exit` for each position where a round began. `skip` is as `step`
/// many times, for steps of one byte.
#[inline(always)]
fn go_round(
    stk: &mut Stack,
    limit: u32,
    exit: Exit,
    mut s: usize,
    stop: usize,
    step: impl Fn(usize) -> Option<usize>,
    skip: impl Fn(usize) -> usize,
) -> Result<usize, i32> {
    loop {
        // the rounds from `s` to `last` are `width` apart, and the last one goes to `next`
        let (first, mut last) = (s, s);
        let mut next = step(s).unwrap_or(INVALID);
        let width = if next == INVALID { 1 } else { next - s };
        if next != INVALID {
            let mut wait = NEAR;
            let mut skip_at = if width == 1 { s + NEAR } else { INVALID };
            while next < stop {
                last = next;
                next = match step(last) {
                    Some(n) => n,
                    None => {
                        next = INVALID;
                        break;
                    }
                };
                if next - last != width {
                    break;
                }
                if next >= skip_at && next < stop {
                    let to = skip(next);
                    // in text that is not ASCII it gets nowhere: try less often
                    wait = if to - next < NEAR { wait * 2 } else { NEAR };
                    if to > next {
                        (last, next) = (to - 1, to);
                    }
                    skip_at = next + wait;
                }
            }
        }
        match run_id(width, exit.index) {
            Some(zid) if last != first => {
                let run = Entry {
                    kind: STK_RUN,
                    zid,
                    a: FINISH,
                    b: last,
                    c: first,
                };
                stk.push_run(limit, run)?;
            }
            _ => {
                for s in (first..=last).step_by(width) {
                    stk.push_alt(limit, exit.addr, s)?;
                }
            }
        }
        if next == INVALID || next >= stop {
            return Ok(next);
        }
        s = next;
    }
}

/// `PushLoop`: `body` from `s` on, until it fails. It is one that `PushLoop` goes round.
#[inline(never)]
pub(super) fn push_loop(
    stk: &mut Stack,
    text: Text<'_>,
    exit: Exit,
    body: &Op,
    s: usize,
) -> Result<(), i32> {
    let Text {
        enc,
        str,
        right_range,
        match_stack_limit: limit,
    } = text;
    let skip = |s| skip_ascii(body, str, s, right_range);
    macro_rules! go {
        ($step:expr) => {
            go_round(stk, limit, exit, s, INVALID, $step, skip)?
        };
    }
    match body {
        Op::Str1 { c } => go!(|s| step_byte(str, s, right_range, *c)),
        Op::CClass { bs } => go!(|s| step_cclass(enc, str, s, right_range, bs)),
        Op::CClassMix { bs, mb } => go!(|s| step_mix(enc, str, s, right_range, bs, mb)),
        Op::Word => go!(|s| step_word(enc, str, s, right_range)),
        Op::CClassNot { bs } => go!(|s| step_cclass_not(enc, str, s, right_range, bs)),
        _ => unreachable!(),
    };
    Ok(())
}

/// `AnyCharStar`, or with `ml` `AnyCharMlStar`, from `s`, which is below the right range: where it gets
/// out of the loop, or `INVALID` for failure.
#[inline(never)]
pub(super) fn any_char_star(
    stk: &mut Stack,
    text: Text<'_>,
    exit: Exit,
    ml: bool,
    s: usize,
) -> Result<usize, i32> {
    const NOT_ASCII: BitSet = [0, 0, 0, 0, !0, !0, !0, !0];
    const OR_NEWLINE: BitSet = [1 << b'\n', 0, 0, 0, !0, !0, !0, !0];
    let Text {
        enc,
        str,
        right_range,
        match_stack_limit: limit,
    } = text;
    let skip = |s: usize, set| {
        let rest = str.get(s..right_range).unwrap_or(&[]);
        s + simd::find(set, rest).unwrap_or(rest.len())
    };
    if ml {
        let step = |s| {
            let n = enc.mbc_enc_len(str, s);
            (n == 1 || s + n <= right_range).then_some(s + n)
        };
        go_round(stk, limit, exit, s, right_range, step, |s| {
            skip(s, &NOT_ASCII)
        })
    } else {
        let step = |s| {
            let n = enc.mbc_enc_len(str, s);
            (s + n <= right_range && !enc.is_mbc_newline(str, s, str.len())).then_some(s + n)
        };
        go_round(stk, limit, exit, s, right_range, step, |s| {
            skip(s, &OR_NEWLINE)
        })
    }
}

/// What `pop` has popped.
pub(super) struct Popped {
    /// Where the match goes on, or `INVALID`: then more is to be popped.
    pub(super) s: usize,
    /// The index of the operation it goes on with.
    pub(super) exit: usize,
    /// How many `ALT`s of C.
    pub(super) retries: u64,
}

/// Pops from the run that a pop loop has stopped at, at `top`: up to a round after which the
/// operation that the match goes on with may succeed. The top is left above the rounds that remain.
#[inline(never)]
pub(super) fn pop(stk: &mut Stack, ops: &[Op], str: &[u8], right_range: usize) -> Popped {
    let top = stk.top;
    let e = &mut stk.buf[top];
    let hidden = e.rounds() - 1;
    let exit = e.run_exit();
    if e.kind == STK_VOID_RUN {
        stk.hidden -= hidden;
        return Popped {
            s: INVALID,
            exit,
            retries: 0,
        };
    }
    let (width, first, last) = (e.run_width(), e.c, e.b);
    // the last round where the byte is one that `f` takes
    let find = |f: &dyn Fn(u8) -> bool| {
        let mut s = last;
        loop {
            if s < right_range && f(byte(str, s)) {
                return Some(s);
            }
            if s == first {
                return None;
            }
            s -= width;
        }
    };
    let found = match &ops[exit] {
        Op::Str1 { c } | Op::Str2 { c, .. } => find(&|b| b == *c),
        Op::CClass { bs } => find(&|b| bitset_at(bs, u32::from(b))),
        _ => Some(last),
    };
    let Some(s) = found else {
        stk.hidden -= hidden;
        return Popped {
            s: INVALID,
            exit,
            retries: hidden as u64 + 1,
        };
    };
    e.b = s;
    let below = e.rounds() - 1;
    if below > 0 {
        e.b = s - width;
        stk.hidden -= hidden - (below - 1);
        stk.top = top + 1;
    } else {
        stk.hidden -= hidden;
    }
    Popped {
        s,
        exit,
        retries: (hidden - below) as u64 + 1,
    }
}
