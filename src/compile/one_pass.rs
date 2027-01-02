//! What `exec::one_pass` has to know of a program: `Program::one_pass`.

use core::sync::atomic::{
    AtomicU32, AtomicU8,
    Ordering::{Acquire, Relaxed, Release},
};

use super::fuse::{first_bytes, next_of, only, takes_one, target, OTHER_ROOM};
use super::{CheckPositionType, Literal, Next, Op, OptimizeType, Program, NOT_FIRST_MATCH};
use crate::enc::unicode::words_below_256;
use crate::enc::Encoding;
use crate::parse::{SAVE_KEEP, UPDATE_VAR_KEEP_FROM_STACK_LAST};
use crate::types::*;

/// How `exec::one_pass` can make an attempt: the bits of `Found`, of which the methods are, in one
/// word, as it is handed on in every search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnePass(u32);

impl OnePass {
    fn of(room: u8, mode: u8, most: u8) -> Self {
        Self(
            Found::YES
                | (u32::from(mode) * Found::MODE)
                | (u32::from(room) * Found::ROOM)
                | (u32::from(most) * Found::MOST),
        )
    }

    /// One of `Mode`.
    #[inline(always)]
    pub(crate) fn mode(self) -> u8 {
        (self.0 / Found::MODE % 4) as u8
    }

    /// The same with `Mode::ALL`, which can do what those below it can, and counts all that it goes back to.
    #[inline(always)]
    pub(crate) fn with_all(self) -> Self {
        let other = (Found::MODE * 3) | Found::ALL_GROUPS_SET;
        Self((self.0 & !other) | (u32::from(Mode::ALL) * Found::MODE))
    }

    /// For `ONIG_OPTION_FIND_LONGEST`, how long a match can be, if that is known, or 0:
    /// `Program::most_bytes`.
    #[inline(always)]
    pub(crate) fn most(self) -> u8 {
        (self.0 / Found::MOST) as u8
    }

    /// Whether a match can lack what the optimization looks for, where that looks for it: something
    /// looks at what is before the place where the attempt starts, or can take fewer bytes or more
    /// than the optimization counts with.
    #[inline(always)]
    pub(crate) fn can_lack(self) -> bool {
        self.0 & Found::CAN_LACK != 0
    }

    /// Whether every search forward starts with an attempt where it starts, or at the first place
    /// that the optimization finds, and the first match ends it.
    #[inline(always)]
    pub(crate) fn is_simple(self) -> bool {
        self.0 & Found::SIMPLE != 0
    }

    /// Whether it is so, and the program is an operation that takes one character, and no more.
    #[inline(always)]
    pub(crate) fn is_one_char(self) -> bool {
        self.0 & Found::ONE_CHAR != 0
    }

    /// Whether every search forward starts with what the optimization finds, a match starts no
    /// more than so far before that, and the first match ends it.
    #[inline(always)]
    pub(crate) fn is_near(self) -> bool {
        self.0 & Found::NEAR != 0
    }

    /// Whether what a match ends with is the end, nothing else narrows where one can start, and the
    /// first match ends a search: what the optimization finds, and there is one, is where one starts.
    #[inline(always)]
    pub(crate) fn is_to_end(self) -> bool {
        self.0 & Found::TO_END != 0
    }

    /// Whether there are calls, or a loop over a class or something in brackets, `[^()]|\((..)\)`.
    #[inline(always)]
    pub(crate) fn is_nested(self) -> bool {
        self.0 & Found::NESTED != 0
    }

    /// Whether `Mode::NONE` unconditionally sets every capture group `1..=num_mem` before `Op::End`
    /// without reading any group, so `mem[1..]` need not be cleared before each attempt.
    #[inline(always)]
    pub(crate) fn all_groups_set(self) -> bool {
        self.0 & Found::ALL_GROUPS_SET != 0
    }

    /// If `ops[i..]` is a fused 1-byte positive lookahead
    /// `[Mark { id, save_pos: true }, Str1 { c, next: +1 }, CutToMark { id, restore_pos: true }]`,
    /// returns `Some(c)`.
    #[inline(always)]
    pub(crate) fn fused_lookahead(ops: &[Op], i: usize) -> Option<u8> {
        let [Op::Mark { id, save_pos: true }, Op::Str1 { c, next }, Op::CutToMark {
            id: id2,
            restore_pos: true,
        }, ..] = ops.get(i..)?
        else {
            return None;
        };
        (*id == *id2 && *next == Next::default()).then_some(*c)
    }

    /// If `ops[i..]` is a fused 1-byte ASCII positive lookbehind
    /// `[Mark { id, save_pos: false }, StepBackStart { initial: 1, remaining: 0 }, Str1 { c < 0x80, next: +1 }, CutToMark { id, restore_pos: false }]`,
    /// returns `Some(c)`.
    #[inline(always)]
    pub(crate) fn fused_lookbehind(ops: &[Op], i: usize) -> Option<u8> {
        let [Op::Mark {
            id,
            save_pos: false,
        }, Op::StepBackStart {
            initial: 1,
            remaining: 0,
            ..
        }, Op::Str1 { c, next }, Op::CutToMark {
            id: id2,
            restore_pos: false,
        }, ..] = ops.get(i..)?
        else {
            return None;
        };
        (*id == *id2 && *next == Next::default() && *c < 0x80).then_some(*c)
    }
}

/// What `exec::one_pass` has to know of what it has passed.
#[derive(Debug, Clone, Copy)]
pub struct Mode;

impl Mode {
    /// Nothing: a failure is the end.
    pub(crate) const NONE: u8 = 0;
    /// The other way of a choice, and places and counts to come back to, but nothing from before
    /// the last character. Or there are operations that are left out of `NONE`.
    pub(crate) const SOME: u8 = 1;
    /// All that can be come back to.
    pub(crate) const ALL: u8 = 2;
    /// The same, with what has failed: `Program::known_from`. No program has this one; an attempt
    /// gets to it.
    pub(crate) const KNOWN: u8 = 3;
}

/// What `Program::only_one_pass` says, if it has been asked: it is only worth it for a program that
/// has much to do. That is a hint: any thread finds the same, whether it sees what another found or
/// not.
///
/// Several threads can be at it at the same time, and each can be held up between a load and a
/// store. So each word goes from 0 to one other value, which depends on the program alone, and
/// nothing else is ever stored there: a late store repeats what is there, and takes nothing back.
///
/// * `uses`: `0 -> .. -> WARM`, monotonically raised by searches in short texts that have seen
///   `how == NEW`, or set to `WARM` when a short search backtracks heavily.
/// * `how`: `NEW` -> `NO`, or -> `YES` with all that belongs to it, by a later search or one in a
///   longer text, whether that sees `uses` or not.
/// * `start`: `NEW` -> `LOOKED`, or -> `LOOKED | FIRST` with all that belongs to it, by a thread that
///   has seen or found `how`. Before that it stores the words of `first`, each of which has one value
///   too.
/// * `known`: `NEW` -> `KNOWN_NONE`, or -> `KNOWN_SOME + from`, by a thread that asks `known_from`.
///
/// A thread that does not see a store yet does the same work again, or goes without the light
/// matcher for one more search.
#[derive(Debug, Default)]
pub(crate) struct Found {
    /// Progress toward `WARM` across short searches before `how` is looked for.
    uses: AtomicU8,
    how: AtomicU32,
    /// What is known of `First`.
    start: AtomicU32,
    /// What `Program::known_from` says: `NEW`, `KNOWN_NONE`, or `KNOWN_SOME + from`.
    known: AtomicU32,
    /// The sets of `First`, if `start` has `FIRST`: written before that.
    first: [AtomicSet; 2],
}

type AtomicSet = [AtomicU32; BITSET_REAL_SIZE];

/// What an attempt has to start with: one of the first set, and if that is an ASCII character, then
/// one of the second. Otherwise it fails before it has taken any more, after no more than
/// `MOST_BEFORE` backtracks and with no more entries than that.
#[derive(Clone, Copy)]
pub(crate) struct First<'a> {
    sets: &'a [AtomicSet; 2],
    /// Whether it can go on at the end, before and after the first character.
    at_end: [bool; 2],
    /// Whether it has to be at the start of a line.
    pub(crate) of_line: bool,
}

/// For the first character and the second.
#[cfg(test)]
#[allow(dead_code)]
const MOST_BEFORE: u32 = 2 * MOST_LOOKED_AT;

impl First<'_> {
    #[inline(always)]
    pub(crate) fn set(&self, i: usize) -> BitSet {
        self.sets[i].each_ref().map(|w| w.load(Relaxed))
    }

    #[inline(always)]
    fn has(&self, i: usize, c: Option<&u8>) -> bool {
        match c {
            Some(&c) => self.sets[i][usize::from(c / 32)].load(Relaxed) >> (c % 32) & 1 != 0,
            None => self.at_end[i],
        }
    }

    /// Whether an attempt at the start of `str` can come to anything.
    #[inline(always)]
    pub(crate) fn is_at(&self, str: &[u8]) -> bool {
        let c = str.first();
        self.has(0, c) && (c.is_none_or(|&c| c >= 0x80) || self.has(1, str.get(1)))
    }
}

impl Found {
    /// Nothing has been looked for: of `how` and `start`.
    const NEW: u32 = 0;

    // of `how`
    const NO: u32 = 2;
    const YES: u32 = 4;
    const MODE: u32 = 8;
    const ROOM: u32 = 1 << 8;
    const MOST: u32 = 1 << 16;
    const CAN_LACK: u32 = 1 << 24;
    /// `OnePass::all_groups_set`.
    const ALL_GROUPS_SET: u32 = 1 << 25;
    /// `OnePass::is_simple`.
    const SIMPLE: u32 = 1 << 26;
    /// `OnePass::is_one_char`.
    const ONE_CHAR: u32 = 1 << 27;
    /// `OnePass::is_near`.
    const NEAR: u32 = 1 << 28;
    /// `OnePass::is_to_end`.
    const TO_END: u32 = 1 << 29;
    /// `OnePass::is_nested`.
    const NESTED: u32 = 1 << 30;

    // of `start`
    /// It has been looked whether there is a `First`.
    const LOOKED: u32 = 1;
    /// There is one, and its `at_end` and `of_line`.
    const FIRST: u32 = 2;
    const AT_END: [u32; 2] = [4, 8];
    const LINE: u32 = 16;

    // of `known`
    const KNOWN_NONE: u32 = 1;
    const KNOWN_SOME: u32 = 2;

    // of `uses`
    /// Cumulative short-search work (in ~2-byte units) before `look_for_one_pass` runs.
    const WARM: u8 = 128;
    /// Minimum progress per short search (so texts < 128 bytes analyze on search #3).
    const MIN_STEP: u8 = 43;
}

impl Clone for Found {
    fn clone(&self) -> Self {
        // it finds the same again
        Self::default()
    }
}

/// A first search in no more text than this does without.
pub(crate) const SHORT: usize = 256;

/// The number of operations that are looked at to decide about one: C makes no more backtracks
/// than that for a way that fails at its first character.
const MOST_LOOKED_AT: u32 = 40;

/// For `Program::most_bytes`.
const MOST_TRIED: u64 = 1000;
const MOST_TRIED_OPS: usize = 40;

/// How deep `Repeat`s can be: `exec::one_pass` counts for as many ids.
pub(crate) const MOST_REPEATS: usize = 4;

/// Maximum number of capture groups tracked by `all_groups_set` (4 × 64-bit words).
const MAX_ALL_GROUPS: usize = 256;

/// What a way through the program can start with.
#[derive(Clone, Copy)]
struct Start<'a> {
    /// The bytes that it needs one of, and maybe others.
    set: BitSet,
    /// Whether it can go on at the end.
    at_end: bool,
    /// The operation, if it is one that takes a character, in UTF-8.
    op: Option<&'a Op>,
    /// Whether the way there pushes a group that the stack would restore.
    has_group: bool,
    /// Where the operation is that takes this, if one does.
    at: Option<usize>,
}

impl Start<'_> {
    /// The same with all other bytes, and `c`. Not inlined, as `starts` recurses.
    #[inline(never)]
    fn but_or(mut self, c: Option<u8>) -> Self {
        self.set = self.set.map(|w| !w);
        if let Some(c) = c {
            self.set[usize::from(c / 32)] |= 1 << (c % 32);
        }
        self
    }
}

/// What all ways from a place can start with.
#[derive(Clone, Copy, Default)]
struct Starts {
    set: BitSet,
    at_end: bool,
    has_group: bool,
    is_known: bool,
    /// `Look::room` for them.
    room: u32,
}

impl Starts {
    #[inline(always)]
    fn add(&mut self, x: &Start<'_>) {
        self.add_set(&x.set);
        self.at_end |= x.at_end;
        self.has_group |= x.has_group;
    }

    #[inline(always)]
    fn add_set(&mut self, set: &BitSet) {
        for (all, w) in self.set.iter_mut().zip(set) {
            *all |= w;
        }
    }

