//! What follows C's compiler: `specialize` makes operations that do the work of several, and
//! `verify` checks what the matcher relies on.

use alloc::boxed::Box;

use super::{AltTable, Follow, Lazy, Next, Op, Program, Repeated};
use crate::enc::Encoding;
use crate::types::*;

/// The bytes below 0x80 of `Op::Word`.
const ASCII_WORD: [u32; 4] = [0, 0x03ff_0000, 0x87ff_fffe, 0x07ff_fffe];

/// How many entries the way that `other` of `Op::PushSet` is about can push before it fails.
pub(super) const OTHER_ROOM: u16 = 3;

/// The bytes that `op` can succeed on, and maybe others, if it is one that fails on some: it then
/// looks at the byte before it does anything else.
pub(super) fn first_bytes(op: &Op) -> Option<BitSet> {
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
        Op::CClassMixNot { bs, .. } => {
            for ((w, o), b) in set.iter_mut().zip(OTHERS).zip(bs) {
                *w = !b | o;
            }
        }
        Op::Word { .. } | Op::WordAscii => {
            set = OTHERS;
            set[..4].copy_from_slice(&ASCII_WORD);
        }
        Op::NoWord | Op::NoWordAscii => {
            set = OTHERS;
            set[..4].copy_from_slice(&ASCII_WORD.map(|w| !w));
        }
        _ => return None,
    }
    Some(set)
}

/// Whether `op` is one that takes a character, for the loops that do so themselves.
pub(super) fn takes_one(op: &Op) -> bool {
    matches!(
        op,
        Op::Str1 { .. }
            | Op::CClass { .. }
            | Op::CClassNot { .. }
            | Op::CClassMix { .. }
            | Op::CClassMb { .. }
            | Op::CClassMbNot { .. }
            | Op::CClassMixNot { .. }
            | Op::Word { .. }
            | Op::WordAscii
            | Op::NoWord
            | Op::NoWordAscii
            | Op::AnyChar
            | Op::AnyCharMl
    )
}

/// Where `op` goes on, if it is one that does so by a `Next`, and else at the operation after it.
pub(super) fn next_of(op: &Op) -> Next {
    match op {
        Op::Str1 { next, .. }
        | Op::Str2 { next, .. }
        | Op::Str { next, .. }
        | Op::CClass { next, .. }
        | Op::CClassNot { next, .. }
        | Op::CClassMix { next, .. }
        | Op::Word { next } => *next,
        _ => Next::default(),
    }
}

/// What two ways can go on with, of which the second is tried when the first has failed. With the
/// `room` of the one that needs more.
fn either(first: Follow, then: Follow) -> Option<Follow> {
    if first.mem_end != 0 && then.mem_end != 0 && first.mem_end != then.mem_end {
        return None;
    }
    let mut set = first.set;
    for (w, t) in set.iter_mut().zip(then.set) {
        *w |= t;
    }
    Some(Follow {
        set,
        at_end: first.at_end || then.at_end,
        then: 0,
        mem_end: first.mem_end | then.mem_end,
        fails: first.fails + then.fails,
        room: first.room.max(then.room),
    })
}

/// `i + addr`, if it is a place in a program of `len` operations.
pub(super) fn target(i: usize, addr: i32, len: usize) -> Option<usize> {
    let to = i.wrapping_add_signed(addr as isize);
    (to < len).then_some(to)
}

/// Whether each of `numbers` is below `n`. That is so if the greatest one is, which is found many
/// at a time.
pub(super) fn all_below(numbers: &[u8; CHAR_MAP_SIZE], n: usize) -> bool {
    usize::from(numbers.iter().fold(0, |most, &j| j.max(most))) < n
}

