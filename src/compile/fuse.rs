//! What follows C's compiler: `specialize` makes operations that do the work of several, and
//! `verify` checks what the matcher relies on.

use alloc::boxed::Box;
use alloc::vec::Vec;

use super::{AltTable, Next, Op, Program};
use crate::types::*;

/// The bytes below 0x80 of `Op::Word`.
const ASCII_WORD: [u32; 4] = [0, 0x03ff_0000, 0x87ff_fffe, 0x07ff_fffe];

/// The bytes that `op` can succeed on, and maybe others, if it is one that fails on some: it then
/// looks at the byte before it does anything else.
fn first_bytes(op: &Op) -> Option<BitSet> {
    /// All bytes that are not ASCII, for the characters that they are part of.
    const OTHERS: BitSet = [0, 0, 0, 0, !0, !0, !0, !0];

    let mut set = BitSet::default();
    match op {
        Op::Str1 { c, .. } | Op::Str2 { c, .. } => bitset_set_bit(&mut set, u32::from(*c)),
        Op::Str { s, .. } => bitset_set_bit(&mut set, u32::from(*s.first()?)),
        Op::CClass { bs, .. } => set = *bs,
        Op::CClassMix { bs, .. } => {
            set = *bs;
            for (w, o) in set.iter_mut().zip(OTHERS) {
                *w |= o;
            }
        }
        Op::CClassMb { .. } => set = OTHERS,
        Op::CClassNot { bs, .. } => set = bs.map(|w| !w),
        Op::Word { .. } => {
            set = OTHERS;
            set[..4].copy_from_slice(&ASCII_WORD);
        }
        _ => return None,
    }
    Some(set)
}

/// `i + addr`, if it is a place in a program of `len` operations.
fn target(i: usize, addr: i32, len: usize) -> Option<usize> {
    let to = i.wrapping_add_signed(addr as isize);
    (to < len).then_some(to)
}

impl Next {
    /// The operation this goes to from the one at `i`, if there is one.
    fn target(self, i: usize, len: usize) -> Option<usize> {
        if self.0 % Self::STEP != 0 {
            return None;
        }
        target(i, self.0 / Self::STEP, len)
    }
}

impl Program {
    /// Turns some operations into ones that also do the work of those that follow, so that the
    /// matcher goes on without dispatching. It moves no operation, and what the matcher finds,
    /// the backtracks it counts and the stack it uses stay the same.
    pub(super) fn specialize(&mut self) {
        for i in 0..self.ops.len() {
            self.skip_jump(i);
        }
        for i in 0..self.ops.len() {
            match self.ops[i] {
                Op::PushOrJumpExact1 { addr, c } => {
                    if let Some([Op::Str1 { c: d, .. }, Op::Jump { addr: -2 }, ..]) =
                        self.ops.get(i + 1..)
                    {
                        if c == *d {
                            self.ops[i] = Op::PushOrJumpLoop { addr, c };
                        }
                    }
                }
                Op::Push { addr } => {
                    let table = self.alt_table(i);
                    let Some(op) = self.push_and_more(i, addr) else {
                        continue;
                    };
                    self.ops[i] = op;
                    let Some((table, branches)) = table else {
                        continue;
                    };
                    // once for an alternation: the other branches get none
                    for b in branches {
                        if let Op::Push { addr } = self.ops[b] {
                            if let Some(op) = self.push_and_more(b, addr) {
                                self.ops[b] = op;
                            }
                        }
                    }
                    if !matches!(self.ops[i], Op::PushLoop { .. } | Op::PushPopLoop { .. }) {
                        self.ops[i] = Op::PushTable { addr, table };
                    }
                }
                _ => {}
            }
        }
    }

    /// An operation that a `Jump` follows goes to where that leads.
    fn skip_jump(&mut self, i: usize) {
        /// Jumps can go round in a circle.
        const MOST: usize = 4;

        let mut to = i + 1;
        for _ in 0..MOST {
            match self.ops.get(to) {
                Some(&Op::Jump { addr }) => match target(to, addr, self.ops.len()) {
                    Some(t) => to = t,
                    None => return,
                },
                _ => break,
            }
        }
        let Some(by) = i32::try_from(to as isize - i as isize)
            .ok()
            .and_then(Next::by)
        else {
            return;
        };
        match &mut self.ops[i] {
            Op::Str1 { next, .. }
            | Op::Str2 { next, .. }
            | Op::Str { next, .. }
            | Op::CClass { next, .. }
            | Op::CClassNot { next, .. }
            | Op::CClassMix { next, .. }
            | Op::Word { next }
            | Op::MemEnd { next, .. }
            | Op::MemEndPush { next, .. } => *next = by,
            _ => {}
        }
    }

    /// What to make of the `Push` at `i` and the operation after it.
    fn push_and_more(&self, i: usize, addr: i32) -> Option<Op> {
        let body = self.ops.get(i + 1)?;
        let takes_one = matches!(
            body,
            Op::Str1 { .. }
                | Op::CClass { .. }
                | Op::CClassNot { .. }
                | Op::CClassMix { .. }
                | Op::Word { .. }
        );
        if takes_one {
            match self.ops.get(i + 2..) {
                Some([Op::Jump { addr: -2 }, ..]) => return Some(Op::PushLoop { addr }),
                Some([Op::Pop, Op::Jump { addr: -3 }, ..]) => {
                    return Some(Op::PushPopLoop { addr });
                }
                _ => {}
            }
        }
        let set = first_bytes(body)?;
        if let Op::Str1 { c, next } = *body {
            let next = Next(next.0.checked_add(Next::STEP)?);
            return Some(Op::PushStr1 { addr, c, next });
        }
        Some(Op::PushSet { addr, set })
    }