    /// `add`, but of a class only the bytes that its characters start with, and not all that are
    /// not ASCII.
    fn add_by_lead_byte(&mut self, x: &Start<'_>) {
        let mb = match x.op {
            Some(Op::CClassMb { mb }) => mb,
            Some(Op::CClassMix { bs, mb, .. }) => {
                self.add_set(bs);
                mb
            }
            _ => return self.add(x),
        };
        for (all, lead) in self.set[4..].iter_mut().zip(mb.lead_bytes()) {
            *all |= lead;
        }
        self.at_end |= x.at_end;
        self.has_group |= x.has_group;
    }

    fn is_any(&self) -> bool {
        self.set == [!0; BITSET_REAL_SIZE]
    }
}

#[allow(clippy::struct_excessive_bools)]
struct Look {
    /// Active `EmptyCheckStart { mem }` ids (`mem < 64`) passed without consuming a byte.
    empty_checks: u64,
    left: u32,
    /// The pushes on the way, and the most there were.
    depth: u32,
    room: u32,
    has_group: bool,
    /// Whether the next byte alone does not decide.
    has_ways: bool,
    /// Whether that is so for a loop.
    is_loop_by_character: bool,
    /// Whether `starts` crossed `Op::CutToMark { restore_pos: false, .. }`.
    crossed_cut: bool,
}

/// First-byte source for a greedy loop in `is_loop_decided`, deferred until after `cannot_fail`.
#[derive(Clone, Copy)]
enum LoopFirst<'a> {
    Body(&'a Op),
    Byte(u8),
    AnyNotNewline,
    Any,
}

/// For `cannot_fail`: how many operations it may look at, and a place that it need not, because
/// that is what is to be shown.
struct Left {
    ops: u32,
    known: Option<usize>,
}

impl Left {
    fn new(known: Option<usize>) -> Self {
        Self {
            ops: MOST_LOOKED_AT,
            known,
        }
    }
}

impl Look {
    #[inline(always)]
    fn new() -> Self {
        Self {
            empty_checks: 0,
            left: MOST_LOOKED_AT,
            depth: 0,
            room: 0,
            has_group: false,
            has_ways: false,
            is_loop_by_character: false,
            crossed_cut: false,
        }
    }

    /// For the operation before the one looked at: resets per-op state.
    #[inline(always)]
    fn start_again(&mut self) {
        *self = Self::new();
    }

    #[inline(always)]
    fn push(&mut self, n: u32) {
        self.depth += n;
        self.room = self.room.max(self.depth);
    }
}

impl Program {
    /// How `exec::one_pass` can make the attempts of a search in `len` bytes, if it can.
    #[inline(always)]
    pub(crate) fn one_pass(&self, len: usize) -> Option<OnePass> {
        let mut found = self.one_pass.how.load(Acquire);
        if found == Found::NEW {
            found = self.look_for_one_pass(len);
        }
        (found & Found::YES != 0).then_some(OnePass(found))
    }