impl Next {
    /// The operation this goes to from the one at `i`, if there is one.
    pub(super) fn target(self, i: usize, len: usize) -> Option<usize> {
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
        // but for those of the loops that are made one operation
        let has_pop = (0..self.ops.len()).any(|i| {
            self.ops[i] == Op::Pop && !i.checked_sub(2).is_some_and(|i| {
                matches!(&self.ops[i..], [Op::Push { .. }, body, Op::Pop, Op::Jump { addr: -3 }, ..]
                        if takes_one(body))
            })
        });
        for i in 0..self.ops.len() {
            match self.ops[i] {
                Op::PushOrJumpExact1 { addr, c } => {
                    if let Some([Op::Str1 { c: d, .. }, Op::Jump { addr: -2 }, ..]) =
                        self.ops.get(i + 1..)
                    {
                        if c == *d {
                            let follow = self.follow(i, addr);
                            self.ops[i] = Op::PushOrJumpLoop { addr, c, follow };
                        }
                    } else if let Some(&[Op::MemStartPush { num }, ref then, ..]) =
                        self.ops.get(i + 1..)
                    {
                        let mut takes = false;
                        let mut by = 2 * Next::STEP;
                        if let Op::Str1 { c: d, next } = *then {
                            if let (true, Some(to)) = (c == d, by.checked_add(next.0)) {
                                (takes, by) = (true, to);
                            }
                        }
                        self.ops[i] = Op::PushOrJumpMem {
                            addr,
                            num,
                            c,
                            takes,
                            next: Next(by),
                        };
                    }
                }
                Op::Push { addr } => {
                    if let Some(op) = self.push_lazy(i, addr, has_pop) {
                        self.ops[i] = op;
                        continue;
                    }
                    let Some(op) = self.push_and_more(i, addr, has_pop) else {
                        continue;
                    };
                    let is_loop = matches!(op, Op::PushLoop { .. } | Op::PushPopLoop { .. });
                    // the table is made from pushes that are not yet anything else
                    let table = if is_loop { None } else { self.alt_table(i) };
                    let Some(table) = table else {
                        self.ops[i] = op;
                        continue;
                    };
                    // once for an alternation: the other branches get none
                    if let [_, others @ .., _] = &table.branches[..] {
                        for b in others {
                            let b = i.wrapping_add_signed(b.steps());
                            let Some(&Op::Push { addr }) = self.ops.get(b) else {
                                continue;
                            };
                            if let Some(op) = self.push_and_more(b, addr, has_pop) {
                                self.ops[b] = op;
                            }
                        }
                    }
                    self.ops[i] = Op::PushTable { addr, table };
                }
                Op::Repeat { id, addr } => {
                    if let Some(op) = self.repeat_one(i, id, addr) {
                        self.ops[i] = op;
                    }
                }
                Op::AnyCharStar { .. } => {
                    self.ops[i] = Op::AnyCharStar {
                        follow: self.follow(i, 1),
                    };
                }
                Op::AnyCharMlStar { .. } => {
                    self.ops[i] = Op::AnyCharMlStar {
                        follow: self.follow(i, 1),
                    };
                }
                _ => {}
            }
        }
        self.find_seconds();
    }

    /// Finds `Follow::then` for the loops.
    fn find_seconds(&mut self) {
        /// So many sets, for a pattern with thousands of loops not to take long.
        const MOST: usize = 50;

        for i in 0..self.ops.len() {
            let (addr, body) = match self.ops[i] {
                Op::PushLoop { addr, .. }
                | Op::PushOrJumpLoop { addr, .. }
                | Op::RepeatOne { addr, .. } => (addr, 1),
                Op::AnyCharStar { .. } | Op::AnyCharMlStar { .. } => (1, 0),
                Op::PushLazy { addr, next, .. } => (next.steps() as i32, addr),
                _ => continue,
            };
            let Some((mut first, set)) =
                target(i, addr, self.ops.len()).and_then(|at| self.two(at))
            else {
                continue;
            };
            // Not worth it if all that the loop takes can come second, as in a*aa: it is left to tell
            // at the end of the loop only.
            let body = target(i, body, self.ops.len()).and_then(|at| first_bytes(&self.ops[at]));
            let is_of_use = body.is_none_or(|b| b.iter().zip(set).any(|(b, s)| b & !s != 0));
            if !is_of_use && !matches!(self.ops[i], Op::PushLazy { .. }) {
                continue;
            }
            let n = self.seconds.iter().position(|s| *s == set);
            let n = n.unwrap_or(self.seconds.len());
            if n == MOST {
                return;
            }
            if n == self.seconds.len() {
                self.seconds.push(set);
            }
            first.then = n as u16 + 1;
            if let Op::PushLoop { follow, .. }
            | Op::PushOrJumpLoop { follow, .. }
            | Op::RepeatOne { follow, .. }
            | Op::AnyCharStar { follow }
            | Op::AnyCharMlStar { follow } = &mut self.ops[i]
            {
                *follow = first;
            } else if let Op::PushLazy { lazy, .. } = &mut self.ops[i] {
                // one is enough where the loop does not take what comes after it
                if !is_of_use || (0..4).all(|w| lazy.takes[w] & first.set[w] == 0) {
                    first.then = 0;
                }
                lazy.is_exact = true;
                lazy.set_first(first);
                (lazy.mem_start, lazy.if_below) = (0, None);
            }
        }
        // where nothing is known of what comes next, it is only more work than a `Push`
        for op in &mut self.ops {
            if let Op::PushLazy { addr, lazy, .. } = op {
                if lazy.first.set == [!0; BITSET_REAL_SIZE] && lazy.first.at_end {
                    *op = Op::Push { addr: *addr };
                }
            }
        }
    }

