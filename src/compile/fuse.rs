//! What follows C's compiler: `specialize` makes operations that do the work of several, and
//! `verify` checks what the matcher relies on.

use alloc::boxed::Box;
use alloc::vec::Vec;

use super::{AltBranches, AltTable, Follow, Lazy, Next, Op, Program, Repeated};
use crate::enc::Encoding;
use crate::types::*;

/// Codegen flags telling [`Program::specialize`] which passes can be skipped.
pub(super) const HAS_JUMP: u8 = 1 << 0;
pub(super) const HAS_POP: u8 = 1 << 1;
pub(super) const HAS_SPECIALIZABLE: u8 = 1 << 2;

/// So many second-byte sets, for a pattern with thousands of loops not to take long.
const MOST_SECONDS: usize = 50;

/// Outcome of trying to specialize a `Push` as a lazy loop/optional.
enum LazyOutcome {
    NotLazy,
    /// Lazy loop/optional where nothing is known of what follows: leave as `Op::Push` without
    /// allocating `Box<Lazy>` or falling through to `push_and_more`.
    KeepPush,
    Specialized(Op),
}

/// The bytes below 0x80 of `Op::Word`.
const ASCII_WORD: [u32; 4] = [0, 0x03ff_0000, 0x87ff_fffe, 0x07ff_fffe];

/// How many entries the way that `other` of `Op::PushSet` is about can push before it fails.
pub(crate) const OTHER_ROOM: u16 = 3;

/// Maximum `Follow::room` for nested loops propagated by `push_deep` (`only_light` fits
/// `room + 2` into `u8`).
const MOST_ROOM_DEEP: u16 = 250;

/// The set of `c` alone. Made as a whole: it is mostly read at once, and a processor lets a read of
/// all wait for a write to a part of it just before.
pub(super) fn only(c: u8) -> BitSet {
    core::array::from_fn(|w| u32::from(w == usize::from(c / 32)) << (c % 32))
}

/// The bytes that `op` can succeed on, and maybe others, if it is one that fails on some: it then
/// looks at the byte before it does anything else.
pub(super) fn first_bytes(op: &Op) -> Option<BitSet> {
    /// All bytes that are not ASCII, for the characters that they are part of.
    const OTHERS: BitSet = [0, 0, 0, 0, !0, !0, !0, !0];

    let with_others = |set: BitSet| core::array::from_fn(|w| set[w] | OTHERS[w]);
    let not = |set: &BitSet| set.map(|w| !w);
    let word = |not: u32| core::array::from_fn(|w| ASCII_WORD.get(w).map_or(!0, |set| set ^ not));
    Some(match op {
        Op::Str1 { c, .. } | Op::Str2 { c, .. } => only(*c),
        Op::Str { s, .. } => only(*s.first()?),
        Op::CClass { bs, .. } => *bs,
        Op::CClassMix { bs, .. } => with_others(*bs),
        Op::CClassMb { .. } => OTHERS,
        Op::CClassNot { bs, .. } => not(bs),
        Op::CClassMixNot { bs, .. } => with_others(not(bs)),
        Op::Word { .. } | Op::WordAscii => word(0),
        Op::NoWord | Op::NoWordAscii => word(!0),
        _ => return None,
    })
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
    #[inline]
    pub(super) fn target(self, i: usize, len: usize) -> Option<usize> {
        const IS_POW2: bool = Next::STEP.count_ones() == 1;
        let steps = if IS_POW2 {
            if self.0 & (Self::STEP - 1) != 0 {
                return None;
            }
            self.0 >> Self::STEP.trailing_zeros()
        } else {
            if self.0 % Self::STEP != 0 {
                return None;
            }
            self.0 / Self::STEP
        };
        target(i, steps, len)
    }
}