    /// The mode, for the tools.
    #[doc(hidden)]
    pub fn how(&self) -> &'static str {
        match self.analyze() {
            None => "none",
            Some((one, _, _)) => ["NONE", "SOME", "ALL"][usize::from(one.mode())],
        }
    }

    /// Whether `look_for_one_pass` has not yet populated `how`.
    #[inline(always)]
    pub(crate) fn is_one_pass_new(&self) -> bool {
        self.one_pass.how.load(Relaxed) == Found::NEW
    }

    /// Whether `one_pass` has `all_groups_set()`, or has not been analysed yet (so it might).
    #[inline(always)]
    pub(crate) fn might_set_all_groups(&self) -> bool {
        if self.num_mem <= 0 || self.num_mem > MAX_ALL_GROUPS as i32 || self.literal != Literal::No
        {
            return false;
        }
        let how = self.one_pass.how.load(Relaxed);
        how == Found::NEW || how & Found::ALL_GROUPS_SET != 0
    }

    /// Marks the program warm so the next search runs `look_for_one_pass` immediately.
    #[cold]
    #[inline(never)]
    pub(crate) fn warm_up_one_pass(&self) {
        self.one_pass.uses.fetch_max(Found::WARM, Relaxed);
    }

    /// Whether what the optimization finds is where a match starts.
    #[inline(always)]
    pub(crate) fn finds_start(&self) -> bool {
        self.dist_max == 0
            && self.dist_min == 0
            && self.sub_anchor == 0
            && matches!(self.optimize, OptimizeType::StrFast | OptimizeType::Map)
    }

    #[cold]
    #[inline(never)]
    fn look_for_one_pass(&self, len: usize) -> u32 {
        let found = if matches!(
            self.literal,
            Literal::Anywhere | Literal::AtEnd | Literal::AtLastLine
        ) {
            Found::NO
        } else if len <= SHORT && {
            let n = self.one_pass.uses.load(Relaxed);
            if n < Found::WARM {
                let step = (len >> 1)
                    .clamp(usize::from(Found::MIN_STEP), usize::from(Found::WARM - 1))
                    as u8;
                let next = n.saturating_add(step);
                #[cfg(test)]
                tests::hold_up();
                self.one_pass.uses.fetch_max(next, Relaxed);
                next < Found::WARM
            } else {
                false
            }
        } {
            return Found::NEW;
        } else {
            match self.analyze() {
                None => Found::NO,
                Some((one, lack, nested)) => {
                    let lack = u32::from(lack) * Found::CAN_LACK;
                    // these two do not say where, but what the others do not
                    let anchor = self.anchor & !(ANCR_LOOK_BEHIND | ANCR_PREC_READ_NOT);
                    let is_first = self.options & ONIG_OPTION_FIND_LONGEST == 0;
                    let ends_at_first = anchor == 0 && is_first;
                    let is_to_end = matches!(anchor, ANCR_END_BUF | ANCR_SEMI_END_BUF)
                        && is_first
                        && self.finds_start();
                    let is_simple = ends_at_first
                        && (self.optimize == OptimizeType::None || self.finds_start());
                    let is_near = ends_at_first
                        && !is_simple
                        && self.dist_max != INFINITE_LEN
                        && matches!(self.optimize, OptimizeType::StrFast | OptimizeType::Map);
                    let is_one_char =
                        is_simple && matches!(self.code(), [op, Op::End] if takes_one(op));
                    let all_groups_set =
                        one.mode() == Mode::NONE && self.num_mem > 0 && self.all_groups_set();
                    one.0
                        | if is_simple { Found::SIMPLE } else { 0 }
                        | if is_one_char { Found::ONE_CHAR } else { 0 }
                        | if is_near { Found::NEAR } else { 0 }
                        | if is_to_end { Found::TO_END } else { 0 }
                        | if nested { Found::NESTED } else { 0 }
                        | if all_groups_set {
                            Found::ALL_GROUPS_SET
                        } else {
                            0
                        }
                        | lack
                }
            }
        };
        #[cfg(test)]
        tests::hold_up();
        self.one_pass.how.store(found, Release);
        found
    }

    /// `OnePass::can_lack`: whether an operation is counted by the optimization.
    ///
    /// An operation is only listed as counted if it takes nothing, or what the optimization counts
    /// for it. To list one as not counted can only cost time.
    ///
    /// * The optimization takes a condition without an else to be empty. No operation tells that.
    /// * A look-behind can end after the start, in a character or after one that is cut off.
    /// * A back reference and a call are taken to be as long as the group can be, whose length may
    ///   be noted before its case variants are known. These can have fewer bytes or more, and so
    ///   can what a back reference that ignores case takes. In what is called one takes nothing
    ///   while its group has started again and not ended, or more after a call in it. That is seen to
    ///   be needed for the back references only: for the calls it is the safe side.
    #[inline(always)]
    fn is_op_counted(op: &Op) -> bool {
        // without a `_`, so that a new operation has to be put in its place
        match op {
            Op::Str { .. }
            | Op::Str1 { .. }
            | Op::Str2 { .. }
            | Op::CClass { .. }
            | Op::CClassNot { .. }
            | Op::CClassMb { .. }
            | Op::CClassMbNot { .. }
            | Op::CClassMix { .. }
            | Op::CClassMixNot { .. }
            | Op::AnyChar
            | Op::AnyCharMl
            | Op::AnyCharStar { .. }
            | Op::AnyCharMlStar { .. }
            | Op::AnyCharStarPeekNext { .. }
            | Op::AnyCharMlStarPeekNext { .. }
            | Op::Word { .. }
            | Op::WordAscii
            | Op::NoWord
            | Op::NoWordAscii => true,

            Op::End
            | Op::Fail
            | Op::BeginBuf
            | Op::EndBuf
            | Op::BeginLine
            | Op::EndLine
            | Op::SemiEndBuf
            | Op::WordBoundary { .. }
            | Op::NoWordBoundary { .. }
            | Op::WordBegin { .. }
            | Op::WordEnd { .. }
            | Op::TextSegmentBoundary { .. }
            | Op::CheckPosition { .. }
            | Op::BackrefCheck { .. }
            | Op::MemStart { .. }
            | Op::MemStartPush { .. }
            | Op::MemEnd { .. }
            | Op::MemEndPush { .. } => true,

            Op::Jump { .. }
            | Op::Push { .. }
            | Op::PushSet { .. }
            | Op::PushMem { .. }
            | Op::PushStr1 { .. }
            | Op::PushLazy { .. }
            | Op::PushTable { .. }
            | Op::PushLoop { .. }
            | Op::PushPopLoop { .. }
            | Op::PushOrJumpLoop { .. }
            | Op::PushOrJumpExact1 { .. }
            | Op::PushOrJumpMem { .. }
            | Op::PushIfPeekNext { .. }
            | Op::PushIfPeekNextLoop { .. }
            | Op::Pop
            | Op::Mark { .. }
            | Op::CutToMark { .. }
            | Op::PopToMark { .. }
            | Op::Repeat { .. }
            | Op::RepeatOne { .. }
            | Op::RepeatNg { .. }
            | Op::RepeatOneNg { .. }
            | Op::RepeatInc { .. }
            | Op::RepeatIncNg { .. }
            | Op::EmptyCheckStart { .. }
            | Op::EmptyCheckEnd { .. } => true,

            Op::SaveVal { .. } | Op::UpdateVar { .. } => is_keep(op),

            Op::Backref1
            | Op::Backref2
            | Op::BackrefN { .. }
            | Op::BackrefNIc { .. }
            | Op::BackrefMulti { .. }
            | Op::BackrefMultiIc { .. }
            | Op::BackrefWithLevel { .. }
            | Op::BackrefWithLevelIc { .. }
            | Op::StepBackStart { .. }
            | Op::Call { .. }
            | Op::Return
            | Op::MemEndRec { .. }
            | Op::MemEndPushRec { .. } => false,

            // these are not for the light matcher
            Op::Finish
            | Op::BackrefCheckWithLevel { .. }
            | Op::EmptyCheckEndMemst { .. }
            | Op::EmptyCheckEndMemstPush { .. }
            | Op::PushSuper { .. }
            | Op::Move { .. }
            | Op::StepBackNext
            | Op::CalloutContents { .. }
            | Op::CalloutName { .. } => false,
        }
    }

    /// `look_for_first`, noted.
    #[cold]
    #[inline(never)]
    fn note_first(&self) -> u32 {
        let start = Found::LOOKED | self.look_for_first();
        #[cfg(test)]
        tests::hold_up();
        self.one_pass.start.store(start, Release);
        start
    }

    /// Finds what `first_of_attempts` has, and what is to be noted for it.
    fn look_for_first(&self) -> u32 {
        const ANY: BitSet = [!0; BITSET_REAL_SIZE];

        let mut first_non_group = 0usize;
        while matches!(
            self.ops.get(first_non_group),
            Some(Op::MemStart { .. } | Op::MemStartPush { .. })
        ) {
            first_non_group += 1;
        }
        let of_line = matches!(self.ops.get(first_non_group), Some(Op::BeginLine));

        let [mut first, mut second] = [Starts::default(); 2];
        let mut look = Look::new();
        // Fast path: leading groups/anchors directly followed by a single-op `first_bytes` test
        // within `MOST_LOOKED_AT` ops avoids the full recursive `starts` walk.
        let mut at = first_non_group;
        while at < (MOST_LOOKED_AT as usize - 1) {
            match self.ops.get(at) {
                Some(
                    Op::BeginLine
                    | Op::BeginBuf
                    | Op::WordBoundary { .. }
                    | Op::NoWordBoundary { .. }
                    | Op::WordBegin { .. }
                    | Op::WordEnd { .. }
                    | Op::MemStart { .. }
                    | Op::MemStartPush { .. }
                    | Op::Mark { .. },
                ) => at += 1,
                Some(
                    Op::Repeat { id, .. }
                    | Op::RepeatOne { id, .. }
                    | Op::RepeatNg { id, .. }
                    | Op::RepeatOneNg { id, .. },
                ) if usize::try_from(*id)
                    .ok()
                    .and_then(|id| self.repeat_range.get(id))
                    .is_some_and(|r| r.lower > 0) =>
                {
                    at += 1;
                }
                _ => break,
            }
        }
        if at < MOST_LOOKED_AT as usize {
            if let Some((op, set)) = self
                .ops
                .get(at)
                .and_then(|op| first_bytes(op).map(|set| (op, set)))
            {
                let x = Start {
                    set,
                    at_end: false,
                    op: self.char_op(op),
                    has_group: false,
                    at: Some(at),
                };
                first.add_by_lead_byte(&x);
                if !self.after_one(&x, &mut look, &mut |y| second.add_by_lead_byte(y)) {
                    (second.set, second.at_end) = (ANY, true);
                }
                first.is_known = true;
            }
        }
        if !first.is_known {
            // Two-phase collection: resolve O(1) follow-ups (`Str2`/`Str` second byte, single
            // `first_bytes` ops, or `Op::End` -> `second = (ANY, true)`) directly, and defer only
            // follow-up op indices that need a recursive `starts(to)` walk. If any later branch
            // forces `second = (ANY, true)` or `first` is unknown, all deferred walks are skipped.
            let mut tos = [0usize; 16];
            let mut n_tos = 0usize;
            let mut second_is_any = false;
            first.is_known = self.starts(0, &mut Look::new(), &mut |x| {
                first.add_by_lead_byte(x);
                if !second_is_any {
                    match x.at.and_then(|at| self.after_one_step(at)) {
                        None => second_is_any = true,
                        Some(Err(d)) => second.add_set(&only(d)),
                        Some(Ok(to)) => {
                            let op = &self.ops[to];
                            if let Some(set) = first_bytes(op) {
                                second.add_by_lead_byte(&Start {
                                    set,
                                    at_end: false,
                                    op: self.char_op(op),
                                    has_group: false,
                                    at: Some(to),
                                });
                            } else if !tos[..n_tos].contains(&to) {
                                if n_tos < tos.len() {
                                    tos[n_tos] = to;
                                    n_tos += 1;
                                } else if !self.starts(to, &mut look, &mut |y| {
                                    second.add_by_lead_byte(y);
                                    true
                                }) {
                                    second_is_any = true;
                                }
                            }
                        }
                    }
                }
                !(first.is_any() && (second_is_any || second.is_any() && second.at_end))
            });
            if first.is_known {
                if second_is_any {
                    (second.set, second.at_end) = (ANY, true);
                } else {
                    for &to in &tos[..n_tos] {
                        if second.is_any() && second.at_end {
                            break;
                        }
                        if !self.starts(to, &mut look, &mut |y| {
                            second.add_by_lead_byte(y);
                            true
                        }) {
                            (second.set, second.at_end) = (ANY, true);
                            break;
                        }
                    }
                }
            }
        }
        if !first.is_known || first.is_any() && second.is_any() && second.at_end {
            if !of_line {
                return 0;
            }
            for x in [&mut first, &mut second] {
                (x.set, x.at_end) = (ANY, true);
            }
        }
        let mut found = Found::FIRST | if of_line { Found::LINE } else { 0 };
        for (i, x) in [first, second].iter().enumerate() {
            for (to, w) in self.one_pass.first[i].iter().zip(x.set) {
                to.store(w, Relaxed);
            }
            if x.at_end {
                found |= Found::AT_END[i];
            }
        }
        found
    }

    /// Returns the follow-up op index after a single ASCII character at `at`, or `None` if
    /// `after_one` would immediately force `second = (ANY, true)` (or `Some(Err(byte))` for a
    /// 2+-byte literal whose second byte is known directly).
    #[inline]
    fn after_one_step(&self, at: usize) -> Option<Result<usize, u8>> {
        let len = self.ops.len();
        let op = self.ops.get(at)?;
        match op {
            Op::Str2 { d, .. } => return Some(Err(*d)),
            Op::Str { s, .. } => return s.get(1).copied().map(Err),
            _ => {}
        }
        let mut to = match op {
            Op::Str1 { next, .. }
            | Op::CClass { next, .. }
            | Op::CClassNot { next, .. }
            | Op::CClassMix { next, .. }
            | Op::Word { next } => next.target(at, len)?,
            Op::AnyCharStar { .. } | Op::AnyCharMlStar { .. } => at,
            _ => at + 1,
        };
        if let Some(Op::Pop) = self.ops.get(to) {
            to += 1;
        }
        match self.ops.get(to)? {
            Op::End => None,
            Op::PushLoop { addr, .. }
            | Op::PushOrJumpLoop { addr, .. }
            | Op::PushPopLoop { addr }
                if target(to, *addr, len)
                    .is_some_and(|exit| matches!(self.ops.get(exit), Some(Op::End))) =>
            {
                None
            }
            _ => Some(Ok(to)),
        }
    }

    /// Calls `f` with each start of the ways on from `x`, after an ASCII character there. False if
    /// not all of them are known.
    fn after_one<F: FnMut(&Start<'_>)>(&self, x: &Start<'_>, look: &mut Look, f: &mut F) -> bool {
        let to = match x.at.and_then(|at| self.after_one_step(at)) {
            None => return false,
            Some(Err(d)) => {
                f(&Start {
                    set: only(d),
                    at_end: false,
                    op: None,
                    has_group: false,
                    at: None,
                });
                return true;
            }
            Some(Ok(to)) => to,
        };
        if let Some(set) = first_bytes(&self.ops[to]) {
            f(&Start {
                set,
                at_end: false,
                op: self.char_op(&self.ops[to]),
                has_group: false,
                at: Some(to),
            });
            return true;
        }
        self.starts(to, look, &mut |y| {
            f(y);
            true
        })
    }

    /// What the attempts have to start with, if `one_pass` has been asked and it can be told. That
    /// is looked for the first time that it is of use, as many searches never need it.
    #[inline(always)]
    pub(crate) fn first_of_attempts(&self) -> Option<First<'_>> {
        let mut found = self.one_pass.start.load(Acquire);
        if found == Found::NEW {
            if self.one_pass.how.load(Relaxed) == Found::NEW {
                return None;
            }
            found = self.note_first();
        }
        (found & Found::FIRST != 0).then(|| First {
            sets: &self.one_pass.first,
            at_end: Found::AT_END.map(|bit| found & bit != 0),
            of_line: found & Found::LINE != 0,
        })
    }

    /// Whether `first_of_attempts` has been asked before.
    #[inline(always)]
    pub(crate) fn has_looked_for_first(&self) -> bool {
        self.one_pass.start.load(Relaxed) != Found::NEW
    }

    /// `First::of_line`, if `first_of_attempts` has been asked.
    #[inline(always)]
    pub(crate) fn is_of_line(&self) -> bool {
        self.one_pass.start.load(Relaxed) & Found::LINE != 0
    }

    /// Whether at each choice it can be told which way can match, if any does. What C comes back
    /// to after a failure then fails as well, and an attempt can end at the first one, or after
    /// what it was about to try next.
    ///
    /// For a choice between two ways that is so
    /// * if no character can start both, or
    /// * if the first way cannot fail any more after its first operation, up to the end of the
    ///   pattern or of an atomic group, after which it is not come back to.
    pub fn only_one_pass(&self) -> Option<OnePass> {
        self.analyze()
            .filter(|(one, _, _)| one.mode() < Mode::ALL)
            .map(|(one, _, _)| one)
    }

    /// Unified classification into `Mode::NONE`, `Mode::SOME`, or `Mode::ALL`, together with
    /// `can_lack` and `is_nested`.
    ///
    /// One linear pass validates light-matcher support and collects `light_room`, `lack`,
    /// `nested`, and whether any choice/loop op needs `is_decided`. Programs with no choices or
    /// with any `Mode::ALL`-only op skip the reverse `decide_choices` pass entirely, and when a
    /// choice fails `is_decided`, the `Mode::ALL` result is already in hand without a second walk.
    fn analyze(&self) -> Option<(OnePass, bool, bool)> {
        const OTHER_OPTIONS: OnigOptionType = NOT_FIRST_MATCH & !ONIG_OPTION_FIND_LONGEST
            | ONIG_OPTION_NOTBOL
            | ONIG_OPTION_NOTEOL
            | ONIG_OPTION_NOT_BEGIN_STRING
            | ONIG_OPTION_NOT_END_STRING
            | ONIG_OPTION_NOT_BEGIN_POSITION;

        if self.options & OTHER_OPTIONS != 0
            || self.extra.has_callouts()
            || self.repeat_range.len() > MOST_REPEATS
        {
            return None;
        }
        let ops = self.code();
        let len = ops.len();
        let mut light_room = 1u16;
        let mut lack = self.lacks_else;
        let mut nested = false;
        let mut can_one_pass = self.options & ONIG_OPTION_FIND_LONGEST == 0 && self.num_call == 0;
        let mut has_table = false;
        let mut has_keep = false;
        let mut has_loop_by_char = false;
        let mut has_ways_static = false;
        let mut first_choice = len;
        let mut last_choice = 0usize;

        macro_rules! note_choice {
            ($i:expr) => {
                if first_choice == len {
                    first_choice = $i;
                }
                last_choice = $i;
            };
        }

        for (i, op) in ops.iter().enumerate() {
            match op {
                Op::End
                | Op::Fail
                | Op::Str1 { .. }
                | Op::Str2 { .. }
                | Op::Str { .. }
                | Op::CClass { .. }
                | Op::CClassNot { .. }
                | Op::CClassMb { .. }
                | Op::CClassMbNot { .. }
                | Op::CClassMix { .. }
                | Op::CClassMixNot { .. }
                | Op::AnyChar
                | Op::AnyCharMl
                | Op::Word { .. }
                | Op::WordAscii
                | Op::NoWord
                | Op::NoWordAscii
                | Op::BeginBuf
                | Op::EndBuf
                | Op::BeginLine
                | Op::EndLine
                | Op::SemiEndBuf
                | Op::WordBoundary { .. }
                | Op::NoWordBoundary { .. }
                | Op::WordBegin { .. }
                | Op::WordEnd { .. }
                | Op::TextSegmentBoundary { .. }
                | Op::MemStart { .. }
                | Op::MemStartPush { .. }
                | Op::MemEnd { .. }
                | Op::MemEndPush { .. }
                | Op::Jump { .. }
                | Op::Pop => {
                    debug_assert!(Self::is_op_counted(op));
                }
                Op::StepBackStart { remaining: 0, .. } => {
                    debug_assert!(!Self::is_op_counted(op));
                    lack = true;
                }
                Op::CheckPosition {
                    kind: CheckPositionType::SearchStart,
                }
                | Op::BackrefCheck { .. }
                | Op::PopToMark { .. } => {
                    debug_assert!(Self::is_op_counted(op));
                    has_ways_static = true;
                }
                Op::Backref1 | Op::Backref2 | Op::BackrefN { .. } | Op::BackrefNIc { .. } => {
                    debug_assert!(!Self::is_op_counted(op));
                    lack = true;
                }
                Op::Mark { id, .. } => {
                    debug_assert!(Self::is_op_counted(op));
                    let fused = OnePass::fused_lookahead(ops, i).is_some()
                        || OnePass::fused_lookbehind(ops, i).is_some();
                    if !fused && !usize::try_from(*id).is_ok_and(|id| id < MOST_REPEATS) {
                        can_one_pass = false;
                    }
                }
                Op::CutToMark { id, .. } => {
                    debug_assert!(Self::is_op_counted(op));
                    let fused = (i >= 2 && OnePass::fused_lookahead(ops, i - 2).is_some())
                        || (i >= 3 && OnePass::fused_lookbehind(ops, i - 3).is_some());
                    if !fused && !usize::try_from(*id).is_ok_and(|id| id < MOST_REPEATS) {
                        can_one_pass = false;
                    }
                }
                Op::PushLoop { addr, follow } => {
                    debug_assert!(Self::is_op_counted(op));
                    light_room = light_room.max(follow.room);
                    if target(i, *addr, len).is_some_and(|e| matches!(ops.get(e), Some(Op::End))) {
                        has_loop_by_char |= !matches!(ops.get(i + 1), Some(Op::Str1 { .. }));
                    } else {
                        note_choice!(i);
                    }
                }
                Op::PushOrJumpLoop { addr, follow, .. } => {
                    debug_assert!(Self::is_op_counted(op));
                    light_room = light_room.max(follow.room);
                    if !target(i, *addr, len).is_some_and(|e| matches!(ops.get(e), Some(Op::End))) {
                        note_choice!(i);
                    }
                }
                Op::AnyCharStar { follow } | Op::AnyCharMlStar { follow } => {
                    debug_assert!(Self::is_op_counted(op));
                    light_room = light_room.max(follow.room);
                    if matches!(ops.get(i + 1), Some(Op::End)) {
                        has_loop_by_char = true;
                    } else {
                        note_choice!(i);
                    }
                }
                Op::RepeatOne { follow, .. } | Op::RepeatOneNg { follow, .. } => {
                    debug_assert!(Self::is_op_counted(op));
                    light_room = light_room.max(follow.room);
                    note_choice!(i);
                }
                Op::PushSet { first, other, .. } | Op::PushMem { first, other, .. } => {
                    debug_assert!(Self::is_op_counted(op));
                    light_room = light_room.max(first.room);
                    if other.is_some() {
                        light_room = light_room.max(OTHER_ROOM + 1);
                    }
                    note_choice!(i);
                }
                Op::PushLazy { lazy, .. } => {
                    debug_assert!(Self::is_op_counted(op));
                    light_room = light_room.max(lazy.first.room);
                    has_ways_static = true;
                    note_choice!(i);
                }
                Op::Push { .. } | Op::Repeat { .. } => {
                    debug_assert!(Self::is_op_counted(op));
                    has_ways_static = true;
                    note_choice!(i);
                }
                Op::RepeatInc { id } => {
                    debug_assert!(Self::is_op_counted(op));
                    if !(i >= 2
                        && matches!(ops[i - 2], Op::RepeatOne { id: rid, .. } if rid == *id))
                    {
                        has_ways_static = true;
                        note_choice!(i);
                    }
                }
                Op::PushTable { .. } => {
                    debug_assert!(Self::is_op_counted(op));
                    has_table = true;
                    note_choice!(i);
                }
                Op::PushIfPeekNext { .. } => {
                    debug_assert!(Self::is_op_counted(op));
                    nested |= matches!(ops.get(i + 1), Some(Op::PushSet { other: Some(_), .. }));
                    note_choice!(i);
                }
                Op::PushPopLoop { .. }
                | Op::PushStr1 { .. }
                | Op::PushOrJumpExact1 { .. }
                | Op::PushOrJumpMem { .. }
                | Op::PushIfPeekNextLoop { .. } => {
                    debug_assert!(Self::is_op_counted(op));
                    note_choice!(i);
                }
                Op::Call { .. } => {
                    debug_assert!(!Self::is_op_counted(op));
                    nested = true;
                    lack = true;
                    can_one_pass = false;
                }
                Op::Return | Op::MemEndRec { .. } | Op::MemEndPushRec { .. } => {
                    debug_assert!(!Self::is_op_counted(op));
                    lack = true;
                    can_one_pass = false;
                }
                Op::RepeatIncNg { id } => {
                    debug_assert!(Self::is_op_counted(op));
                    if !(i >= 2
                        && matches!(ops[i - 2], Op::RepeatOneNg { id: rid, .. } if rid == *id))
                    {
                        can_one_pass = false;
                    }
                }
                Op::AnyCharStarPeekNext { .. }
                | Op::AnyCharMlStarPeekNext { .. }
                | Op::RepeatNg { .. }
                | Op::EmptyCheckStart { .. }
                | Op::EmptyCheckEnd { .. } => {
                    debug_assert!(Self::is_op_counted(op));
                    can_one_pass = false;
                }
                op if is_keep(op) && self.options & ONIG_OPTION_FIND_LONGEST == 0 => {
                    debug_assert!(Self::is_op_counted(op));
                    has_keep = true;
                }
                _ => return None,
            }
        }

        if can_one_pass {
            if first_choice == len {
                let needs_some = has_ways_static || (has_table && has_loop_by_char);
                if !(needs_some && has_keep) {
                    let mode = if needs_some { Mode::SOME } else { Mode::NONE };
                    return Some((OnePass::of(2, mode, 0), lack, false));
                }
            } else if let Some(one) = self.decide_choices(
                first_choice,
                last_choice,
                has_ways_static,
                has_table,
                has_keep,
                has_loop_by_char,
            ) {
                return Some((one, lack, false));
            }
        }

        let most = if self.options & ONIG_OPTION_FIND_LONGEST != 0 {
            self.most_bytes().unwrap_or(0)
        } else {
            0
        };
        Some((
            OnePass::of(u8::try_from(light_room + 2).ok()?, Mode::ALL, most),
            lack,
            nested,
        ))
    }

    /// Checks whether every choice/loop op in `first_choice..=last_choice` is one-pass decided.
    #[allow(clippy::fn_params_excessive_bools)]
    fn decide_choices(
        &self,
        first_choice: usize,
        last_choice: usize,
        mut has_ways: bool,
        has_table: bool,
        has_keep: bool,
        mut has_loop_by_character: bool,
    ) -> Option<OnePass> {
        let mut room = 0u32;
        let mut look = Look::new();
        let mut last: Option<(usize, Starts)> = None;
        let ops = self.code();
        for i in (first_choice..=last_choice).rev() {
            let op = &ops[i];
            let decided = match *op {
                Op::PushPopLoop { .. } => {
                    let body = ops.get(i + 1);
                    let set = body.and_then(first_bytes);
                    has_loop_by_character |= !matches!(body, Some(Op::Str1 { .. }))
                        && set.is_none_or(|set| set[4..].iter().any(|&w| w != 0));
                    continue;
                }
                Op::PushLoop { addr, .. } | Op::RepeatOne { addr, .. } => {
                    let body = ops.get(i + 1)?;
                    look.start_again();
                    self.is_loop_decided(i, addr, LoopFirst::Body(body), &mut look)
                }
                Op::RepeatOneNg {
                    addr, lower, upper, ..
                } => {
                    look.start_again();
                    self.is_lazy_loop_decided(i, addr, lower, upper, &mut look)
                }
                Op::PushOrJumpLoop { addr, c, .. } => {
                    look.start_again();
                    self.is_loop_decided(i, addr, LoopFirst::Byte(c), &mut look)
                }
                Op::AnyCharStar { .. } => {
                    look.start_again();
                    self.is_loop_decided(i, 1, LoopFirst::AnyNotNewline, &mut look)
                }
                Op::AnyCharMlStar { .. } => {
                    look.start_again();
                    self.is_loop_decided(i, 1, LoopFirst::Any, &mut look)
                }
                Op::PushOrJumpExact1 { addr, c } | Op::PushOrJumpMem { addr, c, .. } => {
                    let exit = target(i, addr, ops.len())?;
                    look.start_again();
                    let first = Start {
                        set: only(c),
                        at_end: false,
                        op: None,
                        has_group: false,
                        at: None,
                    };
                    self.starts(exit, &mut look, &mut |b| are_apart(&first, b))
                }
                Op::PushIfPeekNext { addr, c } | Op::PushIfPeekNextLoop { addr, c, .. } => {
                    target(i, addr, ops.len())?;
                    look.start_again();
                    let first = Start {
                        set: only(c),
                        at_end: false,
                        op: None,
                        has_group: false,
                        at: None,
                    };
                    self.starts(i + 1, &mut look, &mut |b| are_apart(&first, b))
                }
                Op::Push { addr } | Op::PushLazy { addr, .. } => {
                    look.start_again();
                    target(i, addr, ops.len()).is_some_and(|exit| {
                        self.is_choice_decided_if(i + 1, exit, false, &mut look, &mut last)
                    }) || self.is_negative_look(i)
                }
                Op::PushStr1 { addr, next, .. } => {
                    look.start_again();
                    if next
                        .target(i, ops.len())
                        .is_some_and(|to| self.cannot_fail(to, &mut Left::new(None)))
                    {
                        last = None;
                        true
                    } else {
                        target(i, addr, ops.len()).is_some_and(|exit| {
                            self.is_choice_decided_if(i + 1, exit, true, &mut look, &mut last)
                        })
                    }
                }
                Op::PushSet { addr, .. } | Op::PushMem { addr, .. } => {
                    look.start_again();
                    target(i, addr, ops.len()).is_some_and(|exit| {
                        self.is_choice_decided_if(i + 1, exit, true, &mut look, &mut last)
                    })
                }
                Op::PushTable { addr, ref table } => {
                    look.start_again();
                    let branches = &table.branches[..];
                    let sure_str1 = branches.len() >= 2
                        && branches[..branches.len() - 1].iter().all(|b| {
                            b.target(i, ops.len()).is_some_and(|at| {
                                matches!(
                                    ops.get(at + 1),
                                    Some(Op::Str1 { next, .. })
                                        if next
                                            .target(at + 1, ops.len())
                                            .is_some_and(|to| {
                                                self.cannot_fail(to, &mut Left::new(None))
                                            })
                                )
                            })
                        });
                    if sure_str1 {
                        last = None;
                        true
                    } else {
                        target(i, addr, ops.len()).is_some_and(|exit| {
                            self.is_choice_decided_if(i + 1, exit, true, &mut look, &mut last)
                        })
                    }
                }
                Op::Repeat { id, addr } => {
                    let r = usize::try_from(id)
                        .ok()
                        .and_then(|id| self.repeat_range.get(id))?;
                    if r.lower > 0 {
                        continue;
                    }
                    look.start_again();
                    target(i, addr, ops.len()).is_some_and(|exit| {
                        self.is_choice_decided_if(i + 1, exit, false, &mut look, &mut last)
                    })
                }
                Op::RepeatInc { id } => {
                    if i >= 2 && matches!(ops[i - 2], Op::RepeatOne { id: rid, .. } if rid == id) {
                        continue;
                    }
                    let r = usize::try_from(id)
                        .ok()
                        .and_then(|id| self.repeat_range.get(id))?;
                    if r.lower == r.upper {
                        continue;
                    }
                    look.start_again();
                    self.is_choice_decided_if(r.pcode, i + 1, false, &mut look, &mut last)
                }
                _ => continue,
            };
            if !decided {
                return None;
            }
            has_loop_by_character |= look.is_loop_by_character;
            room = room.max(look.room);
            has_ways |= look.has_ways;
        }
        let mode = if has_ways || has_table && has_loop_by_character {
            if has_keep {
                return None;
            }
            Mode::SOME
        } else {
            Mode::NONE
        };
        Some(OnePass::of(u8::try_from(room + 2).ok()?, mode, 0))
    }

    /// Whether a `Mode::NONE` program has `num_mem > 0`, reads no groups, and unconditionally sets
    /// both ends of every group `1..=num_mem` on the straight-line path to `Op::End`.
    fn all_groups_set(&self) -> bool {
        let Ok(num_mem) = usize::try_from(self.num_mem) else {
            return false;
        };
        if num_mem == 0 || num_mem > MAX_ALL_GROUPS {
            return false;
        }
        let ops = self.code();
        let len = ops.len();
        if num_mem <= 64 {
            let want = if num_mem == 64 {
                u64::MAX
            } else {
                (1u64 << num_mem) - 1
            };
            let mut started = 0u64;
            let mut ended = 0u64;
            let mut i = 0;
            for _ in 0..len {
                let Some(op) = ops.get(i) else {
                    return false;
                };
                match *op {
                    Op::End => return started == want && ended == want,
                    Op::MemStart { num } => {
                        if let Some(bit) = usize::try_from(num).ok().and_then(|n| n.checked_sub(1))
                        {
                            if bit < num_mem {
                                started |= 1u64 << bit;
                            }
                        }
                        i += 1;
                    }
                    Op::MemStartPush { num } => {
                        if let Some(bit) = usize::try_from(num).ok().and_then(|n| n.checked_sub(1))
                        {
                            if bit < num_mem {
                                started |= 1u64 << bit;
                                ended &= !(1u64 << bit);
                            }
                        }
                        i += 1;
                    }
                    Op::MemEnd { num, next } | Op::MemEndPush { num, next } => {
                        if let Some(bit) = usize::try_from(num).ok().and_then(|n| n.checked_sub(1))
                        {
                            if bit < num_mem {
                                ended |= 1u64 << bit;
                            }
                        }
                        let Some(to) = next.target(i, len) else {
                            return false;
                        };
                        i = to;
                    }
                    Op::Jump { addr }
                    | Op::PushLoop { addr, .. }
                    | Op::PushPopLoop { addr }
                    | Op::PushOrJumpLoop { addr, .. }
                    | Op::PushIfPeekNextLoop { addr, .. }
                    | Op::RepeatOne { addr, .. } => {
                        let Some(to) = target(i, addr, len) else {
                            return false;
                        };
                        i = to;
                    }
                    Op::AnyCharStar { .. }
                    | Op::AnyCharMlStar { .. }
                    | Op::StepBackStart { remaining: 0, .. }
                    | Op::Mark { .. }
                    | Op::CutToMark { .. } => i += 1,
                    ref op if is_test(op) && !matches!(op, Op::BackrefCheck { .. }) => {
                        let Some(to) = next_of(op).target(i, len) else {
                            return false;
                        };
                        i = to;
                    }
                    _ => return false,
                }
            }
            return false;
        }
        let mut want = [0u64; 4];
        let full_words = num_mem / 64;
        let rem_bits = num_mem % 64;
        for w in &mut want[..full_words] {
            *w = u64::MAX;
        }
        if rem_bits != 0 {
            want[full_words] = (1u64 << rem_bits) - 1;
        }
        let mut started = [0u64; 4];
        let mut ended = [0u64; 4];
        let mut i = 0;
        for _ in 0..len {
            let Some(op) = ops.get(i) else {
                return false;
            };
            match *op {
                Op::End => return started == want && ended == want,
                Op::MemStart { num } => {
                    if let Some(bit) = usize::try_from(num).ok().and_then(|n| n.checked_sub(1)) {
                        if bit < num_mem {
                            started[bit >> 6] |= 1u64 << (bit & 63);
                        }
                    }
                    i += 1;
                }
                Op::MemStartPush { num } => {
                    if let Some(bit) = usize::try_from(num).ok().and_then(|n| n.checked_sub(1)) {
                        if bit < num_mem {
                            started[bit >> 6] |= 1u64 << (bit & 63);
                            ended[bit >> 6] &= !(1u64 << (bit & 63));
                        }
                    }
                    i += 1;
                }
                Op::MemEnd { num, next } | Op::MemEndPush { num, next } => {
                    if let Some(bit) = usize::try_from(num).ok().and_then(|n| n.checked_sub(1)) {
                        if bit < num_mem {
                            ended[bit >> 6] |= 1u64 << (bit & 63);
                        }
                    }
                    let Some(to) = next.target(i, len) else {
                        return false;
                    };
                    i = to;
                }
                Op::Jump { addr }
                | Op::PushLoop { addr, .. }
                | Op::PushPopLoop { addr }
                | Op::PushOrJumpLoop { addr, .. }
                | Op::PushIfPeekNextLoop { addr, .. }
                | Op::RepeatOne { addr, .. }
                | Op::RepeatOneNg { addr, .. } => {
                    let Some(to) = target(i, addr, len) else {
                        return false;
                    };
                    i = to;
                }
                Op::AnyCharStar { .. }
                | Op::AnyCharMlStar { .. }
                | Op::StepBackStart { remaining: 0, .. }
                | Op::Mark { .. }
                | Op::CutToMark { .. } => i += 1,
                ref op if is_test(op) && !matches!(op, Op::BackrefCheck { .. }) => {
                    let Some(to) = next_of(op).target(i, len) else {
                        return false;
                    };
                    i = to;
                }
                _ => return false,
            }
        }
        false
    }

    /// How long a match can be, for a program of a few strings that are alternatives. C pushes no
    /// more entries for one of these than there are operations, and makes no more backtracks in an
    /// attempt than `MOST_TRIED`.
    fn most_bytes(&self) -> Option<u8> {
        let ops = self.code();
        let len = ops.len();
        // for each operation the length from there on, and how many ways there are
        let mut from = [(0usize, 0u64); MOST_TRIED_OPS];
        if len > MOST_TRIED_OPS {
            return None;
        }
        for (i, op) in ops.iter().enumerate().rev() {
            let on = |to: Option<usize>| to.filter(|&to| to > i && to < len).map(|to| from[to]);
            let next = |n: usize, next: Next| {
                let (most, ways) = on(next.target(i, len))?;
                Some((n + most, ways))
            };
            let or = |a: (usize, u64), b: (usize, u64)| (a.0.max(b.0), a.1.saturating_add(b.1));
            from[i] = match *op {
                Op::End => (0, 1),
                Op::Str1 { next: n, .. } => next(1, n)?,
                Op::Str2 { next: n, .. } => next(2, n)?,
                Op::Str { ref s, next: n, .. } => next(s.len(), n)?,
                Op::Jump { addr } => on(target(i, addr, len))?,
                Op::Push { addr }
                | Op::PushLazy { addr, .. }
                | Op::PushSet { addr, .. }
                | Op::PushOrJumpExact1 { addr, .. }
                | Op::PushTable { addr, .. } => or(on(Some(i + 1))?, on(target(i, addr, len))?),
                Op::PushStr1 { addr, next: n, .. } => or(next(1, n)?, on(target(i, addr, len))?),
                _ => return None,
            };
        }
        let (most, ways) = *from.first()?;
        (ways * len as u64 <= MOST_TRIED).then(|| u8::try_from(most).ok())?
    }

    /// Whether what comes of an operation, from `from` on, only depends on the place in the text
    /// (and, when `per_attempt` is true, on capture groups fixed before any choice in `0..from`),
    /// for a program of `Mode::ALL`.
    ///
    /// Returns `Some((from, per_attempt))` when `code[from..]` can be memoized in `Mode::KNOWN`.
    #[inline(always)]
    pub(crate) fn known_from(&self) -> Option<(usize, bool)> {
        let mut found = self.one_pass.known.load(Relaxed);
        if found == Found::NEW {
            found = self.note_known();
        }
        if found >= Found::KNOWN_SOME {
            let v = (found - Found::KNOWN_SOME) as usize;
            Some((v >> 1, v & 1 != 0))
        } else {
            None
        }
    }

    #[cold]
    #[inline(never)]
    fn note_known(&self) -> u32 {
        let found = match self.compute_known_from() {
            Some((from, per_attempt)) => from
                .checked_shl(1)
                .and_then(|v| u32::try_from(v | usize::from(per_attempt)).ok())
                .and_then(|v| v.checked_add(Found::KNOWN_SOME))
                .unwrap_or(Found::KNOWN_NONE),
            None => Found::KNOWN_NONE,
        };
        #[cfg(test)]
        tests::hold_up();
        self.one_pass.known.store(found, Relaxed);
        found
    }

    fn compute_known_from(&self) -> Option<(usize, bool)> {
        if self.options & (ONIG_OPTION_FIND_NOT_EMPTY | ONIG_OPTION_MATCH_WHOLE_STRING) != 0
            || self.extra.has_callouts()
        {
            return None;
        }
        let ops = self.code();
        let len = ops.len();
        // `Mode::KNOWN` runs with `NEST = false`, so subexp calls are excluded.
        let mut straight = true;
        let mut straight_started = 0u64;
        let mut straight_fixed = 0u64;
        let mut mutated_after_straight = 0u64;
        for op in ops {
            match *op {
                Op::Call { .. } | Op::Return | Op::MemEndRec { .. } | Op::MemEndPushRec { .. } => {
                    return None
                }
                Op::MemStart { num } | Op::MemStartPush { num } => {
                    if let Some(bit) = (num as usize).checked_sub(1).filter(|&b| b < 64) {
                        if straight {
                            straight_started |= 1u64 << bit;
                        } else {
                            mutated_after_straight |= 1u64 << bit;
                        }
                    }
                }
                Op::MemEnd { num, next } | Op::MemEndPush { num, next } => {
                    if let Some(bit) = (num as usize).checked_sub(1).filter(|&b| b < 64) {
                        if straight && (straight_started >> bit) & 1 != 0 {
                            straight_fixed |= 1u64 << bit;
                        } else {
                            mutated_after_straight |= 1u64 << bit;
                        }
                    }
                    if next.steps() != 1 {
                        straight = false;
                    }
                }
                Op::Str1 { next, .. }
                | Op::Str2 { next, .. }
                | Op::Str { next, .. }
                | Op::CClass { next, .. }
                | Op::CClassNot { next, .. }
                | Op::CClassMix { next, .. }
                | Op::Word { next, .. }
                    if next.steps() == 1 => {}
                Op::CClassMb { .. }
                | Op::CClassMbNot { .. }
                | Op::CClassMixNot { .. }
                | Op::AnyChar
                | Op::AnyCharMl
                | Op::WordAscii
                | Op::NoWord
                | Op::NoWordAscii
                | Op::BeginBuf
                | Op::EndBuf
                | Op::BeginLine
                | Op::EndLine
                | Op::SemiEndBuf
                | Op::WordBoundary { .. }
                | Op::NoWordBoundary { .. }
                | Op::WordBegin { .. }
                | Op::WordEnd { .. }
                | Op::TextSegmentBoundary { .. }
                | Op::CheckPosition { .. } => {}
                _ => straight = false,
            }
        }
        // Groups set once in straight-line prefix and never modified again are constant per attempt.
        let fixed_groups = straight_fixed & !mutated_after_straight;
        let group_is_fixed = |num: i32| -> bool {
            (num as usize)
                .checked_sub(1)
                .is_some_and(|b| b < 64 && (fixed_groups >> b) & 1 != 0)
        };

        // Find the earliest suffix `from..len` whose ops are all memo-safe.
        let mut from = 0;
        for (i, op) in ops.iter().enumerate() {
            let ok = match op {
                Op::MemStart { .. }
                | Op::Pop
                | Op::Repeat { .. }
                | Op::RepeatNg { .. }
                | Op::RepeatOneNg { .. }
                | Op::RepeatIncNg { .. }
                | Op::Mark { .. }
                | Op::CutToMark { .. }
                | Op::PopToMark { .. }
                | Op::StepBackStart { .. }
                | Op::EmptyCheckStart { .. }
                | Op::EmptyCheckEnd { .. }
                | Op::SaveVal { .. } => false,
                // Unbounded `RepeatOne` (`{lower,}`) is self-contained: it never reads or writes
                // `counts`, jumps directly to `i + 3`, and memoizes `(i, s)` for entry and
                // `(i + 1, s)` for the unbounded post-`lower` tail. Its dead paired `RepeatInc`
                // at `i + 2` is never executed. Bounded `RepeatOne` is excluded because its
                // remaining upper bound depends on iteration count.
                Op::RepeatOne { upper, .. } => *upper == i32::MAX as u32,
                Op::RepeatInc { id } => {
                    i >= 2
                        && matches!(
                            ops[i - 2],
                            Op::RepeatOne {
                                id: rid,
                                upper,
                                ..
                            } if rid == *id && upper == i32::MAX as u32
                        )
                }
                Op::Backref1 => group_is_fixed(1),
                Op::Backref2 => group_is_fixed(2),
                Op::BackrefN { n } | Op::BackrefNIc { n } => group_is_fixed(*n),
                Op::BackrefCheck { ns } => ns.iter().all(|&n| group_is_fixed(n)),
                // Keep straight-line fixed-group captures strictly before `from` so every
                // referenced fixed group is finalized before `Mode::KNOWN` enters `from..len`.
                Op::MemEnd { num, .. } | Op::MemEndPush { num, .. } if group_is_fixed(*num) => {
                    false
                }
                _ => true,
            };
            if !ok {
                from = i + 1;
            }
        }
        // Ensure no op in `from..len` can jump/push to a target `< from`.
        loop {
            if from >= len {
                return None;
            }
            let mut next_from = from;
            for (i, op) in ops.iter().enumerate().skip(from) {
                let target_ok = |to: isize| to >= from as isize;
                let addr_ok = |addr: i32| target_ok(i as isize + addr as isize);
                let step_ok = |next: Next| target_ok(i as isize + next.steps());
                let ok = match op {
                    Op::Jump { addr }
                    | Op::Push { addr }
                    | Op::PushSet { addr, .. }
                    | Op::PushMem { addr, .. }
                    | Op::PushOrJumpExact1 { addr, .. }
                    | Op::PushIfPeekNext { addr, .. }
                    | Op::PushIfPeekNextLoop { addr, .. }
                    | Op::PushLoop { addr, .. }
                    | Op::PushPopLoop { addr }
                    | Op::PushOrJumpLoop { addr, .. }
                    | Op::RepeatOne { addr, .. } => addr_ok(*addr),
                    Op::PushStr1 { addr, next, .. } | Op::PushOrJumpMem { addr, next, .. } => {
                        addr_ok(*addr) && step_ok(*next)
                    }
                    Op::PushLazy { addr, next, lazy } => {
                        addr_ok(*addr) && step_ok(*next) && step_ok(lazy.after)
                    }
                    Op::PushTable { table, .. } => table.branches.iter().all(|&n| step_ok(n)),
                    Op::Str1 { next, .. }
                    | Op::Str2 { next, .. }
                    | Op::Str { next, .. }
                    | Op::CClass { next, .. }
                    | Op::CClassNot { next, .. }
                    | Op::CClassMix { next, .. }
                    | Op::Word { next, .. }
                    | Op::MemEnd { next, .. }
                    | Op::MemEndPush { next, .. } => step_ok(*next),
                    _ => true,
                };
                if !ok {
                    next_from = i + 1;
                }
            }
            if next_from == from {
                break;
            }
            from = next_from;
        }
        // Only worth memoizing if the suffix contains at least one choice/loop.
        let mut has_choice = false;
        let mut per_attempt = false;
        for op in &ops[from..] {
            match op {
                Op::Push { .. }
                | Op::PushSet { .. }
                | Op::PushMem { .. }
                | Op::PushStr1 { .. }
                | Op::PushTable { .. }
                | Op::PushOrJumpExact1 { .. }
                | Op::PushOrJumpMem { .. }
                | Op::PushIfPeekNext { .. }
                | Op::PushIfPeekNextLoop { .. }
                | Op::PushLazy { .. }
                | Op::PushLoop { .. }
                | Op::PushOrJumpLoop { .. }
                | Op::AnyCharStar { .. }
                | Op::AnyCharMlStar { .. }
                | Op::AnyCharStarPeekNext { .. }
                | Op::AnyCharMlStarPeekNext { .. }
                | Op::RepeatOne { .. } => has_choice = true,
                Op::Backref1
                | Op::Backref2
                | Op::BackrefN { .. }
                | Op::BackrefNIc { .. }
                | Op::BackrefCheck { .. } => per_attempt = true,
                _ => {}
            }
        }
        has_choice.then_some((from, per_attempt))
    }

    /// Whether at most one of the ways from `a` and `b` can match, or `a` for sure after its
    /// first operation. `peeks`: whether the first way is only gone into if the next byte is one
    /// that it can start with. If not, then no group that would have to be restored can be on it
    /// before its first character.
    fn is_choice_decided_if(
        &self,
        a: usize,
        b: usize,
        peeks: bool,
        look: &mut Look,
        last: &mut Option<(usize, Starts)>,
    ) -> bool {
        look.push(1);
        let other = match *last {
            Some((at, set)) if at == b => set,
            _ => self.all_starts(b, MOST_LOOKED_AT, 0),
        };
        look.room = look.room.max(other.room);
        let all = self.all_starts(a, MOST_LOOKED_AT, look.depth);
        look.room = look.room.max(all.room);
        // what the ways from the push itself can start with
        let is_known = all.is_known && other.is_known;
        *last = Some((
            a.wrapping_sub(1),
            Starts {
                set: if is_known {
                    core::array::from_fn(|w| all.set[w] | other.set[w])
                } else {
                    [0; BITSET_REAL_SIZE]
                },
                at_end: all.at_end || other.at_end,
                has_group: all.has_group || other.has_group,
                is_known,
                room: all.room.max(other.room),
            },
        ));
        if is_known && (peeks || !all.has_group) {
            let ascii_in_common = (0..4).any(|w| all.set[w] & other.set[w] != 0);
            let high_in_common = (4..BITSET_REAL_SIZE).any(|w| all.set[w] & other.set[w] != 0);
            let in_common = ascii_in_common || high_in_common;
            if !in_common && !(all.at_end && other.at_end) {
                look.has_ways |= !peeks;
                return true;
            }
            if high_in_common
                && !ascii_in_common
                && !(all.at_end && other.at_end)
                && self.enc == Encoding::Utf8
            {
                let mut here = Look::new();
                let mut left = MOST_LOOKED_AT;
                if self.starts(a, &mut here, &mut |x| {
                    let mut there = Look {
                        left,
                        ..Look::new()
                    };
                    let apart = self.starts(b, &mut there, &mut |y| are_apart(x, y));
                    left = there.left;
                    apart
                }) {
                    look.has_ways = true;
                    return true;
                }
            }
        }
        look.has_ways = true;
        // If it does not matter where it ends, this may be a loop back to here.
        let ends = self.cannot_fail(b, &mut Left::new(None));
        let here = ends.then(|| a.wrapping_sub(1));
        self.is_sure_after_one(a, &mut Left::new(here))
    }

    /// What `starts` finds, in one.
    #[inline]
    fn all_starts(&self, at: usize, left: u32, depth: u32) -> Starts {
        if let Some(op) = self.ops.get(at) {
            if matches!(op, Op::End)
                || (matches!(op, Op::CutToMark { .. })
                    && matches!(self.ops.get(at + 1), Some(Op::End)))
            {
                return Starts::default();
            }
            if let Some(set) = first_bytes(op) {
                return Starts {
                    set,
                    at_end: false,
                    has_group: false,
                    is_known: true,
                    room: 0,
                };
            }
        }
        self.all_starts_slow(at, left, depth)
    }

    #[inline(never)]
    fn all_starts_slow(&self, at: usize, left: u32, depth: u32) -> Starts {
        let mut all = Starts::default();
        let mut look = Look {
            left,
            depth,
            ..Look::new()
        };
        all.is_known = self.starts(at, &mut look, &mut |x| {
            all.add(x);
            true
        });
        all.room = look.room;
        all
    }

    /// For a greedy loop at `i` over the characters that `kind` takes, and that goes on at
    /// `i + addr`: whether it can do that only from its last place.
    fn is_loop_decided(&self, i: usize, addr: i32, kind: LoopFirst<'_>, look: &mut Look) -> bool {
        let Some(exit) = target(i, addr, self.ops.len()) else {
            return false;
        };
        let body = match kind {
            LoopFirst::Body(op) => Some(op),
            _ => None,
        };
        look.is_loop_by_character = body.is_none_or(|op| !matches!(op, Op::Str1 { .. }));
        if self.cannot_fail(exit, &mut Left::new(None)) {
            return true;
        }
        // After all the word characters there are, `\\b` is true (`exec::one_pass` looks out for
        // text where it is not).
        if let (Some(Op::Word { .. }), Some((at, Op::WordBoundary { mode: false }))) =
            (body, self.after_groups(exit))
        {
            if self.cannot_fail(at + 1, &mut Left::new(None)) {
                return true;
            }
        }
        let set = match kind {
            LoopFirst::Body(op) => first_bytes(op).unwrap_or([!0; BITSET_REAL_SIZE]),
            LoopFirst::Byte(c) => only(c),
            LoopFirst::AnyNotNewline => {
                let mut set = [!0; BITSET_REAL_SIZE];
                bitset_clear_bit(&mut set, 0x0a);
                set
            }
            LoopFirst::Any => [!0; BITSET_REAL_SIZE],
        };
        let first = Start {
            set,
            at_end: false,
            op: body.and_then(|op| self.char_op(op)),
            has_group: false,
            at: None,
        };
        let mut by_byte = true;
        let is_decided = self.starts(exit, look, &mut |b| {
            by_byte &= !have_byte_in_common(&first, b);
            are_apart(&first, b)
        });
        look.is_loop_by_character &= !by_byte;
        is_decided
    }

    /// For a bounded lazy loop at `i` over a single character (`RepeatOneNg`): whether `lower ==
    /// upper` or no character can start both the body and what follows, so it takes characters
    /// until the body stops without backtracking.
    fn is_lazy_loop_decided(
        &self,
        i: usize,
        addr: i32,
        lower: u32,
        upper: u32,
        look: &mut Look,
    ) -> bool {
        let Some(exit) = target(i, addr, self.ops.len()) else {
            return false;
        };
        if lower == upper {
            return true;
        }
        let Some(body) = self.ops.get(i + 1) else {
            return false;
        };
        let set = first_bytes(body).unwrap_or([!0; BITSET_REAL_SIZE]);
        look.is_loop_by_character = !matches!(body, Op::Str1 { .. });
        let first = Start {
            set,
            at_end: false,
            op: self.char_op(body),
            has_group: false,
            at: None,
        };
        let mut by_byte = true;
        look.crossed_cut = false;
        let is_decided = self.starts(exit, look, &mut |b| {
            by_byte &= !have_byte_in_common(&first, b);
            are_apart(&first, b)
        });
        look.is_loop_by_character &= !by_byte;
        is_decided && !look.crossed_cut
    }

    /// `op` for `Start::op`.
    fn char_op<'a>(&self, op: &'a Op) -> Option<&'a Op> {
        (self.enc == Encoding::Utf8).then_some(op)
    }

    /// The operation that comes after the ends of groups at `at`, and where.
    fn after_groups(&self, mut at: usize) -> Option<(usize, &Op)> {
        for _ in 0..MOST_LOOKED_AT {
            match self.ops.get(at)? {
                Op::MemEnd { next, .. } => at = next.target(at, self.ops.len())?,
                op => return Some((at, op)),
            }
        }
        None
    }

    /// Whether the `Push` at `i` is the start of a negative look ahead or behind of operations
    /// that push nothing, so that the first failure in it goes on after it.
    fn is_negative_look(&self, i: usize) -> bool {
        let rest = &self.ops[i + 1..];
        let body = rest
            .iter()
            .position(|op| matches!(op, Op::PopToMark { .. }))
            .map(|n| &rest[..n]);
        body.is_some_and(|body| {
            body.iter().all(|op| {
                is_test(op)
                    || matches!(
                        op,
                        Op::Mark { .. }
                            | Op::StepBackStart { remaining: 0, .. }
                            | Op::MemStart { .. }
                    )
            })
        })
    }

    /// Whether the program always matches from the place `at` on, or gets to where an atomic
    /// group ends, seen from no more than `left` operations.
    fn cannot_fail(&self, at: usize, left: &mut Left) -> bool {
        if left.known == Some(at) {
            return true;
        }
        let len = self.ops.len();
        let (Some(op), Some(now)) = (self.ops.get(at), left.ops.checked_sub(1)) else {
            return false;
        };
        left.ops = now;
        match *op {
            Op::End | Op::CutToMark { .. } => true,
            Op::MemStart { .. }
            | Op::MemStartPush { .. }
            | Op::AnyCharStar { .. }
            | Op::AnyCharMlStar { .. } => self.cannot_fail(at + 1, left),
            ref op if is_keep(op) => self.cannot_fail(at + 1, left),
            Op::MemEnd { next, .. } | Op::MemEndPush { next, .. } => next
                .target(at, len)
                .is_some_and(|to| self.cannot_fail(to, left)),
            Op::Jump { addr }
            | Op::PushLoop { addr, .. }
            | Op::PushOrJumpLoop { addr, .. }
            | Op::PushPopLoop { addr }
            | Op::RepeatOne { addr, lower: 0, .. }
            | Op::RepeatOneNg { addr, lower: 0, .. } => {
                target(at, addr, len).is_some_and(|to| self.cannot_fail(to, left))
            }
            Op::Push { addr }
            | Op::PushLazy { addr, .. }
            | Op::PushStr1 { addr, .. }
            | Op::PushSet { addr, .. }
            | Op::PushTable { addr, .. } => {
                self.is_sure_after_one(at + 1, left)
                    && target(at, addr, len).is_some_and(|to| self.cannot_fail(to, left))
            }
            _ => false,
        }
    }

    /// Whether at `at` there is one operation that can fail, and then nothing can.
    fn is_sure_after_one(&self, mut at: usize, left: &mut Left) -> bool {
        let len = self.ops.len();
        loop {
            let (Some(op), Some(now)) = (self.ops.get(at), left.ops.checked_sub(1)) else {
                return false;
            };
            left.ops = now;
            let next = match *op {
                // what these do stays if it fails, as in C
                Op::MemEnd { next, .. } => next.target(at, len),
                Op::MemStart { .. } => Some(at + 1),
                Op::Jump { addr } => target(at, addr, len),
                // these take nothing, so that a failure of what follows is as good as theirs
                Op::WordBoundary { .. }
                | Op::NoWordBoundary { .. }
                | Op::WordBegin { .. }
                | Op::WordEnd { .. }
                | Op::TextSegmentBoundary { .. }
                | Op::BeginLine
                | Op::EndLine => Some(at + 1),
                ref op if is_test(op) => {
                    let to = next_of(op).target(at, len);
                    return to.is_some_and(|to| self.cannot_fail(to, left));
                }
                _ => return self.cannot_fail(at, left),
            };
            let Some(next) = next else {
                return false;
            };
            at = next;
        }
    }

    /// Calls `f` with each start of the ways from `at`, while that is true. False if not all of
    /// them are known, or for one that needs no more than there is.
    fn starts<'a, F: FnMut(&Start<'a>) -> bool>(
        &'a self,
        mut at: usize,
        look: &mut Look,
        f: &mut F,
    ) -> bool {
        let len = self.ops.len();
        let (depth_before, had_group, empty_before) =
            (look.depth, look.has_group, look.empty_checks);
        // round for the next on a way, so that only those with a choice recurse
        let newline = |has_group| Start {
            set: only(b'\n'),
            at_end: true,
            op: None,
            has_group,
            at: None,
        };
        let all_ok = loop {
            let (Some(op), Some(now)) = (self.ops.get(at), look.left.checked_sub(1)) else {
                break false;
            };
            look.left = now;
            let depth = look.depth;
            break match *op {
                Op::EndLine | Op::SemiEndBuf => f(&newline(look.has_group)),
                Op::EndBuf => f(&Start {
                    set: BitSet::default(),
                    at_end: true,
                    op: None,
                    has_group: look.has_group,
                    at: None,
                }),
                // tests that take nothing: with them it is no more that can match
                Op::WordBoundary { .. }
                | Op::NoWordBoundary { .. }
                | Op::WordBegin { .. }
                | Op::WordEnd { .. }
                | Op::TextSegmentBoundary { .. }
                | Op::BeginLine
                | Op::BeginBuf
                | Op::BackrefCheck { .. }
                | Op::MemStart { .. } => {
                    at += 1;
                    continue;
                }
                Op::CutToMark {
                    restore_pos: false, ..
                } => {
                    look.crossed_cut = true;
                    at += 1;
                    continue;
                }
                ref op if is_keep(op) => {
                    look.push(1);
                    at += 1;
                    continue;
                }
                Op::EmptyCheckStart { mem } => {
                    look.push(1);
                    if let Ok(m) = u32::try_from(mem) {
                        if m < 64 {
                            look.empty_checks |= 1u64 << m;
                        }
                    }
                    at += 1;
                    continue;
                }
                Op::MemStartPush { .. } | Op::Mark { .. } => {
                    look.push(1);
                    look.has_group |= matches!(op, Op::MemStartPush { .. });
                    at += 1;
                    continue;
                }
                Op::MemEnd { next, .. } => {
                    match next.target(at, len) {
                        Some(to) => at = to,
                        None => break false,
                    }
                    continue;
                }
                Op::MemEndPush { next, .. } => {
                    look.push(1);
                    look.has_group = true;
                    match next.target(at, len) {
                        Some(to) => at = to,
                        None => break false,
                    }
                    continue;
                }
                Op::Jump { addr } => {
                    match target(at, addr, len) {
                        Some(to) => at = to,
                        None => break false,
                    }
                    continue;
                }
                Op::Call { addr } => {
                    look.push(1);
                    at = addr;
                    continue;
                }
                Op::PushOrJumpExact1 { addr, c }
                | Op::PushOrJumpLoop { addr, c, .. }
                | Op::PushOrJumpMem { addr, c, .. } => {
                    look.push(2);
                    let first = Start {
                        set: only(c),
                        at_end: false,
                        op: None,
                        has_group: false,
                        at: None,
                    };
                    if !f(&first) {
                        break false;
                    }
                    look.depth = depth;
                    match target(at, addr, len) {
                        Some(to) => at = to,
                        None => break false,
                    }
                    continue;
                }
                Op::AnyCharStar { .. } => {
                    look.push(1);
                    let mut first = newline(look.has_group).but_or(None);
                    first.at_end = false;
                    first.at = Some(at);
                    if !f(&first) {
                        break false;
                    }
                    at += 1;
                    continue;
                }
                // it fails at a newline, before it has pushed anything, unless that is `c`
                Op::AnyCharStarPeekNext { c } => {
                    let first = newline(look.has_group).but_or(Some(c));
                    f(&first)
                }
                Op::Push { addr }
                | Op::PushLazy { addr, .. }
                | Op::PushSet { addr, .. }
                | Op::PushMem { addr, .. }
                | Op::PushStr1 { addr, .. }
                | Op::PushTable { addr, .. }
                | Op::PushLoop { addr, .. }
                | Op::PushPopLoop { addr }
                | Op::PushIfPeekNext { addr, .. }
                | Op::PushIfPeekNextLoop { addr, .. } => {
                    look.push(1);
                    if !self.starts(at + 1, look, f) {
                        break false;
                    }
                    look.depth = depth;
                    match target(at, addr, len) {
                        Some(to) => at = to,
                        None => break false,
                    }
                    continue;
                }
                Op::EmptyCheckEnd { mem } => {
                    // If `EmptyCheckStart { mem }` was passed without consuming any byte,
                    // `start == s` is guaranteed and the loop-back at `at + 1` is skipped.
                    let is_empty = u32::try_from(mem)
                        .is_ok_and(|m| m < 64 && (look.empty_checks >> m) & 1 != 0);
                    if !is_empty && !self.starts(at + 1, look, f) {
                        break false;
                    }
                    at += 2;
                    continue;
                }
                Op::Repeat { id, addr }
                | Op::RepeatOne { id, addr, .. }
                | Op::RepeatNg { id, addr }
                | Op::RepeatOneNg { id, addr, .. } => {
                    look.push(2);
                    let range = usize::try_from(id)
                        .ok()
                        .and_then(|id| self.repeat_range.get(id));
                    self.starts(at + 1, look, f)
                        && (range.is_some_and(|r| r.lower > 0)
                            || target(at, addr, len).is_some_and(|to| self.starts(to, look, f)))
                }
                // any more may follow a repeat, but no more than these
                Op::RepeatInc { id } | Op::RepeatIncNg { id } => {
                    look.push(2);
                    let range = usize::try_from(id)
                        .ok()
                        .and_then(|id| self.repeat_range.get(id));
                    if !range.is_some_and(|r| self.starts(r.pcode, look, f)) {
                        break false;
                    }
                    at += 1;
                    continue;
                }
                Op::CClassMbNot { .. } | Op::AnyCharMl => f(&Start {
                    set: [!0; BITSET_REAL_SIZE],
                    at_end: false,
                    op: self.char_op(op),
                    has_group: look.has_group,
                    at: Some(at),
                }),
                Op::AnyChar => {
                    let mut first = newline(look.has_group).but_or(None);
                    first.at_end = false;
                    first.at = Some(at);
                    f(&first)
                }
                ref op => first_bytes(op).is_some_and(|set| {
                    f(&Start {
                        set,
                        at_end: false,
                        op: self.char_op(op),
                        has_group: look.has_group,
                        at: Some(at),
                    })
                }),
            };
        };
        (look.depth, look.has_group, look.empty_checks) = (depth_before, had_group, empty_before);
        all_ok
    }
}

