//! The parse tree of `regparse.h`: an arena of nodes linked by [`NodeId`].
//!
//! A `Node*` of the C is a [`NodeId`]; a null one is `Option::None`. Ids are as stable as the C
//! pointers, so the compiler's in-place rewrites carry over: `*a = *b` is [`Tree::assign`], a
//! swap of two nodes' contents is [`Tree::swap`]. `onig_node_free` has no counterpart: an
//! unlinked node stays in the arena until the tree is dropped.

use alloc::vec::Vec;
use core::ops::{Index, IndexMut};

use core::num::NonZeroU32;

use crate::bytes::{Bytes, Groups};
use crate::types::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(
    /// The index and one: so an `Option` of it is no larger.
    NonZeroU32,
);

impl NodeId {
    #[inline]
    pub(super) fn new(index: usize) -> Self {
        Self(NonZeroU32::MIN.saturating_add(index as u32))
    }

    #[inline]
    pub fn index(self) -> usize {
        (self.0.get() - 1) as usize
    }
}

// `ND_STRING_*` flags
pub const ND_STRING_CRUDE: u32 = 1 << 0;
pub const ND_STRING_CASE_EXPANDED: u32 = 1 << 1;

// node status bits
pub const ND_ST_FIXED_MIN: u32 = 1 << 0;
pub const ND_ST_FIXED_MAX: u32 = 1 << 1;
pub const ND_ST_FIXED_CLEN: u32 = 1 << 2;
pub const ND_ST_MARK1: u32 = 1 << 3;
pub const ND_ST_MARK2: u32 = 1 << 4;
pub const ND_ST_STRICT_REAL_REPEAT: u32 = 1 << 5;
pub const ND_ST_RECURSION: u32 = 1 << 6;
pub const ND_ST_CALLED: u32 = 1 << 7;
pub const ND_ST_FIXED_ADDR: u32 = 1 << 8;
pub const ND_ST_NAMED_GROUP: u32 = 1 << 9;
pub const ND_ST_IN_REAL_REPEAT: u32 = 1 << 10;
pub const ND_ST_IN_ZERO_REPEAT: u32 = 1 << 11;
pub const ND_ST_IN_MULTI_ENTRY: u32 = 1 << 12;
pub const ND_ST_NEST_LEVEL: u32 = 1 << 13;
pub const ND_ST_BY_NUMBER: u32 = 1 << 14;
pub const ND_ST_BY_NAME: u32 = 1 << 15;
pub const ND_ST_BACKREF: u32 = 1 << 16;
pub const ND_ST_CHECKER: u32 = 1 << 17;
pub const ND_ST_PROHIBIT_RECURSION: u32 = 1 << 18;
pub const ND_ST_SUPER: u32 = 1 << 19;
pub const ND_ST_EMPTY_STATUS_CHECK: u32 = 1 << 20;
pub const ND_ST_IGNORECASE: u32 = 1 << 21;
pub const ND_ST_MULTILINE: u32 = 1 << 22;
pub const ND_ST_TEXT_SEGMENT_WORD: u32 = 1 << 23;
pub const ND_ST_ABSENT_WITH_SIDE_EFFECTS: u32 = 1 << 24;
pub const ND_ST_FIXED_CLEN_MIN_SURE: u32 = 1 << 25;
pub const ND_ST_REFERENCED: u32 = 1 << 26;
pub const ND_ST_INPEEK: u32 = 1 << 27;
pub const ND_ST_WHOLE_OPTIONS: u32 = 1 << 28;

pub const CTYPE_ANYCHAR: i32 = -1;

pub const FLAG_NCCLASS_NOT: u32 = 1 << 0;
pub const FLAG_NCCLASS_SHARE: u32 = 1 << 1;

/// `StrNode`. A C read of `s[0]` of an empty string has no counterpart here.
#[derive(Debug, Clone, Default)]
pub struct StrNode {
    pub s: Bytes,
    pub flag: u32,
}

