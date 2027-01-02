//! Byte code generation of `regcomp.c`.
//!
//! C computes the length of a subtree (`compile_length_tree`) to fix its jumps before emitting
//! it, and takes decisions on those lengths. Every operation has size 1, so they are counted in
//! operations here, and computed the same way.
//!
//! `compile_tree` recurses as deeply as the tree; each arm is its own function so that a level
//! costs little stack.

use alloc::boxed::Box;
use alloc::vec::Vec;

use super::fuse::{HAS_JUMP, HAS_POP, HAS_SPECIALIZABLE};
use super::tune::MinMaxCharLen;
use super::{CheckPositionType, TextSegmentBoundaryType};
use super::{Compiler, Follow, Next, Op, RepeatRange};
use crate::bytes::Bytes;
use crate::enc::{Encoding, Ranges};
use crate::parse::*;
use crate::types::*;

const QUANTIFIER_EXPAND_LIMIT_SIZE: OnigLen = 10;

/// `len_multiply_cmp`: how `x * y` compares with `v`.
fn len_multiply_cmp(x: OnigLen, y: i32, v: OnigLen) -> i32 {
    if x == 0 || y == 0 {
        return -1;
    }
    let y = y as OnigLen;
    if x < INFINITE_LEN / y {
        match (x * y).cmp(&v) {
            core::cmp::Ordering::Greater => 1,
            core::cmp::Ordering::Equal => 0,
            core::cmp::Ordering::Less => -1,
        }
    } else {
        i32::from(v != INFINITE_LEN)
    }
}

/// `onig_positive_int_multiply`: `None` for C's -1.
fn positive_int_multiply(x: i32, y: i32) -> Option<i32> {
    if x == 0 || y == 0 {
        Some(0)
    } else if x < i32::MAX / y {
        Some(x * y)
    } else {
        None
    }
}

/// The runs of characters of the same byte length in a string: `(start, mb_len, n)`.
fn string_runs(enc: Encoding, s: &[u8]) -> impl Iterator<Item = (usize, usize, usize)> + '_ {
    let mut p = 0;
    core::iter::from_fn(move || {
        if p >= s.len() {
            return None;
        }
        let start = p;
        let len = enc.mbc_enc_len(s, p);
        let mut n = 0;
        while p < s.len() && enc.mbc_enc_len(s, p) == len {
            p += len;
            n += 1;
        }
        Some((start, len, n))
    })
}

/// How a quantifier is compiled.
enum Plan {
    /// The body matches nothing.
    Nothing,
    /// `.*` after `lower` copies of the body.
    AnyCharStar,
    /// An unbounded loop after `lower` copies of the body (or a jump to the one in the loop).
    Loop,
    /// `{0}`.
    Zero,
    /// `lower` copies, then `upper - lower` optional ones.
    Expand,
    /// `??`.
    LazyOption,
    /// `OP_REPEAT`.
    Range,
}

/// The operation for `n` characters of `mb_len` bytes each at the start of `s`.
fn add_string(ops: &mut Vec<Op>, s: &[u8], mb_len: usize, n: usize) {
    let byte_len = mb_len * n;
    // what is missing of a cut off character reads as zero
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    if byte_len == 1 {
        return ops.push(Op::Str1 {
            c: at(0),
            next: Next::default(),
        });
    }
    if byte_len == 2 {
        return ops.push(Op::Str2 {
            c: at(0),
            d: at(1),
            mb_len: mb_len as u8,
            next: Next::default(),
        });
    }
    ops.push(Op::Str {
        mb_len: mb_len as u32,
        n: n as u32,
        s: Bytes::default(),
        next: Next::default(),
    });
    if let Some(Op::Str { s: to, .. }) = ops.last_mut() {
        // In its place: where it is copied from, it would still be being written.
        match s.get(..byte_len) {
            Some(s) => to.extend_from_slice(s),
            None => to.extend_from_slice(&(0..byte_len).map(at).collect::<Vec<u8>>()),
        }
    }
}

impl Compiler<'_, '_> {
    /// `add_op`.
    ///
    /// `op` makes it where it stays, as for `Tree::add`.
    #[inline(always)]
    pub(super) fn add_op(&mut self, op: impl FnOnce() -> Op) {
        self.re.ops.extend(core::iter::once_with(op));
    }

    // The operations around a body, added out of line: in a build without optimization every
    // `Op` that a function makes has its own place in its frame, and those that compile a body
    // recurse.

    #[cfg_attr(debug_assertions, inline(never))]
    fn add_push(&mut self, addr: i32) {
        self.codegen_flags |= HAS_SPECIALIZABLE;
        self.add_op(|| Op::Push { addr });
    }

