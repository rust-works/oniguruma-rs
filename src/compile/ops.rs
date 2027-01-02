//! The byte code of `regint.h`: `Operation` as an enum.
//!
//! Jump targets are relative to the index of the operation that holds them, as in C
//! (`p += addr`), except [`Op::Call`] and [`RepeatRange::pcode`], which are indices into
//! `Regex::ops`.

use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::bytes::Bytes;
use crate::enc::Ranges;
use crate::types::*;

/// `enum OptimizeType`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OptimizeType {
    #[default]
    None = 0,
    /// Slow search.
    Str = 1,
    /// Sunday quick search / BMH.
    StrFast = 2,
    StrFastStepForward = 3,
    /// Char map.
    Map = 4,
}

/// `enum StackPopLevel`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum StackPopLevel {
    #[default]
    Free = 0,
    MemStart = 1,
    All = 2,
}

/// `enum CheckPositionType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckPositionType {
    SearchStart = 0,
    CurrentRightRange = 1,
}

/// `enum TextSegmentBoundaryType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextSegmentBoundaryType {
    ExtendedGraphemeCluster = 0,
    Word = 1,
}

/// `RepeatRange`. `upper` is `0x7fffffff` when unbounded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RepeatRange {
    pub lower: i32,
    pub upper: i32,
    /// Index of the repeated body.
    pub pcode: usize,
}

/// Where the matcher goes after an operation that succeeds, in bytes from it: `Program::specialize`
/// makes it go straight to the target of the jump that follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Next(pub(crate) i32);

impl Next {
    /// The size of an operation.
    pub(crate) const STEP: i32 = core::mem::size_of::<Op>() as i32;

    /// `n` operations on.
    pub(crate) fn by(n: i32) -> Option<Self> {
        n.checked_mul(Self::STEP).map(Next)
    }

    /// By how many operations.
    #[inline]
    pub(crate) fn steps(self) -> isize {
        // It is always a multiple. A shift is less work, but on 32 bits the size is no power of two.
        const IS_SHIFT: bool = Next::STEP.count_ones() == 1;
        if IS_SHIFT {
            (self.0 >> Self::STEP.trailing_zeros()) as isize
        } else {
            (self.0 / Self::STEP) as isize
        }
    }
}

impl Default for Next {
    fn default() -> Self {
        Self(Self::STEP)
    }
}

/// What some place in the program can go on with: the next bytes without which all the ways from
/// there fail before they take anything, and what C does in failing. `Default` knows nothing,
/// and lets all pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Follow {
    /// The bytes that it can succeed on.
    pub(crate) set: BitSet,
    /// Whether it can at the end.
    pub(crate) at_end: bool,
    /// The number from 1 on in `Program::seconds` of the bytes with which it can go on after the
    /// first character, or 0 if that is not known. It fails there as it does before it.
    pub(crate) then: u16,
    /// A group whose end is set before it fails, or 0.
    pub(crate) mem_end: i32,
    /// How many failures it takes.
    pub(crate) fails: u16,
    /// How many entries it pushes, at the most, all of which come off again.
    pub(crate) room: u16,
}

impl Default for Follow {
    fn default() -> Self {
        Self {
            set: [!0; BITSET_REAL_SIZE],
            at_end: true,
            then: 0,
            mem_end: 0,
            fails: 1,
            room: 0,
        }
    }
}

/// Up to 12 alternation branches kept inline inside [`AltTable`], avoiding a second heap
/// allocation for typical alternations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AltBranches {
    Inline { len: u8, branches: [Next; 12] },
    Heap(Box<[Next]>),
}

impl core::ops::Deref for AltBranches {
    type Target = [Next];

    #[inline]
    fn deref(&self) -> &[Next] {
        match self {
            Self::Inline { len, branches } => &branches[..usize::from(*len)],
            Self::Heap(v) => v,
        }
    }
}

impl From<Vec<Next>> for AltBranches {
    fn from(v: Vec<Next>) -> Self {
        if v.len() <= 12 {
            let mut branches = [Next(0); 12];
            branches[..v.len()].copy_from_slice(&v);
            Self::Inline {
                len: v.len() as u8,
                branches,
            }
        } else {
            Self::Heap(v.into_boxed_slice())
        }
    }
}

/// An alternation of which most branches can be ruled out by the next byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AltTable {
    /// The first branch that can match, by the next byte.
    pub(crate) by_byte: [u8; CHAR_MAP_SIZE],
    /// The branches: each but the last one is the `Push` before it.
    pub(crate) branches: AltBranches,
}

/// A repeat, and how many times it has come at the most.
pub(crate) type Repeated = (i32, i32);