/// Multi-byte code ranges `[n, from1, to1, .., from_n, to_n]` with the class negation flag
/// packed into the discriminant so [`CClassNode`] fits in 64 bytes and [`Node`] in 72 bytes.
#[derive(Debug, Clone, Default)]
pub enum CodeRanges {
    #[default]
    None,
    NoneNot,
    /// Up to 2 code-point ranges `[n, from1, to1, from2, to2]` stored inline without heap
    /// allocation.
    Inline([OnigCodePoint; 5]),
    InlineNot([OnigCodePoint; 5]),
    Static(&'static [OnigCodePoint]),
    StaticNot(&'static [OnigCodePoint]),
    Owned(Vec<OnigCodePoint>),
    OwnedNot(Vec<OnigCodePoint>),
}

impl CodeRanges {
    #[inline]
    pub fn is_none(&self) -> bool {
        matches!(self, Self::None | Self::NoneNot)
    }

    #[inline]
    pub fn is_some(&self) -> bool {
        !self.is_none()
    }

    #[inline]
    pub fn is_not(&self) -> bool {
        matches!(
            self,
            Self::NoneNot | Self::InlineNot(_) | Self::StaticNot(_) | Self::OwnedNot(_)
        )
    }

    #[inline]
    pub fn set_not(&mut self, not: bool) {
        if self.is_not() == not {
            return;
        }
        *self = match core::mem::take(self) {
            Self::None => Self::NoneNot,
            Self::NoneNot => Self::None,
            Self::Inline(r) => Self::InlineNot(r),
            Self::InlineNot(r) => Self::Inline(r),
            Self::Static(s) => Self::StaticNot(s),
            Self::StaticNot(s) => Self::Static(s),
            Self::Owned(v) => Self::OwnedNot(v),
            Self::OwnedNot(v) => Self::Owned(v),
        };
    }

    #[inline]
    pub fn as_deref(&self) -> Option<&[OnigCodePoint]> {
        match self {
            Self::None | Self::NoneNot => None,
            Self::Inline(r) | Self::InlineNot(r) => Some(&r[..1 + (r[0] as usize) * 2]),
            Self::Static(s) | Self::StaticNot(s) => Some(s),
            Self::Owned(v) | Self::OwnedNot(v) => Some(v),
        }
    }

    #[inline]
    pub(crate) fn clear_ranges(&mut self) {
        *self = if self.is_not() {
            Self::NoneNot
        } else {
            Self::None
        };
    }

    #[inline]
    pub(crate) fn set_static(&mut self, s: &'static [OnigCodePoint]) {
        *self = if self.is_not() {
            Self::StaticNot(s)
        } else {
            Self::Static(s)
        };
    }

    #[inline]
    pub(crate) fn set_owned(&mut self, v: Vec<OnigCodePoint>) {
        *self = if self.is_not() {
            Self::OwnedNot(v)
        } else {
            Self::Owned(v)
        };
    }

    /// Replaces the range data while preserving the `not` bit of `self`.
    #[inline]
    pub(crate) fn assign_ranges(&mut self, other: Self) {
        let not = self.is_not();
        *self = match other {
            Self::None | Self::NoneNot => {
                if not {
                    Self::NoneNot
                } else {
                    Self::None
                }
            }
            Self::Inline(r) | Self::InlineNot(r) => {
                if not {
                    Self::InlineNot(r)
                } else {
                    Self::Inline(r)
                }
            }
            Self::Static(s) | Self::StaticNot(s) => {
                if not {
                    Self::StaticNot(s)
                } else {
                    Self::Static(s)
                }
            }
            Self::Owned(v) | Self::OwnedNot(v) => {
                if not {
                    Self::OwnedNot(v)
                } else {
                    Self::Owned(v)
                }
            }
        };
    }

    /// Takes the range data out as a non-negated `CodeRanges`, preserving `self`'s `not` bit.
    #[inline]
    pub(crate) fn take_ranges(&mut self) -> Self {
        let not = self.is_not();
        let old = core::mem::replace(self, if not { Self::NoneNot } else { Self::None });
        match old {
            Self::None | Self::NoneNot => Self::None,
            Self::Inline(r) | Self::InlineNot(r) => Self::Inline(r),
            Self::Static(s) | Self::StaticNot(s) => Self::Static(s),
            Self::Owned(v) | Self::OwnedNot(v) => Self::Owned(v),
        }
    }

    /// Takes the range data out as a `Vec`, preserving `self`'s `not` bit.
    #[inline]
    pub(crate) fn take_vec(&mut self) -> Vec<OnigCodePoint> {
        match self.take_ranges() {
            Self::None | Self::NoneNot => Vec::new(),
            Self::Inline(r) | Self::InlineNot(r) => r[..1 + (r[0] as usize) * 2].to_vec(),
            Self::Static(s) | Self::StaticNot(s) => s.to_vec(),
            Self::Owned(v) | Self::OwnedNot(v) => v,
        }
    }

    /// Returns a mutable reference to the underlying `Vec`, allocating or cloning if needed,
    /// while preserving `self`'s `not` bit.
    pub(crate) fn get_or_init_vec(&mut self) -> &mut Vec<OnigCodePoint> {
        match self {
            Self::Owned(v) | Self::OwnedNot(v) => v,
            Self::None => {
                let mut buf = Vec::with_capacity(32);
                buf.push(0);
                *self = Self::Owned(buf);
                match self {
                    Self::Owned(v) => v,
                    _ => unreachable!(),
                }
            }
            Self::NoneNot => {
                let mut buf = Vec::with_capacity(32);
                buf.push(0);
                *self = Self::OwnedNot(buf);
                match self {
                    Self::OwnedNot(v) => v,
                    _ => unreachable!(),
                }
            }
            Self::Inline(r) => {
                let used = 1 + (r[0] as usize) * 2;
                let mut buf = Vec::with_capacity(32);
                buf.extend_from_slice(&r[..used]);
                *self = Self::Owned(buf);
                match self {
                    Self::Owned(v) => v,
                    _ => unreachable!(),
                }
            }
            Self::InlineNot(r) => {
                let used = 1 + (r[0] as usize) * 2;
                let mut buf = Vec::with_capacity(32);
                buf.extend_from_slice(&r[..used]);
                *self = Self::OwnedNot(buf);
                match self {
                    Self::OwnedNot(v) => v,
                    _ => unreachable!(),
                }
            }
            Self::Static(s) => {
                let v = s.to_vec();
                *self = Self::Owned(v);
                match self {
                    Self::Owned(v) => v,
                    _ => unreachable!(),
                }
            }
            Self::StaticNot(s) => {
                let v = s.to_vec();
                *self = Self::OwnedNot(v);
                match self {
                    Self::OwnedNot(v) => v,
                    _ => unreachable!(),
                }
            }
        }
    }
}

impl PartialEq for CodeRanges {
    fn eq(&self, other: &Self) -> bool {
        self.is_not() == other.is_not() && self.as_deref() == other.as_deref()
    }
}

impl Eq for CodeRanges {}

/// `CClassNode`. `mbuf` is the `BBuf` as code points: `[n, from1, to1, .., from_n, to_n]`,
/// with the negation bit packed into [`CodeRanges`].
#[derive(Debug, Clone, Default)]
pub struct CClassNode {
    pub bs: BitSet,
    pub mbuf: CodeRanges,
}

impl CClassNode {
    /// `IS_NCCLASS_NOT`.
    #[inline]
    pub fn is_not(&self) -> bool {
        self.mbuf.is_not()
    }

    /// `NCCLASS_SET_NOT`.
    #[inline]
    pub fn set_not(&mut self) {
        self.mbuf.set_not(true);
    }

    /// `NCCLASS_CLEAR_NOT`.
    #[inline]
    pub fn clear_not(&mut self) {
        self.mbuf.set_not(false);
    }
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(core::mem::size_of::<CClassNode>() == 64);
    assert!(core::mem::size_of::<Node>() == 72);
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyEmptyType {
    IsNotEmpty = 0,
    MayBeEmpty = 1,
    MayBeEmptyMem = 2,
    MayBeEmptyRec = 3,
}

#[derive(Debug, Clone)]
pub struct QuantNode {
    pub body: Option<NodeId>,
    pub lower: i32,
    pub upper: i32,
    pub greedy: bool,
    pub emptiness: BodyEmptyType,
    pub head_exact: Option<NodeId>,
    pub next_head_exact: Option<NodeId>,
    /// Includes a called node: don't eliminate even if `{0}`.
    pub include_referred: i32,
    pub empty_status_mem: MemStatusType,
    /// What `compile_length_tree` found, so that it does not go through all that is below once
    /// for each level above.
    pub code_len: Option<i32>,
}

/// `BagNode`'s `type` and union.
#[derive(Debug, Clone)]
pub enum BagType {
    Memory {
        regnum: i32,
        called_addr: i32,
        entry_count: i32,
        called_state: i32,
    },
    Option {
        options: OnigOptionType,
    },
    StopBacktrack,
    /// The body is the condition.
    IfElse {
        then: Option<NodeId>,
        els: Option<NodeId>,
    },
}

#[derive(Debug, Clone)]
pub struct BagNode {
    pub body: Option<NodeId>,
    pub bag: BagType,
    // for multiple call reference
    pub min_len: OnigLen,
    pub max_len: OnigLen,
    pub min_char_len: OnigLen,
    pub max_char_len: OnigLen,
    /// Referenced count in `optimize_nodes()`.
    pub opt_count: i32,
    /// As in `QuantNode`.
    pub code_len: Option<i32>,
}

#[derive(Debug, Clone)]
pub struct CallNode {
    /// To the `BagType::Memory` node; set by the compiler.
    pub body: Option<NodeId>,
    pub by_number: bool,
    pub called_gnum: i32,
    /// `name..name_end` is a range of the pattern.
    pub name: usize,
    pub name_end: usize,
    pub entry_count: i32,
}

/// `BackRefNode`; `back_num` is `backs.len()`.
#[derive(Debug, Clone)]
pub struct BackRefNode {
    pub backs: Groups,
    pub nest_level: i32,
}

#[derive(Debug, Clone)]
pub struct AnchorNode {
    pub body: Option<NodeId>,
    pub anchor_type: u32,
    pub char_min_len: OnigLen,
    pub char_max_len: OnigLen,
    pub ascii_mode: bool,
    pub lead_node: Option<NodeId>,
    /// As in `QuantNode`.
    pub code_len: Option<i32>,
}

/// `ConsAltNode`. A null `car` only exists while a list is being taken apart.
#[derive(Debug, Clone, Copy)]
pub struct ConsAltNode {
    pub car: NodeId,
    pub cdr: Option<NodeId>,
    /// For the first of an alternation, as in `QuantNode`.
    pub code_len: Option<i32>,
}

#[derive(Debug, Clone)]
pub struct CtypeNode {
    /// A `ONIGENC_CTYPE_*` value, or [`CTYPE_ANYCHAR`].
    pub ctype: i32,
    pub not: bool,
    pub ascii_mode: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GimmickType {
    Fail = 0,
    Save = 1,
    UpdateVar = 2,
    Callout = 3,
}

#[derive(Debug, Clone, Copy)]
pub struct GimmickNode {
    pub gimmick: GimmickType,
    /// A `SAVE_*`, `UPDATE_VAR_*` or `ONIG_CALLOUT_OF_*` value.
    pub detail_type: i32,
    pub num: i32,
    pub id: i32,
}

// `enum SaveType` and `enum UpdateVarType` of regint.h
pub const SAVE_KEEP: i32 = 0;
pub const SAVE_S: i32 = 1;
pub const SAVE_RIGHT_RANGE: i32 = 2;
pub const UPDATE_VAR_KEEP_FROM_STACK_LAST: i32 = 0;
pub const UPDATE_VAR_S_FROM_STACK: i32 = 1;
pub const UPDATE_VAR_RIGHT_RANGE_FROM_STACK: i32 = 2;
pub const UPDATE_VAR_RIGHT_RANGE_FROM_S_STACK: i32 = 3;
pub const UPDATE_VAR_RIGHT_RANGE_TO_S: i32 = 4;
pub const UPDATE_VAR_RIGHT_RANGE_INIT: i32 = 5;

/// The `NodeType` of C with each type's members.
#[derive(Debug, Clone)]
pub enum NodeKind {
    String(StrNode),
    CClass(CClassNode),
    Ctype(CtypeNode),
    BackRef(BackRefNode),
    Quant(QuantNode),
    Bag(BagNode),
    Anchor(AnchorNode),
    List(ConsAltNode),
    Alt(ConsAltNode),
    Call(CallNode),
    Gimmick(GimmickNode),
}

#[derive(Debug, Clone)]
pub struct Node {
    /// `ND_ST_*` bits.
    pub status: u32,
    pub parent: Option<NodeId>,
    pub kind: NodeKind,
}

impl Node {
    #[inline]
    pub fn has_status(&self, st: u32) -> bool {
        self.status & st != 0
    }

    /// `ND_BODY`: of a quantifier, bag, anchor or call.
    pub fn body(&self) -> Option<NodeId> {
        match &self.kind {
            NodeKind::Quant(n) => n.body,
            NodeKind::Bag(n) => n.body,
            NodeKind::Anchor(n) => n.body,
            NodeKind::Call(n) => n.body,
            _ => None,
        }
    }

    /// Sets `ND_BODY`.
    pub fn set_body(&mut self, body: Option<NodeId>) {
        match &mut self.kind {
            NodeKind::Quant(n) => n.body = body,
            NodeKind::Bag(n) => n.body = body,
            NodeKind::Anchor(n) => n.body = body,
            NodeKind::Call(n) => n.body = body,
            _ => unreachable!("node has no body"),
        }
    }

    /// Whether it is a string or a class: it has nothing below it, and most passes over the tree
    /// have nothing to do for it.
    #[inline]
    pub fn is_plain(&self) -> bool {
        matches!(
            self.kind,
            NodeKind::String(_) | NodeKind::CClass(_) | NodeKind::Ctype(_)
        )
    }

    pub fn is_string(&self) -> bool {
        matches!(self.kind, NodeKind::String(_))
    }

    pub fn is_list(&self) -> bool {
        matches!(self.kind, NodeKind::List(_))
    }

    pub fn is_alt(&self) -> bool {
        matches!(self.kind, NodeKind::Alt(_))
    }

    /// The cons cell of a list or alternation.
    pub fn cons(&self) -> ConsAltNode {
        match self.kind {
            NodeKind::List(c) | NodeKind::Alt(c) => c,
            _ => unreachable!("not a list or alt node"),
        }
    }

    pub fn cons_mut(&mut self) -> &mut ConsAltNode {
        match &mut self.kind {
            NodeKind::List(c) | NodeKind::Alt(c) => c,
            _ => unreachable!("not a list or alt node"),
        }
    }
}

macro_rules! accessors {
    ($get:ident, $get_mut:ident, $variant:ident, $ty:ty) => {
        impl Node {
            #[doc = concat!("The `", stringify!($ty), "`; the node must be one.")]
            pub fn $get(&self) -> &$ty {
                match &self.kind {
                    NodeKind::$variant(n) => n,
                    _ => unreachable!(concat!("not a ", stringify!($variant), " node")),
                }
            }

            pub fn $get_mut(&mut self) -> &mut $ty {
                match &mut self.kind {
                    NodeKind::$variant(n) => n,
                    _ => unreachable!(concat!("not a ", stringify!($variant), " node")),
                }
            }
        }
    };
}

accessors!(str_, str_mut, String, StrNode);
accessors!(cclass, cclass_mut, CClass, CClassNode);
accessors!(ctype, ctype_mut, Ctype, CtypeNode);
accessors!(backref, backref_mut, BackRef, BackRefNode);
accessors!(quant, quant_mut, Quant, QuantNode);
accessors!(bag, bag_mut, Bag, BagNode);
accessors!(anchor, anchor_mut, Anchor, AnchorNode);
accessors!(call, call_mut, Call, CallNode);
accessors!(gimmick, gimmick_mut, Gimmick, GimmickNode);

/// The arena.
#[derive(Debug, Clone, Default)]
pub struct Tree {
    pub nodes: Vec<Node>,
    /// Whether there may be two strings next to each other in a list, or one that is not
    /// well-formed: only then `reduce_string_list` has something to do.
    pub may_reduce: bool,
    /// Clamped initial capacity hint reserved lazily on the first `Tree::add` so early parse
    /// errors allocate nothing while valid patterns avoid early reallocations.
    pub(super) init_cap: u8,
    /// Estimated extra bytecode ops from multi-op nodes (quantifiers, if-else, lookarounds),
    /// used to size `Program::ops` without reallocating.
    pub extra_ops: u32,
}

impl Index<NodeId> for Tree {
    type Output = Node;
    #[inline]
    fn index(&self, id: NodeId) -> &Node {
        &self.nodes[id.index()]
    }
}

impl IndexMut<NodeId> for Tree {
    #[inline]
    fn index_mut(&mut self, id: NodeId) -> &mut Node {
        &mut self.nodes[id.index()]
    }
}

impl Tree {
    /// Reserves room using `init_cap` on first node addition, so early parse errors allocate
    /// nothing and valid patterns avoid early reallocations.
    #[cold]
    #[inline(never)]
    fn grow_initial(&mut self) {
        self.nodes.reserve(usize::from(self.init_cap.max(8)));
    }

    /// `node_new`, with the type already set.
    ///
    /// `kind` makes it where it stays: copied from somewhere else, it would still be being written.
    #[inline(always)]
    pub fn add(&mut self, kind: impl FnOnce() -> NodeKind) -> NodeId {
        if self.nodes.is_empty() {
            self.grow_initial();
        }
        let id = NodeId::new(self.nodes.len());
        self.nodes.extend(core::iter::once_with(|| Node {
            status: 0,
            parent: None,
            kind: kind(),
        }));
        id
    }

    /// `*to = *from`: `to` takes a copy of `from`'s contents.
    pub fn assign(&mut self, to: NodeId, from: NodeId) {
        self.nodes[to.index()] = self.nodes[from.index()].clone();
    }

    /// Swaps the contents of two nodes (parents included; see `node_swap` in regcomp.c).
    pub fn swap(&mut self, a: NodeId, b: NodeId) {
        self.nodes.swap(a.index(), b.index());
    }
}