    #[cfg_attr(debug_assertions, inline(never))]
    fn add_jump(&mut self, addr: i32) {
        if self.re.ops.last().is_some_and(|op| {
            matches!(
                op,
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
        }) {
            self.codegen_flags |= HAS_JUMP;
        }
        self.add_op(|| Op::Jump { addr });
    }

    #[cfg_attr(debug_assertions, inline(never))]
    fn add_pop(&mut self) {
        self.codegen_flags |= HAS_POP;
        self.add_op(|| Op::Pop);
    }

    #[cfg_attr(debug_assertions, inline(never))]
    fn add_mark(&mut self, id: i32, save_pos: bool) {
        self.add_op(|| Op::Mark { id, save_pos });
    }

    #[cfg_attr(debug_assertions, inline(never))]
    fn add_cut_to_mark(&mut self, id: i32, restore_pos: bool) {
        self.add_op(|| Op::CutToMark { id, restore_pos });
    }

    /// The push of a greedy loop, which may look at the first byte of the body or of what
    /// follows the loop.
    #[cfg_attr(debug_assertions, inline(never))]
    fn add_loop_push(
        &mut self,
        addr: i32,
        head_exact: Option<NodeId>,
        next_head_exact: Option<NodeId>,
    ) {
        let op = if let Some(h) = head_exact {
            self.codegen_flags |= HAS_SPECIALIZABLE;
            Op::PushOrJumpExact1 {
                addr,
                c: self.first_byte(h),
            }
        } else if let Some(n) = next_head_exact {
            self.codegen_flags |= HAS_SPECIALIZABLE;
            Op::PushIfPeekNext {
                addr,
                c: self.first_byte(n),
            }
        } else {
            self.codegen_flags |= HAS_SPECIALIZABLE;
            Op::Push { addr }
        };
        self.add_op(|| op);
    }

    /// `compile_length_tree`.
    pub(super) fn compile_length_tree(&mut self, node: NodeId) -> Result<i32, i32> {
        match &self.env.tree[node].kind {
            NodeKind::String(s) => Ok(if s.s.is_empty() {
                0
            } else if s.flag & ND_STRING_CRUDE != 0
                || self.reg.enc == Encoding::Ascii
                || s.s.is_ascii()
            {
                1
            } else {
                string_runs(self.reg.enc, &s.s).count() as i32
            }),
            NodeKind::CClass(_)
            | NodeKind::Ctype(_)
            | NodeKind::BackRef(_)
            | NodeKind::Call(_)
            | NodeKind::Gimmick(_) => Ok(1),
            NodeKind::Quant(QuantNode { code_len, .. })
            | NodeKind::Bag(BagNode { code_len, .. })
            | NodeKind::Anchor(AnchorNode { code_len, .. })
            | NodeKind::List(ConsAltNode { code_len, .. })
            | NodeKind::Alt(ConsAltNode { code_len, .. }) => match *code_len {
                Some(len) => Ok(len),
                None => self.compile_length_below(node),
            },
        }
    }

    /// `compile_length_tree` for a node with others below it, which notes what it finds: nothing
    /// that it depends on changes any more once operations are made.
    fn compile_length_below(&mut self, node: NodeId) -> Result<i32, i32> {
        let len = match &self.env.tree[node].kind {
            NodeKind::List(_) => self.compile_length_list(node)?,
            NodeKind::Quant(_) => self.compile_length_quantifier(node)?,
            NodeKind::Bag(_) => self.compile_length_bag(node)?,
            NodeKind::Alt(_) => self.compile_length_alt(node),
            _ => self.compile_length_anchor(node)?,
        };
        if let NodeKind::Quant(QuantNode { code_len, .. })
        | NodeKind::Bag(BagNode { code_len, .. })
        | NodeKind::Anchor(AnchorNode { code_len, .. })
        | NodeKind::List(ConsAltNode { code_len, .. })
        | NodeKind::Alt(ConsAltNode { code_len, .. }) = &mut self.env.tree[node].kind
        {
            *code_len = Some(len);
        }
        Ok(len)
    }

    fn compile_length_list(&mut self, node: NodeId) -> Result<i32, i32> {
        let mut len = 0i32;
        let mut next = Some(node);
        while let Some(n) = next {
            let c = self.env.tree[n].cons();
            len = len.wrapping_add(self.compile_length_tree(c.car)?);
            next = c.cdr;
        }
        Ok(len)
    }

    fn compile_length_alt(&mut self, node: NodeId) -> i32 {
        let mut len = 0i32;
        let mut n_alts = 0i32;
        let mut next = Some(node);
        while let Some(n) = next {
            let c = self.env.tree[n].cons();
            // C adds an error code to the sum unchecked
            len = len.wrapping_add(self.compile_length_tree(c.car).unwrap_or_else(|e| e));
            n_alts += 1;
            next = c.cdr;
        }
        len.wrapping_add(2 * (n_alts - 1))
    }

    /// Chooses the form of a quantifier whose body is `tlen` long.
    fn quantifier_plan(&self, node: NodeId, body: NodeId, tlen: i32) -> Plan {
        if tlen == 0 {
            return Plan::Nothing;
        }
        let q = self.env.tree[node].quant();
        let infinite = q.upper == INFINITE_REPEAT;
        let few_copies = || {
            q.lower <= 1
                || len_multiply_cmp(tlen as OnigLen, q.lower, QUANTIFIER_EXPAND_LIMIT_SIZE) <= 0
        };
        let anychar =
            matches!(&self.env.tree[body].kind, NodeKind::Ctype(c) if c.ctype == CTYPE_ANYCHAR);

        if q.greedy && infinite && anychar && few_copies() {
            Plan::AnyCharStar
        } else if infinite && few_copies() {
            Plan::Loop
        } else if q.upper == 0 {
            Plan::Zero
        } else if !infinite
            && q.greedy
            && (q.upper == 1
                || len_multiply_cmp(
                    (tlen as OnigLen).wrapping_add(1),
                    q.upper,
                    QUANTIFIER_EXPAND_LIMIT_SIZE,
                ) <= 0)
        {
            Plan::Expand
        } else if !q.greedy && q.upper == 1 && q.lower == 0 {
            Plan::LazyOption
        } else {
            Plan::Range
        }
    }

    fn compile_length_quantifier(&mut self, node: NodeId) -> Result<i32, i32> {
        let body = self.body(node)?;
        let tlen = self.compile_length_tree(body)?;
        let plan = self.quantifier_plan(node, body, tlen);
        let q = self.env.tree[node].quant();
        let mod_tlen = if q.emptiness != BodyEmptyType::IsNotEmpty {
            tlen.wrapping_add(2)
        } else {
            tlen
        };

        Ok(match plan {
            Plan::Nothing => 0,
            Plan::AnyCharStar => 1i32.wrapping_add(tlen.wrapping_mul(q.lower)),
            Plan::Loop => {
                let len = if q.lower == 1 && tlen > QUANTIFIER_EXPAND_LIMIT_SIZE as i32 {
                    1
                } else {
                    tlen.wrapping_mul(q.lower)
                };
                len.wrapping_add(mod_tlen).wrapping_add(2)
            }
            Plan::Zero => {
                if q.include_referred != 0 {
                    // /(?<n>..){0}/
                    tlen.wrapping_add(1)
                } else {
                    0
                }
            }
            Plan::Expand => tlen
                .wrapping_mul(q.lower)
                .wrapping_add(tlen.wrapping_add(1).wrapping_mul(q.upper - q.lower)),
            Plan::LazyOption => tlen.wrapping_add(2),
            Plan::Range => mod_tlen.wrapping_add(2),
        })
    }

    fn compile_length_bag(&mut self, node: NodeId) -> Result<i32, i32> {
        if let BagType::Option { .. } = self.env.tree[node].bag().bag {
            let body = self.body(node)?;
            return self.compile_length_tree(body);
        }

        let tlen = match self.env.tree[node].body() {
            Some(body) => self.compile_length_tree(body)?,
            None => 0,
        };

        match self.env.tree[node].bag().bag {
            BagType::Memory { regnum, .. } => {
                let n = &self.env.tree[node];
                let called = n.has_status(ND_ST_CALLED);
                // MEM_START(_PUSH), MEM_END..; CALL, JUMP and RETURN around a called group
                Ok(if regnum == 0 && called {
                    tlen.wrapping_add(3)
                } else if called {
                    tlen.wrapping_add(5)
                } else {
                    tlen.wrapping_add(2)
                })
            }
            BagType::StopBacktrack => {
                if self.env.tree[node].has_status(ND_ST_STRICT_REAL_REPEAT) {
                    let quant = self.body(node)?;
                    let body = self.body(quant)?;
                    let tlen = self.compile_length_tree(body)?;
                    let lower = self.env.tree[quant].quant().lower;
                    let v = positive_int_multiply(lower, tlen)
                        .ok_or(ONIGERR_TOO_BIG_NUMBER_FOR_REPEAT_RANGE)?;
                    Ok(v.wrapping_add(tlen).wrapping_add(3))
                } else {
                    Ok(tlen.wrapping_add(2))
                }
            }
            BagType::IfElse { then, els } => {
                let cond = self.body(node)?;
                let mut len = self.compile_length_tree(cond)?.wrapping_add(3);
                if let Some(then) = then {
                    len = len.wrapping_add(self.compile_length_tree(then)?);
                }
                len = len.wrapping_add(2);
                if let Some(els) = els {
                    len = len.wrapping_add(self.compile_length_tree(els)?);
                }
                Ok(len)
            }
            BagType::Option { .. } => Ok(0),
        }
    }

    fn compile_length_anchor(&mut self, node: NodeId) -> Result<i32, i32> {
        let tlen = match self.env.tree[node].body() {
            Some(body) => self.compile_length_tree(body)?,
            None => 0,
        };
        let a = self.env.tree[node].anchor();
        let (anchor_type, lead_node) = (a.anchor_type, a.lead_node);
        let fixed = a.char_min_len == a.char_max_len;

        Ok(match anchor_type {
            ANCR_PREC_READ => tlen.wrapping_add(2),
            ANCR_PREC_READ_NOT => tlen.wrapping_add(5),
            ANCR_LOOK_BEHIND | ANCR_LOOK_BEHIND_NOT => {
                let not = anchor_type == ANCR_LOOK_BEHIND_NOT;
                if fixed {
                    tlen.wrapping_add(if not { 6 } else { 3 })
                } else {
                    let mut len = tlen.wrapping_add(if not { 14 } else { 12 });
                    if let Some(lead) = lead_node {
                        len = len.wrapping_add(self.compile_length_tree(lead)?.wrapping_add(1));
                    }
                    if self.env.flags & PE_FLAG_HAS_ABSENT_STOPPER != 0 {
                        len = len.wrapping_add(2);
                    }
                    len
                }
            }
            _ => 1,
        })
    }

    /// `compile_tree`.
    pub(super) fn compile_tree(&mut self, node: NodeId) -> Result<(), i32> {
        match &self.env.tree[node].kind {
            NodeKind::List(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    self.compile_tree(c.car)?;
                    next = c.cdr;
                }
                Ok(())
            }
            NodeKind::Alt(_) => self.compile_alt(node),
            NodeKind::String(_) => {
                self.compile_string(node);
                Ok(())
            }
            NodeKind::CClass(_) => {
                self.compile_cclass(node);
                Ok(())
            }
            NodeKind::Ctype(_) => self.compile_ctype(node),
            NodeKind::BackRef(_) => {
                self.compile_backref(node);
                Ok(())
            }
            NodeKind::Call(_) => self.compile_call(node),
            NodeKind::Quant(_) => self.compile_quantifier(node),
            NodeKind::Bag(_) => self.compile_bag(node),
            NodeKind::Anchor(_) => self.compile_anchor(node),
            NodeKind::Gimmick(_) => {
                self.compile_gimmick(node);
                Ok(())
            }
        }
    }