impl Program {
    /// Turns some operations into ones that also do the work of those that follow, so that the
    /// matcher goes on without dispatching. It moves no operation, and what the matcher finds,
    /// the backtracks it counts and the stack it uses stay the same.
    pub(super) fn specialize(&mut self, flags: u8) {
        debug_assert!(
            flags & HAS_JUMP != 0
                || !(1..self.ops.len()).any(|i| {
                    matches!(self.ops[i], Op::Jump { .. })
                        && matches!(
                            self.ops[i - 1],
                            Op::Str1 { .. }
                                | Op::Str2 { .. }
                                | Op::Str { .. }
                                | Op::CClass { .. }
                                | Op::CClassNot { .. }
                                | Op::CClassMix { .. }
                                | Op::Word { .. }
                                | Op::MemEnd { .. }
                                | Op::MemEndPush { .. }
                        )
                })
        );
        debug_assert!(
            flags & HAS_POP != 0
                || !(0..self.ops.len()).any(|i| {
                    self.ops[i] == Op::Pop
                        && !i.checked_sub(2).is_some_and(|i| {
                            matches!(
                                &self.ops[i..],
                                [Op::Push { .. }, body, Op::Pop, Op::Jump { addr: -3 }, ..]
                                    if takes_one(body)
                            )
                        })
                })
        );
        debug_assert!(
            flags & HAS_SPECIALIZABLE != 0
                || !self.ops.iter().any(|op| matches!(
                    op,
                    Op::Push { .. }
                        | Op::PushOrJumpExact1 { .. }
                        | Op::PushIfPeekNext { .. }
                        | Op::Repeat { .. }
                        | Op::RepeatNg { .. }
                        | Op::AnyCharStar { .. }
                        | Op::AnyCharMlStar { .. }
                ))
        );

        if flags & (HAS_JUMP | HAS_SPECIALIZABLE) == 0 {
            return;
        }
        if flags & HAS_JUMP != 0 {
            for i in 1..self.ops.len() {
                if matches!(self.ops[i], Op::Jump { .. }) {
                    self.skip_jump(i - 1);
                }
            }
        }
        if flags & HAS_SPECIALIZABLE == 0 {
            return;
        }
        // but for those of the loops that are made one operation
        let has_pop = flags & HAS_POP != 0
            && (0..self.ops.len()).any(|i| {
                self.ops[i] == Op::Pop
                    && !i.checked_sub(2).is_some_and(|i| {
                        matches!(
                            &self.ops[i..],
                            [Op::Push { .. }, body, Op::Pop, Op::Jump { addr: -3 }, ..]
                                if takes_one(body)
                        )
                    })
            });
        let mut seconds_full = false;
        let mut is_deep = false;
        for i in 0..self.ops.len() {
            match self.ops[i] {
                Op::PushOrJumpExact1 { addr, c } => {
                    if let Some([Op::Str1 { c: d, .. }, Op::Jump { addr: -2 }, ..]) =
                        self.ops.get(i + 1..)
                    {
                        if c == *d {
                            let known = self.first_at(i, addr);
                            self.ops[i] = Op::PushOrJumpLoop {
                                addr,
                                c,
                                follow: known.unwrap_or_default(),
                            };
                            if !seconds_full {
                                self.attach_second(i, addr, 1, known, &mut seconds_full);
                            }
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
                    if !has_pop && (addr < 0 || addr == 2) {
                        match self.push_lazy(i, addr, has_pop, &mut seconds_full) {
                            LazyOutcome::Specialized(op) => {
                                self.ops[i] = op;
                                continue;
                            }
                            LazyOutcome::KeepPush => continue,
                            LazyOutcome::NotLazy => {}
                        }
                    }
                    if self.ops.get(i + 1).is_some_and(takes_one) {
                        match self.ops.get(i + 2..) {
                            Some([Op::Jump { addr: -2 }, ..]) => {
                                let known = self.first_at(i, addr);
                                self.ops[i] = Op::PushLoop {
                                    addr,
                                    follow: known.unwrap_or_default(),
                                };
                                if !seconds_full {
                                    self.attach_second(i, addr, 1, known, &mut seconds_full);
                                }
                                continue;
                            }
                            Some([Op::Pop, Op::Jump { addr: -3 }, ..]) => {
                                self.ops[i] = Op::PushPopLoop { addr };
                                continue;
                            }
                            _ => {}
                        }
                    }
                    // Try `alt_table` before `push_and_more`: any `Push` whose body has
                    // `first_bytes` (required for `alt_table`) would also succeed in
                    // `push_and_more`.
                    if let Some(table) = self.alt_table(i) {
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
                        continue;
                    }
                    let Some(op) = self.push_and_more(i, addr, has_pop) else {
                        is_deep |= self.inner_loop(i).is_some();
                        continue;
                    };
                    self.ops[i] = op;
                }
                // A branch further ahead that an earlier `PushTable` specialized into `PushLoop`.
                Op::PushLoop { addr, follow } => {
                    if !seconds_full {
                        let known = (!(follow.at_end && follow.set == [!0; BITSET_REAL_SIZE]))
                            .then_some(follow);
                        self.attach_second(i, addr, 1, known, &mut seconds_full);
                    }
                }
                Op::PushIfPeekNext { addr, c } => {
                    if let Some([body, Op::Jump { addr: -2 }, ..]) = self.ops.get(i + 1..) {
                        if takes_one(body) {
                            let disjoint =
                                first_bytes(body).is_some_and(|fb| !bitset_at(&fb, u32::from(c)));
                            self.ops[i] = Op::PushIfPeekNextLoop { addr, c, disjoint };
                        }
                    }
                }
                Op::Repeat { id, addr } => {
                    if let Some(op) = self.repeat_one(i, id, addr) {
                        let known = match &op {
                            Op::RepeatOne { follow, .. } => (!(follow.at_end
                                && follow.set == [!0; BITSET_REAL_SIZE]))
                                .then_some(*follow),
                            _ => None,
                        };
                        self.ops[i] = op;
                        if !seconds_full {
                            self.attach_second(i, addr, 1, known, &mut seconds_full);
                        }
                    }
                }
                Op::RepeatNg { id, addr } => {
                    if let Some(op) = self.repeat_one_ng(i, id, addr) {
                        let known = match &op {
                            Op::RepeatOneNg { follow, .. } => (!(follow.at_end
                                && follow.set == [!0; BITSET_REAL_SIZE]))
                                .then_some(*follow),
                            _ => None,
                        };
                        self.ops[i] = op;
                        if !seconds_full {
                            self.attach_second(i, addr, 1, known, &mut seconds_full);
                        }
                    }
                }
                Op::AnyCharStar { .. } => {
                    let known = self.first_at(i, 1);
                    self.ops[i] = Op::AnyCharStar {
                        follow: known.unwrap_or_default(),
                    };
                    if !seconds_full {
                        self.attach_second(i, 1, 0, known, &mut seconds_full);
                    }
                }
                Op::AnyCharMlStar { .. } => {
                    let known = self.first_at(i, 1);
                    self.ops[i] = Op::AnyCharMlStar {
                        follow: known.unwrap_or_default(),
                    };
                    if !seconds_full {
                        self.attach_second(i, 1, 0, known, &mut seconds_full);
                    }
                }
                _ => {}
            }
        }
        if is_deep {
            self.push_deep(has_pop);
        }
    }

    /// Loops over what starts with another such loop, deeper than `first` looks: what comes next
    /// in each is what comes next in the one inside it.
    fn push_deep(&mut self, has_pop: bool) {
        for i in (0..self.ops.len()).rev() {
            if let Op::Push { addr } = self.ops[i] {
                if let Some(op) = self.push_around(i, addr, has_pop) {
                    self.ops[i] = op;
                }
            }
        }
    }

    /// Where the body of a loop goes on, if the `Push` at `i` is that of one whose body, or the
    /// group that it is, starts with a loop: past the `Push` of that.
    fn inner_loop(&self, i: usize) -> Option<usize> {
        let at = i + 1 + usize::from(matches!(self.ops.get(i + 1)?, Op::MemStartPush { .. }));
        match *self.ops.get(at)? {
            Op::Jump { addr } => target(at, addr, self.ops.len()),
            _ => None,
        }
    }

    /// What to make of the `Push` at `i`, if what comes after it is known from the one inside.
    fn push_around(&self, i: usize, addr: i32, has_pop: bool) -> Option<Op> {
        let inner = self.inner_loop(i)?.checked_sub(1)?;
        let (Op::PushMem { first, .. } | Op::PushSet { first, .. }) = *self.ops.get(inner)? else {
            return None;
        };
        let other = self.other_byte(i, addr, has_pop);
        // `first` counts the entry of a `Push` already (the inner `Jump` skips the inner `Push`).
        Some(match self.ops[i + 1] {
            Op::MemStartPush { .. } if first.room >= MOST_ROOM_DEEP => return None,
            Op::MemStartPush { num } => Op::PushMem {
                addr,
                num,
                first: Follow {
                    room: first.room + 1,
                    ..first
                },
                other,
            },
            _ => Op::PushSet { addr, first, other },
        })
    }

    /// The sole byte that can start the exit branch of a `Push` at `i`, if no `Pop` requires its
    /// stack entry to remain present.
    fn other_byte(&self, i: usize, addr: i32, has_pop: bool) -> Option<u8> {
        target(i, addr, self.ops.len())
            .filter(|_| !has_pop)
            .and_then(|to| self.only_byte(to))
    }

    /// Finds `Follow::then` for a single loop operation at `i`.
    fn attach_second(
        &mut self,
        i: usize,
        addr: i32,
        body: i32,
        known_first: Option<Follow>,
        seconds_full: &mut bool,
    ) {
        let Some(at) = target(i, addr, self.ops.len()) else {
            return;
        };
        if matches!(self.ops.get(at), None | Some(Op::End)) {
            return;
        }
        let Some((mut first, set)) = self.two(at, known_first) else {
            return;
        };
        // Not worth it if all that the loop takes can come second, as in a*aa: it is left to tell
        // at the end of the loop only.
        let body = target(i, body, self.ops.len()).and_then(|at| first_bytes(&self.ops[at]));
        let is_of_use = body.is_none_or(|b| b.iter().zip(set).any(|(b, s)| b & !s != 0));
        if !is_of_use {
            return;
        }
        let Some(then_id) = self.intern_second(set, seconds_full) else {
            return;
        };
        first.then = then_id;
        if let Op::PushLoop { follow, .. }
        | Op::PushOrJumpLoop { follow, .. }
        | Op::RepeatOne { follow, .. }
        | Op::RepeatOneNg { follow, .. }
        | Op::AnyCharStar { follow }
        | Op::AnyCharMlStar { follow } = &mut self.ops[i]
        {
            *follow = first;
        }
    }

    /// Adds `set` to `self.seconds` (up to `MOST_SECONDS`) and returns its 1-based id.
    fn intern_second(&mut self, set: BitSet, seconds_full: &mut bool) -> Option<u16> {
        let n = self
            .seconds
            .iter()
            .position(|s| *s == set)
            .unwrap_or(self.seconds.len());
        if n == MOST_SECONDS {
            *seconds_full = true;
            return None;
        }
        if n == self.seconds.len() {
            self.seconds.push(set);
        }
        Some(n as u16 + 1)
    }

    /// `first`, and the bytes after the first character without which it fails, if whatever takes
    /// that character takes it whole, and C notices no difference between the two failures.
    /// `known_first` is `self.first(orig_at, &mut 12)` already computed by the caller.
    fn two(&self, orig_at: usize, known_first: Option<Follow>) -> Option<(Follow, BitSet)> {
        let len = self.ops.len();
        let mut at = orig_at;
        for _ in 0..12 {
            at = match *self.ops.get(at)? {
                Op::MemEnd { next, .. } | Op::MemEndPush { next, .. } => next.target(at, len)?,
                Op::MemStartPush { .. }
                | Op::EmptyCheckStart { .. }
                | Op::Mark { .. }
                | Op::SaveVal { .. } => at + 1,
                Op::Jump { addr } => target(at, addr, len)?,
                _ => break,
            };
        }
        let op = self.ops.get(at)?;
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
        let then_room;
        if let Some(&c) = str.get(n) {
            bitset_set_bit(&mut set, u32::from(c));
            then_room = 0;
        } else {
            if matches!(self.ops.get(at + 1), None | Some(Op::End)) {
                return None;
            }
            let then = self.first(at + 1, &mut 12)?;
            if then.fails != 1 || then.mem_end != 0 || then.set == [!0; BITSET_REAL_SIZE] {
                return None;
            }
            then_room = then.room;
            set = then.set;
        }
        let mut first = match known_first {
            Some(first) => first,
            None if matches!(op, Op::AnyChar | Op::AnyCharMl) => {
                self.first_of(orig_at, &mut 12, true)?
            }
            None => return None,
        };
        if then_room != 0 {
            // what the first one pushes is still there
            first.room = (first.room + then_room).min(100);
        }
        Some((first, set))
    }

    /// What is known of what comes at `i + addr`, as `Option<Follow>`.
    fn first_at(&self, i: usize, addr: i32) -> Option<Follow> {
        target(i, addr, self.ops.len()).and_then(|at| self.first(at, &mut 12))
    }

    /// What is known of what comes at `i + addr`.
    fn follow(&self, i: usize, addr: i32) -> Follow {
        self.first_at(i, addr).unwrap_or_default()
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
            Op::Mark { .. } | Op::SaveVal { .. } => {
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
            | Op::RepeatOne { id, addr, .. }
            | Op::RepeatOneNg { id, addr, .. } => {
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

    /// The operation at `i`, which a `Jump` follows, goes to where that leads.
    fn skip_jump(&mut self, i: usize) {
        /// Jumps can go round in a circle.
        const MOST: usize = 4;

        if !matches!(
            self.ops[i],
            Op::Str1 { .. }
                | Op::Str2 { .. }
                | Op::Str { .. }
                | Op::CClass { .. }
                | Op::CClassNot { .. }
                | Op::CClassMix { .. }
                | Op::Word { .. }
                | Op::MemEnd { .. }
                | Op::MemEndPush { .. }
        ) {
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

    /// What to make of the `RepeatNg` at `i`.
    fn repeat_one_ng(&self, i: usize, id: i32, addr: i32) -> Option<Op> {
        let [body, Op::RepeatIncNg { id: end }] = self.ops.get(i + 1..i + 3)? else {
            return None;
        };
        let range = self.repeat_range.get(usize::try_from(id).ok()?)?;
        let (lower, upper) = (range.lower, range.upper);
        if !takes_one(body) || *end != id || addr != 3 || lower > upper || upper == 0 {
            return None;
        }
        Some(Op::RepeatOneNg {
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
        let other = self.other_byte(i, addr, has_pop);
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
    /// Checks whether anything is known of what follows (including a second byte) before
    /// allocating `Box<Lazy>`.
    fn push_lazy(
        &mut self,
        i: usize,
        addr: i32,
        has_pop: bool,
        seconds_full: &mut bool,
    ) -> LazyOutcome {
        // `Pop` takes the last entry off, and that has to be there; lazy loops jump backward
        // (`addr < 0`) and lazy optionals have `addr == 2` over a `Jump`.
        if has_pop
            || (addr >= 0 && !(addr == 2 && matches!(self.ops.get(i + 1), Some(Op::Jump { .. }))))
        {
            return LazyOutcome::NotLazy;
        }
        let len = self.ops.len();
        let Some(at) = target(i, addr, len) else {
            return LazyOutcome::NotLazy;
        };
        let Some(body) = self.ops.get(at) else {
            return LazyOutcome::NotLazy;
        };
        if !takes_one(body) {
            return LazyOutcome::NotLazy;
        }
        let Some(after) = next_of(body).target(at, len) else {
            return LazyOutcome::NotLazy;
        };
        let is_loop = at < i && after == i;
        let is_optional = addr == 2 && matches!(self.ops.get(i + 1), Some(Op::Jump { .. }));
        if !is_loop && !is_optional {
            return LazyOutcome::NotLazy;
        }
        let mut takes = [!0; BITSET_REAL_SIZE];
        match body {
            Op::AnyChar => takes[0] = !(1 << 0x0a),
            Op::AnyCharMl | Op::CClassMbNot { .. } => {}
            _ => {
                let Some(fb) = first_bytes(body) else {
                    return LazyOutcome::NotLazy;
                };
                takes = fb;
            }
        }

        let mut main = i + 1;
        while let Some(&Op::Jump { addr }) = self.ops.get(main) {
            let Some(to) = target(main, addr, len) else {
                return LazyOutcome::NotLazy;
            };
            // no circle
            if to <= main {
                return LazyOutcome::NotLazy;
            }
            main = to;
        }
        let by = |to: usize| Next::by(i32::try_from(to as isize - i as isize).ok()?);
        let (Some(after_next), Some(main_next)) = (by(after), by(main)) else {
            return LazyOutcome::NotLazy;
        };

        let exact = self.first(main, &mut 12);
        let mut is_exact = exact.is_some();
        let (mut first, mut mem_start, mut if_below) = match exact {
            Some(first) => (first, 0, None),
            None => self.first_after_lazy(main).unwrap_or_default(),
        };

        if !*seconds_full {
            if let Some((mut first2, set)) = self.two(main, exact) {
                let body_fb = first_bytes(&self.ops[at]);
                let is_of_use = body_fb.is_none_or(|b| b.iter().zip(set).any(|(b, s)| b & !s != 0));
                // one is enough where the loop does not take what comes after it
                let need_second = is_of_use && (0..4).any(|w| takes[w] & first2.set[w] != 0);
                if need_second {
                    if let Some(then_id) = self.intern_second(set, seconds_full) {
                        first2.then = then_id;
                        is_exact = true;
                        first = first2;
                        mem_start = 0;
                        if_below = None;
                    }
                } else {
                    first2.then = 0;
                    is_exact = true;
                    first = first2;
                    mem_start = 0;
                    if_below = None;
                }
            }
        }

        // where nothing is known of what comes next, it is only more work than a `Push`
        if first.set == [!0; BITSET_REAL_SIZE] && first.at_end {
            return LazyOutcome::KeepPush;
        }

        let mut lazy = Lazy {
            first,
            is_exact,
            takes,
            stop: [!0; BITSET_REAL_SIZE],
            after: after_next,
            mem_start,
            if_below,
        };
        lazy.set_first(first);
        LazyOutcome::Specialized(Op::PushLazy {
            addr,
            next: main_next,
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

        // most pushes are no alternation; check the first two forward branches before allocating
        let another_fwd = |at: usize| match self.ops.get(at) {
            Some(&Op::Push { addr }) if addr > 0 => target(at, addr, self.ops.len()),
            _ => None,
        };
        let has_first = |at: usize| match self.ops.get(at) {
            Some(Op::Str { s, .. }) => !s.is_empty(),
            Some(
                Op::Str1 { .. }
                | Op::Str2 { .. }
                | Op::CClass { .. }
                | Op::CClassMix { .. }
                | Op::CClassMb { .. }
                | Op::CClassNot { .. }
                | Op::CClassMixNot { .. }
                | Op::Word { .. }
                | Op::WordAscii
                | Op::NoWord
                | Op::NoWordAscii,
            ) => true,
            _ => false,
        };
        let b1 = another_fwd(i)?;
        another_fwd(b1)?;
        if !matches!(self.ops.get(b1 - 1), Some(Op::Jump { .. }))
            || !has_first(i + 1)
            || !has_first(b1 + 1)
        {
            return None;
        }

        // the first branch that has a byte gets it, the last one what is left at the end
        let mut by_byte = [u8::MAX; CHAR_MAP_SIZE];
        let mut left = [!0; BITSET_REAL_SIZE];
        let mut inline = [Next(0); 12];
        let mut heap: Vec<Next> = Vec::new();
        let mut count = 0usize;
        let mut last = 0usize;
        let mut at = i;
        loop {
            let next = Next::by(i32::try_from(at.checked_sub(i)?).ok()?)?;
            if heap.is_empty() && count < inline.len() {
                inline[count] = next;
                count += 1;
            } else {
                if heap.is_empty() {
                    heap.reserve(24);
                    heap.extend_from_slice(&inline[..count]);
                }
                heap.push(next);
            }
            // the pushes further on are not yet anything else
            let Some(&Op::Push { addr }) = self.ops.get(at) else {
                break;
            };
            if addr <= 0 || last + 1 == MOST {
                break;
            }
            match self.ops.get(at + 1) {
                Some(&Op::Str1 { c, .. } | &Op::Str2 { c, .. }) => {
                    let to = &mut by_byte[usize::from(c)];
                    if *to == u8::MAX {
                        *to = last as u8;
                        bitset_clear_bit(&mut left, u32::from(c));
                    }
                }
                Some(Op::Str { s, .. }) => {
                    let Some(&c) = s.first() else {
                        break;
                    };
                    let to = &mut by_byte[usize::from(c)];
                    if *to == u8::MAX {
                        *to = last as u8;
                        bitset_clear_bit(&mut left, u32::from(c));
                    }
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
        let branches = if heap.is_empty() {
            AltBranches::Inline {
                len: count as u8,
                branches: inline,
            }
        } else {
            AltBranches::Heap(heap.into_boxed_slice())
        };
        Some(Box::new(AltTable { by_byte, branches }))
    }

    /// What the matcher's unchecked accesses rest on: `ops` ends with `[.., Op::End, Op::Finish]`,
    /// no other `Op::Finish` appears in `ops`, every operation the matcher can go to from another
    /// is in `0..ops.len() - 1` (the next one, the last being `End`; the one after that where an
    /// empty loop skips; the targets of jumps, calls and repeats), and every group number it
    /// indexes the captures with is at most `num_mem`.
    ///
    /// The numbers of repeats and callouts are checked too, though the matcher indexes with
    /// those as usual.
    pub(super) fn verify(&self) -> bool {
        let Some((Op::Finish, code)) = self.ops.split_last() else {
            return false;
        };
        let len = code.len();
        let inside = |i: usize, addr: i32| target(i, addr, len).is_some();
        let next_in = |i: usize, next: Next| next.target(i, len).is_some();
        let groups = self.num_mem;
        let group = |n: i32| 0 <= n && n <= groups;
        let repeat = |id: i32| usize::try_from(id).is_ok_and(|id| id < self.repeat_range.len());
        let callout = |num: i32| num >= 1 && num as usize <= self.extra.callouts.len();
        groups >= 0
            && matches!(code.last(), Some(Op::End))
            && self.repeat_range.iter().all(|r| r.pcode < len)
            && code.iter().enumerate().all(|(i, op)| match *op {
                Op::Finish => false,
                Op::Str1 { next, .. }
                | Op::Str2 { next, .. }
                | Op::Str { next, .. }
                | Op::CClass { next, .. }
                | Op::CClassNot { next, .. }
                | Op::CClassMix { next, .. }
                | Op::Word { next } => next_in(i, next),
                // and the operation that the loop reads is there
                Op::PushPopLoop { addr } | Op::PushIfPeekNextLoop { addr, .. } => {
                    inside(i, addr) && i + 1 < len
                }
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
                    lower,
                    upper,
                    ref follow,
                }
                | Op::RepeatOneNg {
                    id,
                    addr,
                    lower,
                    upper,
                    ref follow,
                } => {
                    inside(i, addr)
                        && i + 1 < len
                        && repeat(id)
                        && lower <= upper
                        && upper > 0
                        && group(follow.mem_end)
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