    /// `first`, and the bytes after the first character without which it fails, if whatever takes
    /// that character takes it whole, and C notices no difference between the two failures.
    fn two(&self, mut at: usize) -> Option<(Follow, BitSet)> {
        let len = self.ops.len();
        let mut first = self.first_of(at, &mut 12, true)?;
        // `first_of` has gone the same way, which is not longer than that
        for _ in 0..12 {
            at = match *self.ops.get(at)? {
                Op::MemEnd { next, .. } | Op::MemEndPush { next, .. } => next.target(at, len)?,
                Op::MemStartPush { .. } | Op::EmptyCheckStart { .. } | Op::Mark { .. } => at + 1,
                Op::Jump { addr } => target(at, addr, len)?,
                _ => break,
            };
        }
        let op = &self.ops[at];
        let str = match op {
            Op::Str2 { c, d, .. } => &[*c, *d][..],
            Op::Str { s, .. } => s,
            // these can take a part of a character
            Op::Str1 { c: 0x80.., .. } => return None,
            Op::CClass { bs, .. } if bs[4..] != [0; 4] => return None,
            op if takes_one(op) => &[],
            _ => return None,
        };
        // where the first character of the string ends
        let n = match str.first() {
            None => 0,
            Some(0..=0x7f) => 1,
            Some(_) if self.enc == Encoding::Utf8 => {
                core::str::from_utf8(str).ok()?.chars().next()?.len_utf8()
            }
            Some(_) => return None,
        };
        let mut set = BitSet::default();
        if let Some(&c) = str.get(n) {
            bitset_set_bit(&mut set, u32::from(c));
        } else {
            let then = self.first(at + 1, &mut 12)?;
            if then.fails != 1 || then.mem_end != 0 {
                return None;
            }
            // what the first one pushes is still there
            first.room = (first.room + then.room).min(100);
            set = then.set;
        }
        (set != [!0; BITSET_REAL_SIZE]).then_some((first, set))
    }

    /// What is known of what comes at `i + addr`.
    fn follow(&self, i: usize, addr: i32) -> Follow {
        target(i, addr, self.ops.len())
            .and_then(|at| self.first(at, &mut 12))
            .unwrap_or_default()
    }

    /// What is known of the place `at`, from no more than `left` operations.
    fn first(&self, at: usize, left: &mut u32) -> Option<Follow> {
        self.first_of(at, left, false)
    }