    fn compile_tree_n_times(&mut self, node: NodeId, n: i32) -> Result<(), i32> {
        for _ in 0..n {
            self.compile_tree(node)?;
        }
        Ok(())
    }

    fn compile_alt(&mut self, node: NodeId) -> Result<(), i32> {
        let len = self.compile_length_tree(node)?;
        let goal = (self.re.ops.len() as i32).wrapping_add(len);

        let mut next = Some(node);
        while let Some(n) = next {
            let c = self.env.tree[n].cons();
            let len = self.compile_length_tree(c.car).unwrap_or_else(|e| e);
            if c.cdr.is_some() {
                let addr = len.wrapping_add(2);
                let is_super = self.env.tree[n].has_status(ND_ST_SUPER);
                if !is_super {
                    self.codegen_flags |= HAS_SPECIALIZABLE;
                }
                self.add_op(|| {
                    if is_super {
                        Op::PushSuper { addr }
                    } else {
                        Op::Push { addr }
                    }
                });
            }
            self.compile_tree(c.car)?;
            if c.cdr.is_some() {
                let addr = goal.wrapping_sub(self.re.ops.len() as i32);
                self.add_jump(addr);
            }
            next = c.cdr;
        }
        Ok(())
    }

    fn compile_string(&mut self, node: NodeId) {
        let sn = self.tuner.env.tree[node].str_();
        if sn.s.is_empty() {
            return;
        }
        let (s, ops) = (&sn.s, &mut self.re.ops);
        let enc = self.tuner.reg.enc;
        if sn.flag & ND_STRING_CRUDE != 0 || enc == Encoding::Ascii || s.is_ascii() {
            add_string(ops, s, 1, s.len());
        } else {
            for (start, mb_len, n) in string_runs(enc, s) {
                add_string(ops, &s[start..], mb_len, n);
            }
        }
    }