/// What is known of the two ways of an `Op::PushLazy`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lazy {
    /// Of the way that goes on. `fails` and `room` are the most there can be.
    pub(crate) first: Follow,
    /// Whether `first` is just what C does, so that the general matcher can go by it.
    pub(crate) is_exact: bool,
    /// The bytes that the character can start with.
    pub(crate) takes: BitSet,
    /// Those of the first characters after which it is not just the same again: what is not ASCII,
    /// what `first` can start with, and what is not taken.
    pub(crate) stop: BitSet,
    /// Where it goes on after the character, from the `PushLazy`: 0 for a loop.
    pub(crate) after: Next,
    /// A group whose start is set by the way that goes on, or 0,
    pub(crate) mem_start: i32,
    /// but only if this repeat has come fewer times than this, less one.
    pub(crate) if_below: Option<Repeated>,
}

impl Lazy {
    /// `first`, but without this push, is known of the way that goes on.
    pub(super) fn set_first(&mut self, first: Follow) {
        self.first = Follow {
            room: first.room + 1,
            ..first
        };
        self.stop = first.set;
        for (stop, takes) in self.stop.iter_mut().zip(self.takes) {
            *stop |= !takes;
        }
        self.stop[4..].fill(!0);
    }
}

/// `Operation`. The names are those of `enum OpCode` without `OP_`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// The matcher's bottom-of-stack entry (`FinishCode`); the compiler never emits it.
    Finish,
    End,
    /// Every `OP_STR_*`: `n` characters of `mb_len` bytes each; `s` has `mb_len * n` bytes.
    /// The C opcode is chosen from `(mb_len, n)`; all of them compare the bytes of `s`.
    Str {
        mb_len: u32,
        n: u32,
        s: Bytes,
        next: Next,
    },
    /// The `Str` of one byte, and that of two, apart so that the matcher need not look at
    /// the length, and so that they are held in the operation. `mb_len` is as in `Str`.
    Str1 {
        c: u8,
        next: Next,
    },
    Str2 {
        c: u8,
        d: u8,
        mb_len: u8,
        next: Next,
    },
    CClass {
        bs: BitSet,
        next: Next,
    },
    /// A `Push` whose next operation takes one character and whose next but one jumps back
    /// to it: the greedy loop of `x*`, which `Regex::specialize` makes so that the matcher
    /// goes round without dispatching. The two operations stay where they are.
    PushLoop {
        addr: i32,
        follow: Follow,
    },
    /// The same with a `Pop` before the jump, the loop of `x*+`.
    PushPopLoop {
        addr: i32,
    },
    /// A `PushOrJumpExact1` whose next operation is the `Str1` of the same byte and whose next
    /// but one jumps back to it: the greedy loop of `x+` or `x*` for one byte. Made and used as
    /// `PushLoop`.
    PushOrJumpLoop {
        addr: i32,
        c: u8,
        follow: Follow,
    },
    /// A `Push` with what is known of what comes after it, the `ALT` included. This and the
    /// three below are made by `Regex::specialize` as well, and leave the other operations
    /// where they are.
    ///
    /// `other`: the byte without which the `ALT` fails, once, and leaves nothing.
    PushSet {
        addr: i32,
        first: Follow,
        other: Option<u8>,
    },
    /// The same with the `MemStartPush` after it.
    PushMem {
        addr: i32,
        num: i32,
        first: Follow,
        other: Option<u8>,
    },
    /// `PushOrJumpExact1`, the `MemStartPush` after it, and the `Str1` of the byte, if that is
    /// next.
    PushOrJumpMem {
        addr: i32,
        num: i32,
        c: u8,
        takes: bool,
        next: Next,
    },
    /// A `Push` with the `Str1` after it.
    PushStr1 {
        addr: i32,
        c: u8,
        next: Next,
    },
    /// A `Push` whose `ALT` is an operation that takes one character, for `x*?`, `x+?` and `x??`.
    /// `next` is where the way before it goes on.
    PushLazy {
        addr: i32,
        next: Next,
        lazy: Box<Lazy>,
    },
    /// The first `Push` of an alternation.
    PushTable {
        addr: i32,
        table: Box<AltTable>,
    },
    CClassNot {
        bs: BitSet,
        next: Next,
    },
    /// `mb` is `[n, from1, to1, ..]`.
    CClassMb {
        mb: Ranges,
    },
    CClassMbNot {
        mb: Ranges,
    },
    CClassMix {
        bs: BitSet,
        mb: Ranges,
        next: Next,
    },
    CClassMixNot {
        bs: BitSet,
        mb: Ranges,
    },
    AnyChar,
    AnyCharMl,
    AnyCharStar {
        follow: Follow,
    },
    AnyCharMlStar {
        follow: Follow,
    },
    AnyCharStarPeekNext {
        c: u8,
    },
    AnyCharMlStarPeekNext {
        c: u8,
    },
    Word {
        next: Next,
    },
    WordAscii,
    NoWord,
    NoWordAscii,
    /// `mode` is the ASCII mode, as in the three below.
    WordBoundary {
        mode: bool,
    },
    NoWordBoundary {
        mode: bool,
    },
    WordBegin {
        mode: bool,
    },
    WordEnd {
        mode: bool,
    },
    TextSegmentBoundary {
        kind: TextSegmentBoundaryType,
        not: bool,
    },
    BeginBuf,
    EndBuf,
    BeginLine,
    EndLine,
    SemiEndBuf,
    CheckPosition {
        kind: CheckPositionType,
    },
    Backref1,
    Backref2,
    BackrefN {
        n: i32,
    },
    BackrefNIc {
        n: i32,
    },
    /// The group numbers are in the order they are tried (the last defined first).
    BackrefMulti {
        ns: Box<[i32]>,
    },
    BackrefMultiIc {
        ns: Box<[i32]>,
    },
    BackrefWithLevel {
        ns: Box<[i32]>,
        level: i32,
    },
    BackrefWithLevelIc {
        ns: Box<[i32]>,
        level: i32,
    },
    BackrefCheck {
        ns: Box<[i32]>,
    },
    BackrefCheckWithLevel {
        ns: Box<[i32]>,
        level: i32,
    },
    MemStart {
        num: i32,
    },
    MemStartPush {
        num: i32,
    },
    MemEndPush {
        num: i32,
        next: Next,
    },
    MemEndPushRec {
        num: i32,
    },
    MemEnd {
        num: i32,
        next: Next,
    },
    MemEndRec {
        num: i32,
    },
    Fail,
    Jump {
        addr: i32,
    },
    Push {
        addr: i32,
    },
    PushSuper {
        addr: i32,
    },
    Pop,
    PopToMark {
        id: i32,
    },
    PushOrJumpExact1 {
        addr: i32,
        c: u8,
    },
    PushIfPeekNext {
        addr: i32,
        c: u8,
    },
    /// A `PushIfPeekNext` whose next operation takes one character and whose next but one jumps
    /// back to it: a greedy loop peeking the first byte of what follows. `disjoint` is true when
    /// the body cannot start with `c`. Made and used as `PushLoop`.
    PushIfPeekNextLoop {
        addr: i32,
        c: u8,
        disjoint: bool,
    },
    Repeat {
        id: i32,
        addr: i32,
    },
    /// `Repeat` of an operation that takes one character, the `RepeatInc` after it, and
    /// leaving the loop. `lower` and `upper` are those of the `RepeatRange`.
    RepeatOne {
        id: i32,
        addr: i32,
        lower: u32,
        upper: u32,
        follow: Follow,
    },
    RepeatNg {
        id: i32,
        addr: i32,
    },
    /// `RepeatNg` of an operation that takes one character, the `RepeatIncNg` after it, and
    /// leaving the loop. `lower` and `upper` are those of the `RepeatRange`.
    RepeatOneNg {
        id: i32,
        addr: i32,
        lower: u32,
        upper: u32,
        follow: Follow,
    },
    RepeatInc {
        id: i32,
    },
    RepeatIncNg {
        id: i32,
    },
    EmptyCheckStart {
        mem: i32,
    },
    EmptyCheckEnd {
        mem: i32,
    },
    EmptyCheckEndMemst {
        mem: i32,
        empty_status_mem: MemStatusType,
    },
    EmptyCheckEndMemstPush {
        mem: i32,
        empty_status_mem: MemStatusType,
    },
    /// Characters; negative is backward.
    Move {
        n: i32,
    },
    /// `remaining` can be `INFINITE_LEN`.
    StepBackStart {
        initial: OnigLen,
        remaining: OnigLen,
        addr: i32,
    },
    StepBackNext,
    CutToMark {
        id: i32,
        restore_pos: bool,
    },
    Mark {
        id: i32,
        save_pos: bool,
    },
    /// `kind` is a `SAVE_*` value.
    SaveVal {
        kind: i32,
        id: i32,
    },
    /// `kind` is an `UPDATE_VAR_*` value.
    UpdateVar {
        kind: i32,
        id: i32,
        clear: bool,
    },
    /// `addr` is an index; 0 for a call whose target never got an address.
    Call {
        addr: usize,
    },
    Return,
    CalloutContents {
        num: i32,
    },
    CalloutName {
        num: i32,
        id: i32,
    },
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(core::mem::size_of::<Op>() == 64);