/// Whether `op` goes on at `next_of` or fails, and leaves nothing on the stack.
fn is_test(op: &Op) -> bool {
    takes_one(op)
        || matches!(
            op,
            Op::Str2 { .. }
                | Op::Str { .. }
                | Op::AnyChar
                | Op::AnyCharMl
                | Op::WordBoundary { .. }
                | Op::NoWordBoundary { .. }
                | Op::WordBegin { .. }
                | Op::WordEnd { .. }
                | Op::TextSegmentBoundary { .. }
                | Op::BeginBuf
                | Op::EndBuf
                | Op::BeginLine
                | Op::EndLine
                | Op::SemiEndBuf
                | Op::BackrefCheck { .. }
        )
}

/// Whether `op` is one of the two for `\K`.
fn is_keep(op: &Op) -> bool {
    matches!(
        op,
        Op::SaveVal {
            kind: SAVE_KEEP,
            ..
        } | Op::UpdateVar {
            kind: UPDATE_VAR_KEEP_FROM_STACK_LAST,
            ..
        }
    )
}

fn have_byte_in_common(a: &Start<'_>, b: &Start<'_>) -> bool {
    (0..BITSET_REAL_SIZE).any(|w| a.set[w] & b.set[w] != 0)
}

/// Whether nothing can be a start for both.
fn are_apart(a: &Start<'_>, b: &Start<'_>) -> bool {
    if a.at_end && b.at_end {
        return false;
    }
    if !have_byte_in_common(a, b) {
        return true;
    }
    if a.has_group {
        // it would have to be restored after a look at more than the first byte
        return false;
    }
    // Apart in ASCII, and lead bytes in common: then by the characters.
    let ascii = (0..4).any(|w| a.set[w] & b.set[w] != 0);
    match (a.op, b.op) {
        (Some(x), Some(y)) if !ascii => are_apart_above_ascii(x, y),
        _ => false,
    }
}