    fn compile_cclass(&mut self, node: NodeId) {
        let cc = self.env.tree[node].cclass();
        let not = cc.is_not();
        let bs = cc.bs;
        let next = Next::default();
        let mb = match &cc.mbuf {
            CodeRanges::None => {
                self.add_op(|| Op::CClass { bs, next });
                return;
            }
            CodeRanges::NoneNot => {
                self.add_op(|| Op::CClassNot { bs, next });
                return;
            }
            CodeRanges::Inline(r) | CodeRanges::InlineNot(r) => Ranges::from_inline(*r),
            CodeRanges::Static(s) | CodeRanges::StaticNot(s) => Ranges::from_static(s),
            CodeRanges::Owned(m) | CodeRanges::OwnedNot(m) => {
                // mbuf->used: the count and the ranges
                let used = m
                    .first()
                    .map_or(0, |&n| (n as usize).saturating_mul(2).saturating_add(1))
                    .min(m.len());
                Ranges::from(&m[..used])
            }
        };
        let op = if bs.iter().all(|&w| w == 0) {
            if not {
                Op::CClassMbNot { mb }
            } else {
                Op::CClassMb { mb }
            }
        } else if not {
            Op::CClassMixNot { bs, mb }
        } else {
            Op::CClassMix { bs, mb, next }
        };
        self.add_op(|| op);
    }

    fn compile_ctype(&mut self, node: NodeId) -> Result<(), i32> {
        let n = &self.env.tree[node];
        let c = n.ctype();
        let op = if c.ctype == CTYPE_ANYCHAR {
            if n.has_status(ND_ST_MULTILINE) {
                Op::AnyCharMl
            } else {
                Op::AnyChar
            }
        } else if c.ctype == ONIGENC_CTYPE_WORD as i32 {
            match (c.ascii_mode, c.not) {
                (false, false) => Op::Word {
                    next: Next::default(),
                },
                (false, true) => Op::NoWord,
                (true, false) => Op::WordAscii,
                (true, true) => Op::NoWordAscii,
            }
        } else {
            return Err(ONIGERR_TYPE_BUG);
        };
        self.add_op(|| op);
        Ok(())
    }

    fn compile_backref(&mut self, node: NodeId) {
        let n = &self.env.tree[node];
        let br = n.backref();
        let level = br.nest_level;
        let ic = n.has_status(ND_ST_IGNORECASE);
        // the last defined first
        let ns = || -> Box<[i32]> { br.backs.iter().rev().copied().collect() };

        let op = if n.has_status(ND_ST_CHECKER) {
            if n.has_status(ND_ST_NEST_LEVEL) {
                Op::BackrefCheckWithLevel { ns: ns(), level }
            } else {
                Op::BackrefCheck { ns: ns() }
            }
        } else if n.has_status(ND_ST_NEST_LEVEL) {
            if ic {
                Op::BackrefWithLevelIc { ns: ns(), level }
            } else {
                Op::BackrefWithLevel { ns: ns(), level }
            }
        } else if let &[num] = &br.backs[..] {
            match num {
                _ if ic => Op::BackrefNIc { n: num },
                1 => Op::Backref1,
                2 => Op::Backref2,
                _ => Op::BackrefN { n: num },
            }
        } else if ic {
            Op::BackrefMultiIc { ns: ns() }
        } else {
            Op::BackrefMulti { ns: ns() }
        };
        self.add_op(|| op);
    }

