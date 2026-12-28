//! The byte code of `regint.h`: `Operation` as an enum.
//!
//! Jump targets are relative to the index of the operation that holds them, as in C
//! (`p += addr`), except [`Op::Call`] and [`RepeatRange::pcode`], which are indices into
//! `Regex::ops`.

use alloc::boxed::Box;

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
        s: Box<[u8]>,
    },
    /// The `Str` of one byte, and that of two, apart so that the matcher need not look at
    /// the length, and so that they are held in the operation. `mb_len` is as in `Str`.
    Str1 {
        c: u8,
    },
    Str2 {
        c: u8,
        d: u8,
        mb_len: u8,
    },
    CClass {
        bs: BitSet,
    },
    /// A `Push` whose next operation takes one character and whose next but one jumps back
    /// to it: the greedy loop of `x*`, which `Regex::specialize` makes so that the matcher
    /// goes round without dispatching. The two operations stay where they are.
    PushLoop {
        addr: i32,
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
    },
    CClassNot {
        bs: BitSet,
    },
    /// `mb` is `[n, from1, to1, ..]`.
    CClassMb {
        mb: Box<[OnigCodePoint]>,
    },
    CClassMbNot {
        mb: Box<[OnigCodePoint]>,
    },
    CClassMix {
        bs: BitSet,
        mb: Box<[OnigCodePoint]>,
    },
    CClassMixNot {
        bs: BitSet,
        mb: Box<[OnigCodePoint]>,
    },
    AnyChar,
    AnyCharMl,
    AnyCharStar,
    AnyCharMlStar,
    AnyCharStarPeekNext {
        c: u8,
    },
    AnyCharMlStarPeekNext {
        c: u8,
    },
    Word,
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
    /// A `MemEnd` and the `Jump` after it, which stays where it is: the end of a round of
    /// `(x)*`. `addr` is from here. Made by `Regex::specialize`.
    MemEndJump {
        num: i32,
        addr: i32,
    },
    MemEndPush {
        num: i32,
    },
    MemEndPushRec {
        num: i32,
    },
    MemEnd {
        num: i32,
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
    Repeat {
        id: i32,
        addr: i32,
    },
    RepeatNg {
        id: i32,
        addr: i32,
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