fn are_apart_above_ascii(a: &Op, b: &Op) -> bool {
    /// More characters than this are not gone through.
    const FEW: u32 = 64;

    if matches!(
        (a, b),
        (Op::Word { .. }, Op::NoWord) | (Op::NoWord, Op::Word { .. })
    ) {
        return true;
    }
    let (Some(x), Some(y)) = (bytes_alone(a), bytes_alone(b)) else {
        return false;
    };
    if (0..4).any(|w| x[w] & y[w] != 0) {
        return false;
    }
    fn ranges(op: &Op) -> Option<&[OnigCodePoint]> {
        let (Op::CClassMix { mb, .. } | Op::CClassMb { mb }) = op else {
            return None;
        };
        let mut n = 0u32;
        for r in mb[1..].as_chunks::<2>().0 {
            n = n.saturating_add((r[1] - r[0]).saturating_add(1));
            if n > FEW {
                return None;
            }
        }
        Some(&mb[1..])
    }
    let (few, other) = match (ranges(a), ranges(b)) {
        (Some(few), _) => (few, b),
        (_, Some(few)) => (few, a),
        _ => return false,
    };
    few.as_chunks::<2>()
        .0
        .iter()
        .all(|r| (r[0]..=r[1]).all(|code| !takes_code(other, code)))
}