    fn compile_call(&mut self, node: NodeId) -> Result<(), i32> {
        let target = self.body(node)?;
        self.add_op(|| Op::Call { addr: 0 });
        self.unset_addr_list.push((self.re.ops.len() - 1, target));
        Ok(())
    }

    /// `fix_unset_addr_list`.
    pub(super) fn fix_unset_addr_list(&mut self) -> Result<(), i32> {
        for &(at, target) in &self.unset_addr_list {
            let n = &self.env.tree[target];
            if !n.has_status(ND_ST_FIXED_ADDR) {
                if n.has_status(ND_ST_CALLED) {
                    return Err(ONIGERR_PARSER_BUG);
                }
                // A called node without an address, e.g. /((|a\g<1>)(.){0}){0}\g<3>/: group 1
                // is not called but is compiled because group 3 is referred from outside.
                continue;
            }
            if let BagType::Memory { called_addr, .. } = n.bag().bag {
                self.re.ops[at] = Op::Call {
                    addr: called_addr as usize,
                };
            }
        }
        Ok(())
    }

    /// `compile_quant_body_with_empty_check`.
    fn compile_quant_body_with_empty_check(&mut self, node: NodeId) -> Result<(), i32> {
        let body = self.body(node)?;
        let emptiness = self.env.tree[node].quant().emptiness;
        let mem = self.re.num_empty_check;

        if emptiness != BodyEmptyType::IsNotEmpty {
            self.add_op(|| Op::EmptyCheckStart { mem });
            self.re.num_empty_check += 1;
        }

        self.compile_tree(body)?;
        if emptiness != BodyEmptyType::IsNotEmpty {
            self.add_empty_check_end(node, mem);
        }
        Ok(())
    }

    /// What ends the check of `compile_quant_body_with_empty_check`, if there is one.
    #[inline(never)]
    fn add_empty_check_end(&mut self, node: NodeId, mem: i32) {
        let n = &self.env.tree[node];
        let empty_status_mem = n.quant().empty_status_mem;
        let op = match n.quant().emptiness {
            BodyEmptyType::IsNotEmpty => return,
            BodyEmptyType::MayBeEmpty => Op::EmptyCheckEnd { mem },
            BodyEmptyType::MayBeEmptyMem => {
                if n.has_status(ND_ST_EMPTY_STATUS_CHECK) && empty_status_mem != 0 {
                    Op::EmptyCheckEndMemst {
                        mem,
                        empty_status_mem,
                    }
                } else {
                    Op::EmptyCheckEnd { mem }
                }
            }
            BodyEmptyType::MayBeEmptyRec => Op::EmptyCheckEndMemstPush {
                mem,
                empty_status_mem,
            },
        };
        self.add_op(|| op);
    }

    /// The first byte of a head literal.
    fn first_byte(&self, node: NodeId) -> u8 {
        match &self.env.tree[node].kind {
            NodeKind::String(s) => s.s.first().copied().unwrap_or(0),
            _ => 0,
        }
    }

    /// `compile_quantifier_node`.
    fn compile_quantifier(&mut self, node: NodeId) -> Result<(), i32> {
        let body = self.body(node)?;
        let tlen = self.compile_length_tree(body)?;
        match self.quantifier_plan(node, body, tlen) {
            Plan::Nothing => Ok(()),
            Plan::AnyCharStar => self.compile_anychar_star(node, body),
            Plan::Loop => self.compile_loop(node, body, tlen),
            Plan::Zero => {
                if self.env.tree[node].quant().include_referred != 0 {
                    // /(?<n>..){0}/
                    self.add_jump(tlen.wrapping_add(1));
                    self.compile_tree(body)
                } else {
                    Ok(())
                }
            }
            Plan::Expand => self.compile_expanded(node, body, tlen),
            Plan::LazyOption => {
                self.add_push(2);
                self.add_jump(tlen.wrapping_add(1));
                self.compile_tree(body)
            }
            Plan::Range => self.compile_range_repeat(node, tlen),
        }
    }

    fn compile_anychar_star(&mut self, node: NodeId, body: NodeId) -> Result<(), i32> {
        let q = self.env.tree[node].quant();
        let (lower, next_head_exact) = (q.lower, q.next_head_exact);
        self.compile_tree_n_times(body, lower)?;
        let ml = self.env.tree[body].has_status(ND_ST_MULTILINE);
        let op = match next_head_exact {
            Some(n) => {
                let c = self.first_byte(n);
                if ml {
                    Op::AnyCharMlStarPeekNext { c }
                } else {
                    Op::AnyCharStarPeekNext { c }
                }
            }
            None if ml => {
                self.codegen_flags |= HAS_SPECIALIZABLE;
                Op::AnyCharMlStar {
                    follow: Follow::default(),
                }
            }
            None => {
                self.codegen_flags |= HAS_SPECIALIZABLE;
                Op::AnyCharStar {
                    follow: Follow::default(),
                }
            }
        };
        self.add_op(|| op);
        Ok(())
    }