    /// `first`, and with `any` also of a place where any character will do.
    fn first_of(&self, at: usize, left: &mut u32, any: bool) -> Option<Follow> {
        const NOTHING: Follow = Follow {
            set: [0; BITSET_REAL_SIZE],
            at_end: false,
            then: 0,
            mem_end: 0,
            fails: 1,
            room: 0,
        };

        *left = left.checked_sub(1)?;
        let len = self.ops.len();
        let op = self.ops.get(at)?;
        let mut first = match *op {
            Op::EndLine | Op::SemiEndBuf => {
                let mut first = NOTHING;
                first.at_end = true;
                bitset_set_bit(&mut first.set, 0x0a);
                first
            }
            Op::EndBuf => Follow {
                at_end: true,
                ..NOTHING
            },
            Op::MemEnd { num, next } => {
                let mut first = self.first_of(next.target(at, len)?, left, any)?;
                if first.mem_end != 0 && first.mem_end != num {
                    return None;
                }
                first.mem_end = num;
                first
            }
            Op::MemEndPush { next, .. } => {
                let mut first = self.first_of(next.target(at, len)?, left, any)?;
                first.room += 1;
                first
            }
            // what comes off the stack again restores the group
            Op::MemStartPush { .. } => {
                let mut first = self.first_of(at + 1, left, any)?;
                first.room += 1;
                if first.mem_end != 0 {
                    return None;
                }
                first
            }
            Op::EmptyCheckStart { .. } => {
                let mut first = self.first_of(at + 1, left, any)?;
                first.room += 1;
                first
            }
            // what they push is no way back, and tells nothing once it is off again
            Op::Mark { .. } => {
                let mut first = self.first_of(at + 1, left, any)?;
                first.room += 1;
                first
            }
            // It fails here or at the next operation, which has to come to the same.
            Op::WordBoundary { .. } | Op::NoWordBoundary { .. } | Op::BeginBuf | Op::BeginLine => {
                let first = self.first_of(at + 1, left, any)?;
                if first.fails != 1 || first.mem_end != 0 {
                    return None;
                }
                first
            }
            // the count, and where it can be 0 a way back
            Op::Repeat { id, addr }
            | Op::RepeatNg { id, addr }
            | Op::RepeatOne { id, addr, .. } => {
                let range = self.repeat_range.get(usize::try_from(id).ok()?)?;
                let body = self.first_of(at + 1, left, any)?;
                let mut first = if range.lower == 0 {
                    either(body, self.first_of(target(at, addr, len)?, left, any)?)?
                } else {
                    body
                };
                first.room += 2;
                first
            }
            Op::Jump { addr } => self.first_of(target(at, addr, len)?, left, any)?,
            // It fails here if there are too many calls already, which has to come to the same.
            Op::Call { addr } => {
                let mut first = self.first_of(addr, left, any)?;
                if first.fails != 1 || first.mem_end != 0 {
                    return None;
                }
                first.room += 1;
                first
            }
            Op::PushOrJumpExact1 { addr, c }
            | Op::PushOrJumpLoop { addr, c, .. }
            | Op::PushOrJumpMem { addr, c, .. } => {
                let mut first = self.first_of(target(at, addr, len)?, left, any)?;
                bitset_set_bit(&mut first.set, u32::from(c));
                first
            }
            // for a loop, too, the operation after it fails first
            Op::Push { addr }
            | Op::PushSet { addr, .. }
            | Op::PushMem { addr, .. }
            | Op::PushStr1 { addr, .. }
            | Op::PushTable { addr, .. }
            | Op::PushLazy { addr, .. }
            | Op::PushLoop { addr, .. }
            | Op::PushPopLoop { addr } => {
                let first = self.first_of(at + 1, left, any)?;
                let then = self.first_of(target(at, addr, len)?, left, any)?;
                let room = (first.room + 1).max(then.room);
                Follow {
                    room,
                    ..either(first, then)?
                }
            }
            Op::AnyChar | Op::AnyCharMl if any => {
                let mut set = [!0; BITSET_REAL_SIZE];
                if self.ops[at] == Op::AnyChar {
                    bitset_clear_bit(&mut set, 0x0a);
                }
                Follow { set, ..NOTHING }
            }
            ref op => Follow {
                set: first_bytes(op)?,
                ..NOTHING
            },
        };
        if first.at_end && first.set == [!0; BITSET_REAL_SIZE] {
            return None;
        }
        // always so: there are not that many operations to go through
        first.room = first.room.min(100);
        Some(first)
    }