/// The bytes from 0x80 on that `op` takes where they are no part of a character, for UTF-8.
fn bytes_alone(op: &Op) -> Option<[u32; 4]> {
    let high = |bs: &BitSet| [bs[4], bs[5], bs[6], bs[7]];
    match op {
        Op::CClassMix { bs, .. } => Some(high(bs)),
        Op::CClassMixNot { bs, .. } => Some(high(bs).map(|w| !w)),
        Op::CClassMb { .. } => Some([0; 4]),
        Op::CClassMbNot { .. } => Some([!0; 4]),
        Op::Word { .. } => Some(words_below_256()),
        Op::NoWord => Some(words_below_256().map(|w| !w)),
        _ => None,
    }
}

/// Whether `op`, one that `bytes_alone` knows, takes a character of more than one byte.
fn takes_code(op: &Op, code: OnigCodePoint) -> bool {
    match op {
        Op::CClassMix { mb, .. } | Op::CClassMb { mb } => mb.contains(code),
        Op::CClassMixNot { mb, .. } | Op::CClassMbNot { mb } => !mb.contains(code),
        Op::Word { .. } => Encoding::Utf8.is_code_word(code),
        Op::NoWord => !Encoding::Utf8.is_code_word(code),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use alloc::boxed::Box;
    use alloc::rc::Rc;

    use super::*;
    use crate::compile::{onig_new, Regex};
    use crate::exec::{onig_search_with_param, MatchParam};
    use crate::syntax::ONIG_SYNTAX_PERL_NG;

    const LONG: usize = SHORT + 1;

    std::thread_local! {
        /// How long the next `hold_up` is, or 0 for never.
        static DELAY: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
        /// What other threads do during the next `hold_up`.
        static MEANWHILE: core::cell::Cell<Option<Box<dyn FnOnce()>>> =
            const { core::cell::Cell::new(None) };
    }

    /// Before each store of what has been found: here a thread can be held up, for up to 30 us, or
    /// until others have done something.
    pub(super) fn hold_up() {
        if let Some(others) = MEANWHILE.take() {
            others();
        }
        let x = DELAY.get();
        if x != 0 {
            DELAY.set(x.wrapping_mul(1_103_515_245).wrapping_add(12345) | 1);
            let start = std::time::Instant::now();
            while start.elapsed().as_nanos() < u128::from((x >> 16) % 30_000) {
                core::hint::spin_loop();
            }
        }
    }

    fn regex(pattern: &str) -> Regex {
        let syntax = &ONIG_SYNTAX_PERL_NG;
        onig_new(pattern.as_bytes(), 0, Encoding::Utf8, syntax, 0).unwrap()
    }

    /// All that threads can have left there but for `uses`, which is only a hint.
    fn found(re: &Regex) -> (u32, u32, u32, [BitSet; 2]) {
        let Found {
            how,
            start,
            known,
            first,
            ..
        } = &re.one_pass;
        let sets = first
            .each_ref()
            .map(|set| set.each_ref().map(|w| w.load(Relaxed)));
        (
            how.load(Relaxed),
            start.load(Relaxed),
            known.load(Relaxed),
            sets,
        )
    }

    /// What a thread does with a program, and how it is held up: at its store until all that
    /// follow have done theirs, or not at all.
    type Step = (fn(&Regex), bool);

    const STEPS: [Step; 8] = [
        (short_search, true),
        (short_search, false),
        (long_search, true),
        (long_search, false),
        (look_for_first, true),
        (look_for_first, false),
        (look_for_known, true),
        (look_for_known, false),
    ];

    fn short_search(re: &Regex) {
        re.one_pass(1);
    }

    fn long_search(re: &Regex) {
        re.one_pass(LONG);
    }

    fn look_for_first(re: &Regex) {
        re.first_of_attempts();
    }

    fn look_for_known(re: &Regex) {
        re.known_from();
    }

    /// A program, what it has to come to, and what it has come to so far.
    struct Watched {
        re: Regex,
        want: (u32, u32, u32, [BitSet; 2]),
        so_far: core::cell::Cell<(u32, u32, u32)>,
    }

    impl Watched {
        /// Each word is as it was, or has gone from nothing to its one value.
        fn check(&self, order: usize) {
            let (how, start, known, _) = found(&self.re);
            let before = self.so_far.replace((how, start, known));
            let is_good =
                |before, now, want| now == want || now == Found::NEW && before == Found::NEW;
            assert!(
                is_good(before.0, how, self.want.0)
                    && is_good(before.1, start, self.want.1)
                    && is_good(before.2, known, self.want.2),
                "{order}: {before:x?}, then {how:x} {start:x} {known:x}"
            );
        }
    }

    /// Does `n` steps, which `order` has the numbers of.
    fn go(x: &Rc<Watched>, order: usize, n: u32) {
        if n == 0 {
            return;
        }
        let (step, is_held_up) = STEPS[order % STEPS.len()];
        let rest = order / STEPS.len();
        if is_held_up {
            let y = Rc::clone(x);
            MEANWHILE.set(Some(Box::new(move || go(&y, rest, n - 1))));
        }
        step(&x.re);
        x.check(order);
        // that has not happened if there was nothing to store
        match MEANWHILE.take() {
            Some(others) => others(),
            None if !is_held_up => go(x, rest, n - 1),
            None => {}
        }
        x.check(order);
    }

    /// Threads that see that nothing is there, and store what they have found only after others
    /// have been there: all orders of a few of them.
    #[test]
    fn a_late_store_takes_nothing_back() {
        // with a `First` and without, of a line, and one without the light matcher
        let patterns = ["\\d+\\w", "[ab]0", "^a", "a*", "(?i:k)|.", "abc"];
        let (patterns, n) = if cfg!(miri) {
            (&patterns[..1], 2)
        } else {
            (&patterns[..], 4)
        };
        for pattern in patterns {
            let done = regex(pattern);
            done.one_pass(LONG);
            done.first_of_attempts();
            done.known_from();
            let want = found(&done);
            assert!(want.0 != Found::NEW && want.1 != Found::NEW && want.2 != Found::NEW);
            for order in 0..STEPS.len().pow(n) {
                let x = Rc::new(Watched {
                    re: regex(pattern),
                    want,
                    so_far: core::cell::Cell::default(),
                });
                go(&x, order, n);
                x.re.one_pass(LONG);
                x.re.first_of_attempts();
                x.re.known_from();
                assert_eq!(found(&x.re), want, "{pattern} {order}");
            }
        }
    }

    /// Who sees that it has been looked for `First` sees all of its sets.
    ///
    /// Only Miri shows a store or a load of `start` with too weak an order, and only if nothing else
    /// orders the threads: `-Zmiri-address-reuse-cross-thread-rate=0`.
    #[test]
    fn readers_get_whole_sets() {
        for pattern in ["\\d+\\w", "[ab]0"] {
            let done = regex(pattern);
            done.one_pass(LONG);
            let want = done.first_of_attempts().map(|f| [f.set(0), f.set(1)]);
            assert!(want.is_some());
            for _ in 0..if cfg!(miri) { 20 } else { 200 } {
                let re = regex(pattern);
                std::thread::scope(|scope| {
                    for _ in 0..2 {
                        scope.spawn(|| {
                            while !re.has_looked_for_first() {
                                std::thread::yield_now();
                            }
                            let got = re.first_of_attempts().map(|f| [f.set(0), f.set(1)]);
                            assert_eq!(got, want, "{pattern}");
                        });
                    }
                    scope.spawn(|| {
                        re.one_pass(LONG);
                        re.first_of_attempts();
                    });
                });
            }
        }
    }

    /// Without the mode for it an attempt would be left to the other matcher at a condition that
    /// stands alone, `(?(1))`. That finds the same, so that only the mode shows it.
    #[test]
    fn a_condition_alone_needs_its_mode() {
        for pattern in ["(a)(?(1))b", "(?(1))b(a)"] {
            let re = regex(pattern);
            assert!(re
                .ops
                .iter()
                .any(|op| matches!(op, Op::BackrefCheck { .. })));
            assert_eq!(re.how(), "SOME", "{pattern}");
        }
    }

    #[test]
    fn fused_lookarounds_stay_in_mode_none() {
        for pattern in [
            r"(?<= )\w+(?= )",
            r"(?<= )(\w+)(?= )",
            r"(?=a)a",
            r"(?<=a)b",
            r"(?<=a)(?<=a)(?<=a)(?<=a)(?<=a)b",
            r"\w+(?= \d+)",
            r"(?<=the )\w+",
            r"foo\Kbar",
            r"[a-z]+\K[0-9]+",
            r"(?:\Ka|b)",
            r"[a-z]{1,5}?9",
            r"a{3}?b",
            r"(\w)\1",
            r"(?i)(\w)\1",
        ] {
            let re = regex(pattern);
            assert_eq!(re.how(), "NONE", "{pattern}");
        }
        // `\K` with backtracking choices or overlapping lazy repeats stay in `Mode::ALL`.
        for pattern in [r"(?:\Kaa|ab)", r"\w+\K\d+", r"\w{2,8}?9", r".{1,20}?needle"] {
            let re = regex(pattern);
            assert_eq!(re.how(), "ALL", "{pattern}");
        }
    }

    #[test]
    fn all_groups_set_flag_is_exact() {
        for pattern in [
            r"([a-z])([0-9])",
            r"(\w+)-(\d+)-(\w+)",
            r"(?<= )(\w+)(?= )",
            r"^(\d{4})-(\d{2})-(\d{2})$",
        ] {
            let re = regex(pattern);
            let way = re.one_pass(LONG).expect(pattern);
            assert_eq!(way.mode(), Mode::NONE, "{pattern}");
            assert!(way.all_groups_set(), "{pattern}");
        }
        for pattern in [r"\w+", r"(a)(b)?", r"(a)|(b)", r"(a)\1", r"(a)?(?(1)b|c)"] {
            let re = regex(pattern);
            if let Some(way) = re.one_pass(LONG) {
                assert!(!way.all_groups_set(), "{pattern}");
            }
        }
        // Boundary checks across word boundaries (64, 65, 160, 256) and > 256 fallback.
        for n in [1, 63, 64, 65, 128, 160, 255, 256] {
            let pat = alloc::format!("{}a{}", "(".repeat(n), ")".repeat(n));
            let re = regex(&pat);
            let way = re.one_pass(LONG).expect("nested pattern");
            assert_eq!(way.mode(), Mode::NONE, "n={n}");
            assert!(way.all_groups_set(), "n={n}");
        }
        let pat257 = alloc::format!("{}a{}", "(".repeat(257), ")".repeat(257));
        let re257 = regex(&pat257);
        let way257 = re257.one_pass(LONG).expect("257 groups");
        assert_eq!(way257.mode(), Mode::NONE);
        assert!(!way257.all_groups_set());
    }

    /// After several threads have been at a new one, a program that is for the light matcher has it.
    #[test]
    fn threads_leave_the_light_matcher_on() {
        let short = "- ".repeat(20);
        let long = "- ".repeat(200) + "1a";
        for threads in [2, 4, 8] {
            for round in 0..if cfg!(miri) { 4 } else { 1000 } {
                // the optimization has nothing for it, so that a long text needs its `First`
                let re = regex("\\d+\\w");
                let waiting = AtomicU32::new(threads as u32);
                std::thread::scope(|scope| {
                    for thread in 0..threads {
                        let texts = [&short, &long, &long];
                        let (re, waiting) = (&re, &waiting);
                        scope.spawn(move || {
                            let mut mp = MatchParam::new();
                            DELAY.set(
                                ((round * 8 + thread + 1) as u32).wrapping_mul(2_654_435_761) | 1,
                            );
                            // all at once, which a `Barrier` does not do
                            waiting.fetch_sub(1, Release);
                            let mut spins = 0;
                            while waiting.load(Acquire) != 0 {
                                spins += 1;
                                if spins < 10_000 {
                                    core::hint::spin_loop();
                                } else {
                                    // there may be fewer processors than threads
                                    std::thread::yield_now();
                                }
                            }
                            for i in 0..3 {
                                let text = texts[(i + round + thread) % 3].as_bytes();
                                let end = text.len();
                                onig_search_with_param(re, text, 0, end, None, 0, &mut mp).unwrap();
                            }
                        });
                    }
                });
                let (how, start, _, _) = found(&re);
                assert!(how & Found::YES != 0, "{threads} {round} {how:x}");
                assert!(start == Found::NEW || start & Found::FIRST != 0);
                assert!(re.one_pass(1).is_some() && re.first_of_attempts().is_some());
            }
        }
    }

    /// Unbounded `Op::RepeatOne` (`{lower,}`, `upper == i32::MAX`) and its dead paired
    /// `Op::RepeatInc` are admitted into `known_from()`, while bounded `Op::RepeatOne` is
    /// excluded. Fixed straight-line prefix groups stay strictly before `from`.
    #[test]
    fn known_from_admits_unbounded_repeat_one_and_fixes_prefix_groups() {
        // `QUANTIFIER_EXPAND_LIMIT_SIZE == 10`, so single-op `[ae]{11,}` emits `Op::RepeatOne`
        // with `upper == i32::MAX`.
        for pat in [
            "(?:[ae]{11,})+z",
            "(?:c+)+z|c+(?:aaaaaaaaaaa(?:x|)|)[ae]{11,}b",
        ] {
            let re = regex(pat);
            let repeat_idx = re
                .ops
                .iter()
                .position(|op| {
                    matches!(
                        op,
                        Op::RepeatOne { upper, .. } if *upper == i32::MAX as u32
                    )
                })
                .unwrap_or_else(|| panic!("expected unbounded RepeatOne in {pat}: {:?}", re.ops));
            let (from, per_attempt) = re
                .known_from()
                .unwrap_or_else(|| panic!("expected known_from() for {pat}"));
            assert!(!per_attempt, "{pat}");
            assert!(
                from <= repeat_idx,
                "{pat}: known.from={from} skipped RepeatOne at {repeat_idx}"
            );
        }

        // Bounded RepeatOne (`{11,20}`) is count-dependent and must remain outside `known_from`.
        let bounded = regex("(?:[ae]{11,20})+z");
        assert!(bounded
            .ops
            .iter()
            .any(|op| matches!(op, Op::RepeatOne { upper: 20, .. })));
        assert_eq!(bounded.known_from(), None);

        // Straight-line fixed prefix groups must finish strictly before `known.from`.
        let backref = regex(r"(a)(?:\1|\1\1)+[bc]");
        let mem_end_idx = backref
            .ops
            .iter()
            .position(|op| {
                matches!(
                    op,
                    Op::MemEnd { num: 1, .. } | Op::MemEndPush { num: 1, .. }
                )
            })
            .expect("expected MemEnd for group 1");
        let (from, per_attempt) = backref
            .known_from()
            .expect("expected per_attempt known_from");
        assert!(per_attempt);
        assert!(
            from > mem_end_idx,
            "known.from={from} must be strictly after group 1 MemEnd at {mem_end_idx}"
        );
    }

    #[test]
    fn two_phase_look_for_first_matches_starts_and_after_one() {
        const ANY: BitSet = [!0; BITSET_REAL_SIZE];
        for pat in [
            r"(?>a+|b*+|(?:cd)++)*e",
            r"(a|b?)*c",
            r"(a)?(?(1)b)x",
            r"(?:xa*?){1,3}$",
            r"((\w)(\w))+",
            r"(?<=ab)x(?!y)",
            r"a?b?c?",
            r"^(?:a1|b2|c3|d4|e5|f6|g7|h8|i9|j0|k1|l2|m3|n4|o5|p6|q7|r8|s9|t0)z",
            r"^(?:a(?:x|y)|b(?:x|y)|c(?:x|y)|d(?:x|y)|e(?:x|y)|f(?:x|y)|g(?:x|y)|h(?:x|y)|i(?:x|y)|j(?:x|y)|k(?:x|y)|l(?:x|y)|m(?:x|y)|n(?:x|y)|o(?:x|y)|p(?:x|y)|q(?:x|y)|r(?:x|y))z",
            r"\A(?:a|b)\z",
        ] {
            let re = regex(pat);
            // Reference single-phase calculation via `starts(0)` + `after_one`.
            let [mut ref_first, mut ref_second] = [Starts::default(); 2];
            let mut look = Look::new();
            ref_first.is_known = re.starts(0, &mut Look::new(), &mut |x| {
                ref_first.add_by_lead_byte(x);
                if !(ref_second.is_any() && ref_second.at_end)
                    && !re.after_one(x, &mut look, &mut |y| ref_second.add_by_lead_byte(y))
                {
                    (ref_second.set, ref_second.at_end) = (ANY, true);
                }
                !(ref_first.is_any() && ref_second.is_any() && ref_second.at_end)
            });
            re.one_pass(LONG);
            let got = re.first_of_attempts();
            if !ref_first.is_known || ref_first.is_any() && ref_second.is_any() && ref_second.at_end
            {
                if !got.as_ref().is_some_and(|f| f.of_line) {
                    assert!(got.is_none(), "{pat}");
                }
            } else {
                let got = got.unwrap_or_else(|| panic!("expected First for {pat}"));
                assert_eq!(got.set(0), ref_first.set, "{pat} first set");
                assert_eq!(got.at_end[0], ref_first.at_end, "{pat} first at_end");
                // Second set from two-phase may be tighter or equal (never missing any valid byte).
                for (w, (&r, g)) in ref_second.set.iter().zip(got.set(1)).enumerate() {
                    assert_eq!(r & !g, 0, "{pat} second word {w}");
                }
            }
        }
    }
}