    /// The table for the alternation, or the like, that starts at `i`, if it has more than two
    /// branches, and where its other pushes are.
    fn alt_table(&self, i: usize) -> Option<(Box<AltTable>, Vec<usize>)> {
        const MOST: usize = 250;

        let mut sets = Vec::new();
        let mut at = i;
        let mut branches = Vec::new();
        let mut pushes = Vec::new();
        loop {
            branches.push(Next::by(i32::try_from(at.checked_sub(i)?).ok()?)?);
            // the pushes further on are not yet anything else
            let Some(&Op::Push { addr }) = self.ops.get(at) else {
                break;
            };
            let Some(set) = self.ops.get(at + 1).and_then(first_bytes) else {
                break;
            };
            if addr <= 0 || branches.len() == MOST {
                break;
            }
            sets.push(set);
            if at != i {
                pushes.push(at);
            }
            at = target(at, addr, self.ops.len())?;
        }
        if sets.len() < 2 {
            return None;
        }
        let mut by_byte = [sets.len() as u8; CHAR_MAP_SIZE];
        for (j, set) in sets.iter().enumerate().rev() {
            for (w, &bits) in set.iter().enumerate() {
                let mut bits = bits;
                while bits != 0 {
                    by_byte[w * 32 + bits.trailing_zeros() as usize] = j as u8;
                    bits &= bits - 1;
                }
            }
        }
        Some((Box::new(AltTable { by_byte, branches }), pushes))
    }

    /// What the matcher's unchecked accesses rest on: every operation it can go to from
    /// another is one of `ops` (the next one, the last being `End`; the one after that where
    /// an empty loop skips; the targets of jumps, calls and repeats), and every group number
    /// it indexes the captures with is at most `num_mem`.
    ///
    /// The numbers of repeats and callouts are checked too, though the matcher indexes with
    /// those as usual.
    pub(super) fn verify(&self) -> bool {
        let len = self.ops.len();
        let inside = |i: usize, addr: i32| target(i, addr, len).is_some();
        let next_in = |i: usize, next: Next| next.target(i, len).is_some();
        let groups = self.num_mem;
        let group = |n: i32| 0 <= n && n <= groups;
        let repeat = |id: i32| usize::try_from(id).is_ok_and(|id| id < self.repeat_range.len());
        let callout = |num: i32| num >= 1 && num as usize <= self.callouts.len();
        groups >= 0
            && matches!(self.ops.last(), Some(Op::End))
            && self.repeat_range.iter().all(|r| r.pcode < len)
            && self.ops.iter().enumerate().all(|(i, op)| match *op {
                Op::Str1 { next, .. }
                | Op::Str2 { next, .. }
                | Op::Str { next, .. }
                | Op::CClass { next, .. }
                | Op::CClassNot { next, .. }
                | Op::CClassMix { next, .. }
                | Op::Word { next } => next_in(i, next),
                // and the operation that the loop reads is there
                Op::PushLoop { addr } | Op::PushPopLoop { addr } => inside(i, addr) && i + 1 < len,
                Op::PushStr1 { addr, next, .. } => inside(i, addr) && next_in(i, next),
                Op::PushTable { addr, ref table } => {
                    // the last branch is not gone into, but to
                    let (last, others) = match table.branches.split_last() {
                        Some(all) => all,
                        None => return false,
                    };
                    inside(i, addr)
                        && next_in(i, *last)
                        && others
                            .iter()
                            .all(|b| b.target(i, len).is_some_and(|t| t + 1 < len))
                        && table
                            .by_byte
                            .iter()
                            .all(|&j| usize::from(j) < table.branches.len())
                }
                Op::Jump { addr }
                | Op::Push { addr }
                | Op::PushSuper { addr }
                | Op::PushSet { addr, .. }
                | Op::PushOrJumpExact1 { addr, .. }
                | Op::PushOrJumpLoop { addr, .. }
                | Op::PushIfPeekNext { addr, .. }
                | Op::StepBackStart { addr, .. } => inside(i, addr),
                Op::Repeat { id, addr } | Op::RepeatNg { id, addr } => {
                    inside(i, addr) && repeat(id)
                }
                Op::RepeatInc { id } | Op::RepeatIncNg { id } => repeat(id),
                Op::CalloutName { num, .. } => callout(num),
                Op::Call { addr } => addr < len,
                Op::EmptyCheckEnd { .. }
                | Op::EmptyCheckEndMemst { .. }
                | Op::EmptyCheckEndMemstPush { .. } => i + 2 < len,
                Op::MemEnd { num, next } | Op::MemEndPush { num, next } => {
                    group(num) && next_in(i, next)
                }
                Op::MemStart { num }
                | Op::MemStartPush { num }
                | Op::MemEndRec { num }
                | Op::MemEndPushRec { num } => group(num),
                Op::Backref1 => groups >= 1,
                Op::Backref2 => groups >= 2,
                Op::BackrefN { n } | Op::BackrefNIc { n } => group(n),
                Op::BackrefMulti { ref ns }
                | Op::BackrefMultiIc { ref ns }
                | Op::BackrefCheck { ref ns } => ns.iter().all(|&n| group(n)),
                _ => true,
            })
    }
}