    fn compile_loop(&mut self, node: NodeId, body: NodeId, tlen: i32) -> Result<(), i32> {
        let q = self.env.tree[node].quant();
        let (lower, greedy, head_exact, next_head_exact) =
            (q.lower, q.greedy, q.head_exact, q.next_head_exact);
        let mod_tlen = if q.emptiness != BodyEmptyType::IsNotEmpty {
            tlen.wrapping_add(2)
        } else {
            tlen
        };

        if lower == 1 && tlen > QUANTIFIER_EXPAND_LIMIT_SIZE as i32 {
            self.add_jump(2);
        } else {
            self.compile_tree_n_times(body, lower)?;
        }

        if greedy {
            let addr = mod_tlen.wrapping_add(2);
            self.add_loop_push(addr, head_exact, next_head_exact);
            self.compile_quant_body_with_empty_check(node)?;
            self.add_jump(mod_tlen.wrapping_add(1).wrapping_neg());
        } else {
            self.add_jump(mod_tlen.wrapping_add(1));
            self.compile_quant_body_with_empty_check(node)?;
            self.add_push(mod_tlen.wrapping_neg());
        }
        Ok(())
    }

    fn compile_expanded(&mut self, node: NodeId, body: NodeId, tlen: i32) -> Result<(), i32> {
        let q = self.env.tree[node].quant();
        let (lower, n) = (q.lower, q.upper - q.lower);
        self.compile_tree_n_times(body, lower)?;
        for i in 0..n {
            let addr = positive_int_multiply(n - i, tlen.wrapping_add(1))
                .ok_or(ONIGERR_TOO_BIG_NUMBER_FOR_REPEAT_RANGE)?;
            self.add_push(addr);
            self.compile_tree(body)?;
        }
        Ok(())
    }

    /// `compile_range_repeat_node`.
    fn compile_range_repeat(&mut self, node: NodeId, tlen: i32) -> Result<(), i32> {
        let q = self.env.tree[node].quant();
        let (lower, upper, greedy) = (q.lower, q.upper, q.greedy);
        let mod_tlen = if q.emptiness != BodyEmptyType::IsNotEmpty {
            tlen.wrapping_add(2)
        } else {
            tlen
        };

        let id = self.re.num_repeat;
        self.re.num_repeat += 1;
        let addr = mod_tlen.wrapping_add(2);
        if greedy {
            self.codegen_flags |= HAS_SPECIALIZABLE;
        }
        self.add_op(|| {
            if greedy {
                Op::Repeat { id, addr }
            } else {
                Op::RepeatNg { id, addr }
            }
        });
        self.re.repeat_range.push(RepeatRange {
            lower,
            upper: if upper == INFINITE_REPEAT {
                0x7fff_ffff
            } else {
                upper
            },
            pcode: self.re.ops.len(),
        });

        self.compile_quant_body_with_empty_check(node)?;
        self.add_op(|| {
            if greedy {
                Op::RepeatInc { id }
            } else {
                Op::RepeatIncNg { id }
            }
        });
        Ok(())
    }

    fn compile_bag(&mut self, node: NodeId) -> Result<(), i32> {
        match self.env.tree[node].bag().bag {
            BagType::Memory { regnum, .. } => self.compile_bag_memory(node, regnum),
            BagType::Option { .. } => {
                let body = self.body(node)?;
                self.compile_tree(body)
            }
            BagType::StopBacktrack => self.compile_stop_backtrack(node),
            BagType::IfElse { then, els } => self.compile_if_else(node, then, els),
        }
    }

    /// `compile_bag_memory_node`.
    fn compile_bag_memory(&mut self, node: NodeId, regnum: i32) -> Result<(), i32> {
        let body = self.body(node)?;
        let called = self.env.tree[node].has_status(ND_ST_CALLED);
        if called {
            let addr = self.re.ops.len() + 2;
            if let BagType::Memory { called_addr, .. } = &mut self.env.tree[node].bag_mut().bag {
                *called_addr = addr as i32;
            }
            self.env.tree[node].status |= ND_ST_FIXED_ADDR;
            self.add_op(|| Op::Call { addr });

            let len = self.compile_length_tree(body).unwrap_or_else(|e| e);
            if regnum == 0 {
                self.add_jump(len.wrapping_add(2));
                self.compile_tree(body)?;
                self.add_op(|| Op::Return);
                return Ok(());
            }
            // MEM_START, the body, MEM_END and RETURN
            self.add_jump(len.wrapping_add(4));
        }

        let push = mem_status_at0(self.re.push_mem_start, regnum);
        self.add_op(|| {
            if push {
                Op::MemStartPush { num: regnum }
            } else {
                Op::MemStart { num: regnum }
            }
        });

        self.compile_tree(body)?;

        let recursion = self.env.tree[node].has_status(ND_ST_RECURSION);
        let push = mem_status_at0(self.re.push_mem_end, regnum);
        let num = regnum;
        let next = Next::default();
        self.add_op(|| match (push, recursion) {
            (true, true) => Op::MemEndPushRec { num },
            (true, false) => Op::MemEndPush { num, next },
            (false, true) => Op::MemEndRec { num },
            (false, false) => Op::MemEnd { num, next },
        });
        if self.env.tree[node].has_status(ND_ST_CALLED) {
            self.add_op(|| Op::Return);
        }
        Ok(())
    }