    /// An operation that a `Jump` follows goes to where that leads.
    fn skip_jump(&mut self, i: usize) {
        /// Jumps can go round in a circle.
        const MOST: usize = 4;

        // without one, it goes on to the next operation, as it was made
        if !matches!(self.ops.get(i + 1), Some(Op::Jump { .. })) {
            return;
        }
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

    /// What to make of the `Repeat` at `i`.
    fn repeat_one(&self, i: usize, id: i32, addr: i32) -> Option<Op> {
        let [body, Op::RepeatInc { id: end }] = self.ops.get(i + 1..i + 3)? else {
            return None;
        };
        let range = self.repeat_range.get(usize::try_from(id).ok()?)?;
        let (lower, upper) = (range.lower, range.upper);
        if !takes_one(body) || *end != id || addr != 3 || lower > upper || upper == 0 {
            return None;
        }
        Some(Op::RepeatOne {
            id,
            addr,
            lower: lower.try_into().ok()?,
            upper: upper.try_into().ok()?,
            follow: self.follow(i, addr),
        })
    }

    /// What to make of the `Push` at `i` and the operation after it.
    fn push_and_more(&self, i: usize, addr: i32, has_pop: bool) -> Option<Op> {
        let body = self.ops.get(i + 1)?;
        if takes_one(body) {
            match self.ops.get(i + 2..) {
                Some([Op::Jump { addr: -2 }, ..]) => {
                    let follow = self.follow(i, addr);
                    return Some(Op::PushLoop { addr, follow });
                }
                Some([Op::Pop, Op::Jump { addr: -3 }, ..]) => {
                    return Some(Op::PushPopLoop { addr });
                }
                _ => {}
            }
        }
        if let Op::Str1 { c, next } = *body {
            let next = Next(next.0.checked_add(Next::STEP)?);
            return Some(Op::PushStr1 { addr, c, next });
        }
        let mut first = self.first(i + 1, &mut 12)?;
        if first.mem_end != 0 {
            return None;
        }
        first.room += 1;
        // `Pop` takes the last entry off, and that has to be there
        let other = target(i, addr, self.ops.len())
            .filter(|_| !has_pop)
            .and_then(|to| self.only_byte(to));
        if let Op::MemStartPush { num } = *body {
            return Some(Op::PushMem {
                addr,
                num,
                first,
                other,
            });
        }
        Some(Op::PushSet { addr, first, other })
    }

    /// The `Push` at `i` of a lazy loop over one character, or of one that is lazily left out.
    fn push_lazy(&self, i: usize, addr: i32, has_pop: bool) -> Option<Op> {
        let len = self.ops.len();
        let at = target(i, addr, len)?;
        let body = self.ops.get(at)?;
        // `Pop` takes the last entry off, and that has to be there
        if has_pop || !takes_one(body) {
            return None;
        }
        let after = next_of(body).target(at, len)?;
        let is_loop = at < i && after == i;
        let is_optional = addr == 2 && matches!(self.ops.get(i + 1), Some(Op::Jump { .. }));
        if !is_loop && !is_optional {
            return None;
        }
        let ascii = match body {
            Op::AnyChar => [!(1 << 0x0a), !0, !0, !0],
            Op::AnyCharMl | Op::CClassMbNot { .. } => [!0; 4],
            _ => *first_bytes(body)?.first_chunk()?,
        };
        let mut takes = [!0; BITSET_REAL_SIZE];
        takes[..4].copy_from_slice(&ascii);

        let mut main = i + 1;
        while let Some(&Op::Jump { addr }) = self.ops.get(main) {
            let to = target(main, addr, len)?;
            // no circle
            if to <= main {
                return None;
            }
            main = to;
        }
        let exact = self.first(main, &mut 12);
        let is_exact = exact.is_some();
        let (first, mem_start, if_below) = match exact {
            Some(first) => (first, 0, None),
            None => self.first_after_lazy(main).unwrap_or_default(),
        };
        let by = |to: usize| Next::by(i32::try_from(to as isize - i as isize).ok()?);
        let mut lazy = Lazy {
            first,
            is_exact,
            takes,
            stop: [!0; BITSET_REAL_SIZE],
            after: by(after)?,
            mem_start,
            if_below,
        };
        lazy.set_first(first);
        Some(Op::PushLazy {
            addr,
            next: by(main)?,
            lazy: Box::new(lazy),
        })
    }

    /// `first` at `at`, also where that is the end of a repeat of more than one operation: with the
    /// most failures there can be, and the group whose start is set, for `Lazy`.
    fn first_after_lazy(&self, mut at: usize) -> Option<(Follow, i32, Option<Repeated>)> {
        let len = self.ops.len();
        let mut mem_end = 0;
        if let Op::MemEnd { num, next } = *self.ops.get(at)? {
            (mem_end, at) = (num, next.target(at, len)?);
        }
        let start = |at: usize| match self.ops.get(at) {
            Some(&Op::MemStart { num }) => (num, at + 1),
            _ => (0, at),
        };
        let (mut first, mem_start, if_below) = if let Op::RepeatInc { id } = *self.ops.get(at)? {
            let range = self.repeat_range.get(usize::try_from(id).ok()?)?;
            let (num, body) = start(range.pcode);
            let again = self.first(body, &mut 12)?;
            let then = self.first(at + 1, &mut 12)?;
            // which of them has been tried it does not tell
            if again.mem_end != 0 || then.mem_end != 0 {
                return None;
            }
            let mut first = either(again, then)?;
            first.room += 2;
            (first, num, Some((id, range.upper)))
        } else {
            let (num, body) = start(at);
            (self.first(body, &mut 12)?, num, None)
        };
        if mem_end != 0 {
            if first.mem_end != 0 && first.mem_end != mem_end {
                return None;
            }
            first.mem_end = mem_end;
        }
        // the same group, ended and started again: both are set
        Some((first, mem_start, if_below))
    }

    /// The byte without which what comes at `at` fails, once, after no more than `OTHER_ROOM`
    /// entries, if there is one.
    fn only_byte(&self, mut at: usize) -> Option<u8> {
        for _ in 0..=OTHER_ROOM {
            at = match *self.ops.get(at)? {
                Op::Str1 { c, .. } | Op::Str2 { c, .. } => return Some(c),
                Op::Str { ref s, .. } => return s.first().copied(),
                Op::Jump { addr } => target(at, addr, self.ops.len())?,
                Op::Call { addr } => addr,
                Op::MemStartPush { .. } => at + 1,
                _ => return None,
            };
        }
        None
    }

    /// The table for the alternation, or the like, that starts at `i`, if it has more than two
    /// branches.
    fn alt_table(&self, i: usize) -> Option<Box<AltTable>> {
        const MOST: usize = 250;

        // most pushes are no alternation
        let another = |i: usize| match self.ops.get(i) {
            Some(&Op::Push { addr }) => target(i, addr, self.ops.len()),
            _ => None,
        };
        another(another(i)?)?;

        // the first branch that has a byte gets it, the last one what is left at the end
        let mut by_byte = [u8::MAX; CHAR_MAP_SIZE];
        let mut left = [!0; BITSET_REAL_SIZE];
        let mut branches = [Next(0); MOST];
        let mut last = 0;
        let mut at = i;
        loop {
            *branches.get_mut(last)? = Next::by(i32::try_from(at.checked_sub(i)?).ok()?)?;
            // the pushes further on are not yet anything else
            let Some(&Op::Push { addr }) = self.ops.get(at) else {
                break;
            };
            if addr <= 0 || last + 1 == MOST {
                break;
            }
            match self.ops.get(at + 1) {
                Some(&Op::Str1 { c, .. }) => {
                    let to = &mut by_byte[usize::from(c)];
                    *to = (*to).min(last as u8);
                    bitset_clear_bit(&mut left, u32::from(c));
                }
                op => {
                    let Some(set) = op.and_then(first_bytes) else {
                        break;
                    };
                    for (w, (left, bits)) in left.iter_mut().zip(set).enumerate() {
                        let mut bits = bits & *left;
                        *left &= !bits;
                        while bits != 0 {
                            by_byte[w * 32 + bits.trailing_zeros() as usize] = last as u8;
                            bits &= bits - 1;
                        }
                    }
                }
            }
            last += 1;
            at = target(at, addr, self.ops.len())?;
        }
        if last < 2 {
            return None;
        }
        for j in &mut by_byte {
            *j = (*j).min(last as u8);
        }
        Some(Box::new(AltTable {
            by_byte,
            branches: branches[..=last].to_vec(),
        }))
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
                Op::PushPopLoop { addr } => inside(i, addr) && i + 1 < len,
                Op::PushLoop { addr, ref follow } => {
                    inside(i, addr) && i + 1 < len && group(follow.mem_end)
                }
                Op::PushOrJumpLoop {
                    addr, ref follow, ..
                } => inside(i, addr) && group(follow.mem_end),
                Op::AnyCharStar { ref follow } | Op::AnyCharMlStar { ref follow } => {
                    group(follow.mem_end)
                }
                Op::PushStr1 { addr, next, .. } => inside(i, addr) && next_in(i, next),
                Op::PushLazy {
                    addr,
                    next,
                    ref lazy,
                } => {
                    inside(i, addr)
                        && next_in(i, next)
                        && next_in(i, lazy.after)
                        && group(lazy.first.mem_end)
                        && group(lazy.mem_start)
                }
                Op::PushOrJumpMem {
                    addr, num, next, ..
                } => inside(i, addr) && group(num) && next_in(i, next),
                // which goes on after the `MemStartPush`
                Op::PushMem { addr, num, .. } => inside(i, addr) && i + 2 < len && group(num),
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
                        && all_below(&table.by_byte, table.branches.len())
                }
                Op::Jump { addr }
                | Op::Push { addr }
                | Op::PushSuper { addr }
                | Op::PushSet { addr, .. }
                | Op::PushOrJumpExact1 { addr, .. }
                | Op::PushIfPeekNext { addr, .. }
                | Op::StepBackStart { addr, .. } => inside(i, addr),
                Op::Repeat { id, addr } | Op::RepeatNg { id, addr } => {
                    inside(i, addr) && repeat(id)
                }
                Op::RepeatOne {
                    id,
                    addr,
                    ref follow,
                    ..
                } => inside(i, addr) && i + 1 < len && repeat(id) && group(follow.mem_end),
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