    fn compile_stop_backtrack(&mut self, node: NodeId) -> Result<(), i32> {
        if self.env.tree[node].has_status(ND_ST_STRICT_REAL_REPEAT) {
            let quant = self.body(node)?;
            let body = self.body(quant)?;
            let lower = self.env.tree[quant].quant().lower;
            self.compile_tree_n_times(body, lower)?;
            let len = self.compile_length_tree(body)?;

            self.add_push(len.wrapping_add(3));
            self.compile_tree(body)?;
            // A 1-op `takes_one` possessive loop `[Push, body, Pop, Jump(-3)]` is fused into
            // `PushPopLoop` and does not need `HAS_POP` scanning in `Program::specialize`.
            if len == 1 && self.re.ops.last().is_some_and(super::fuse::takes_one) {
                self.add_op(|| Op::Pop);
            } else {
                self.add_pop();
            }
            self.add_jump(len.wrapping_add(2).wrapping_neg());
        } else {
            let body = self.body(node)?;
            let id = self.env.id_entry();
            self.add_mark(id, false);
            self.compile_tree(body)?;
            self.add_cut_to_mark(id, false);
        }
        Ok(())
    }

    fn compile_if_else(
        &mut self,
        node: NodeId,
        then: Option<NodeId>,
        els: Option<NodeId>,
    ) -> Result<(), i32> {
        let cond = self.body(node)?;
        let id = self.env.id_entry();

        self.add_mark(id, false);

        let cond_len = self.compile_length_tree(cond)?;
        let then_len = match then {
            Some(then) => self.compile_length_tree(then)?,
            None => 0,
        };
        self.add_push(cond_len.wrapping_add(then_len).wrapping_add(3));

        self.compile_tree(cond)?;
        self.add_cut_to_mark(id, false);

        if let Some(then) = then {
            self.compile_tree(then)?;
        }

        let else_len = match els {
            Some(els) => self.compile_length_tree(els)?,
            None => 0,
        };
        self.add_jump(else_len.wrapping_add(2));
        self.add_cut_to_mark(id, false);

        if let Some(els) = els {
            self.compile_tree(els)?;
        }
        Ok(())
    }

    /// `compile_anchor_node`.
    fn compile_anchor(&mut self, node: NodeId) -> Result<(), i32> {
        let a = self.env.tree[node].anchor();
        let (anchor_type, mode) = (a.anchor_type, a.ascii_mode);
        let op = match anchor_type {
            ANCR_BEGIN_BUF => Op::BeginBuf,
            ANCR_END_BUF => Op::EndBuf,
            ANCR_BEGIN_LINE => Op::BeginLine,
            ANCR_END_LINE => Op::EndLine,
            ANCR_SEMI_END_BUF => Op::SemiEndBuf,
            ANCR_BEGIN_POSITION => Op::CheckPosition {
                kind: CheckPositionType::SearchStart,
            },
            ANCR_WORD_BOUNDARY => Op::WordBoundary { mode },
            ANCR_NO_WORD_BOUNDARY => Op::NoWordBoundary { mode },
            ANCR_WORD_BEGIN => Op::WordBegin { mode },
            ANCR_WORD_END => Op::WordEnd { mode },
            ANCR_TEXT_SEGMENT_BOUNDARY | ANCR_NO_TEXT_SEGMENT_BOUNDARY => Op::TextSegmentBoundary {
                kind: if self.env.tree[node].has_status(ND_ST_TEXT_SEGMENT_WORD) {
                    TextSegmentBoundaryType::Word
                } else {
                    TextSegmentBoundaryType::ExtendedGraphemeCluster
                },
                not: anchor_type == ANCR_NO_TEXT_SEGMENT_BOUNDARY,
            },
            ANCR_PREC_READ => return self.compile_prec_read(node),
            ANCR_PREC_READ_NOT => return self.compile_prec_read_not(node),
            ANCR_LOOK_BEHIND => return self.compile_look_behind(node),
            ANCR_LOOK_BEHIND_NOT => return self.compile_look_behind_not(node),
            _ => return Err(ONIGERR_TYPE_BUG),
        };
        self.add_op(|| op);
        Ok(())
    }

    fn compile_prec_read(&mut self, node: NodeId) -> Result<(), i32> {
        let body = self.body(node)?;
        let id = self.env.id_entry();
        self.add_mark(id, true);
        self.compile_tree(body)?;
        self.add_cut_to_mark(id, true);
        Ok(())
    }

    fn compile_prec_read_not(&mut self, node: NodeId) -> Result<(), i32> {
        let body = self.body(node)?;
        let len = self.compile_length_tree(body)?;
        let id = self.env.id_entry();
        self.add_push(len.wrapping_add(5));
        self.add_mark(id, false);
        self.compile_tree(body)?;
        self.add_op(|| Op::PopToMark { id });
        self.add_pop();
        self.add_op(|| Op::Fail);
        Ok(())
    }

    fn save_right_range(&mut self) -> i32 {
        let id = self.env.id_entry();
        self.add_op(|| Op::SaveVal {
            kind: SAVE_RIGHT_RANGE,
            id,
        });
        id
    }

    fn update_var(&mut self, kind: i32, id: i32, clear: bool) {
        self.add_op(|| Op::UpdateVar { kind, id, clear });
    }

    fn restore_right_range(&mut self, id: i32, clear: bool) {
        self.update_var(UPDATE_VAR_RIGHT_RANGE_FROM_STACK, id, clear);
    }

    /// `OP_MOVE` back over the lead node, then the lead node.
    fn compile_lead_node(&mut self, lead: NodeId) -> Result<(), i32> {
        let mut ci = MinMaxCharLen::default();
        self.node_char_len(lead, &mut ci)?;
        self.add_op(|| Op::Move {
            n: (ci.min as i32).wrapping_neg(),
        });
        self.compile_tree(lead)
    }

    /// `OP_STEP_BACK_START` and `OP_STEP_BACK_NEXT` of a variable length look-behind.
    fn step_back_range(&mut self, min: OnigLen, max: OnigLen) {
        let remaining = if max != INFINITE_LEN {
            max.wrapping_sub(min)
        } else {
            INFINITE_LEN
        };
        self.add_op(|| Op::StepBackStart {
            initial: min,
            remaining,
            addr: 2,
        });
        self.add_op(|| Op::StepBackNext);
    }

    fn compile_look_behind(&mut self, node: NodeId) -> Result<(), i32> {
        let a = self.env.tree[node].anchor();
        let (min, max, lead) = (a.char_min_len, a.char_max_len, a.lead_node);
        let body = self.body(node)?;

        if min == max {
            let id = self.env.id_entry();
            self.add_mark(id, false);
            self.add_op(|| Op::StepBackStart {
                initial: min,
                remaining: 0,
                addr: 1,
            });
            self.compile_tree(body)?;
            self.add_cut_to_mark(id, false);
            return Ok(());
        }

        if let Some(lead) = lead {
            self.compile_lead_node(lead)?;
        }
        let mid1 = self.save_right_range();
        self.update_var(UPDATE_VAR_RIGHT_RANGE_TO_S, 0, false);
        let mid2 = self.env.id_entry();
        self.add_mark(mid2, false);
        self.add_push(2);
        self.add_jump(3);
        self.restore_right_range(mid1, false);
        self.add_op(|| Op::Fail);

        let stopper = self.env.flags & PE_FLAG_HAS_ABSENT_STOPPER != 0;
        let mid3 = stopper.then(|| self.save_right_range());

        self.step_back_range(min, max);
        self.compile_tree(body)?;
        if let Some(mid3) = mid3 {
            self.restore_right_range(mid3, false);
        }
        self.add_op(|| Op::CheckPosition {
            kind: CheckPositionType::CurrentRightRange,
        });
        self.add_cut_to_mark(mid2, false);
        self.restore_right_range(mid1, true);
        Ok(())
    }

    fn compile_look_behind_not(&mut self, node: NodeId) -> Result<(), i32> {
        let a = self.env.tree[node].anchor();
        let (min, max, lead) = (a.char_min_len, a.char_max_len, a.lead_node);
        let body = self.body(node)?;
        let len = self.compile_length_tree(body).unwrap_or_else(|e| e);

        if min == max {
            let id = self.env.id_entry();
            self.add_mark(id, false);
            self.add_push(len.wrapping_add(4));
            self.add_op(|| Op::StepBackStart {
                initial: min,
                remaining: 0,
                addr: 1,
            });
            self.compile_tree(body)?;
            self.add_op(|| Op::PopToMark { id });
            self.add_op(|| Op::Fail);
            self.add_pop();
            return Ok(());
        }

        let mid1 = self.save_right_range();
        self.update_var(UPDATE_VAR_RIGHT_RANGE_TO_S, 0, false);
        let mid2 = self.env.id_entry();
        self.add_mark(mid2, false);

        let stopper = self.env.flags & PE_FLAG_HAS_ABSENT_STOPPER != 0;
        let mut addr = len.wrapping_add(8);
        if stopper {
            addr = addr.wrapping_add(2);
        }
        if let Some(lead) = lead {
            let clen = self.compile_length_tree(lead).unwrap_or_else(|e| e);
            addr = addr.wrapping_add(clen.wrapping_add(1));
        }
        self.add_push(addr);

        if let Some(lead) = lead {
            self.compile_lead_node(lead)?;
        }
        let mid3 = stopper.then(|| self.save_right_range());

        self.step_back_range(min, max);
        self.compile_tree(body)?;
        if let Some(mid3) = mid3 {
            self.restore_right_range(mid3, false);
        }
        self.add_op(|| Op::CheckPosition {
            kind: CheckPositionType::CurrentRightRange,
        });
        self.add_op(|| Op::PopToMark { id: mid2 });
        self.restore_right_range(mid1, false);
        self.add_pop(); // pop save val
        self.add_op(|| Op::Fail);
        self.restore_right_range(mid1, false);
        self.add_pop(); // pop mark
        self.add_pop(); // pop save val
        Ok(())
    }

    /// `compile_gimmick_node`.
    fn compile_gimmick(&mut self, node: NodeId) {
        let g = *self.env.tree[node].gimmick();
        let op = match g.gimmick {
            GimmickType::Fail => Op::Fail,
            GimmickType::Save => Op::SaveVal {
                kind: g.detail_type,
                id: g.id,
            },
            GimmickType::UpdateVar => Op::UpdateVar {
                kind: g.detail_type,
                id: g.id,
                clear: false,
            },
            GimmickType::Callout => {
                if g.detail_type as u32 == ONIG_CALLOUT_OF_NAME {
                    Op::CalloutName {
                        num: g.num,
                        id: g.id,
                    }
                } else {
                    Op::CalloutContents { num: g.num }
                }
            }
        };
        self.add_op(|| op);
    }
}
