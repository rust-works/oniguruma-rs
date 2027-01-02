//! `tune_tree` of `regcomp.c` and the analyses it uses: lengths, head and tail literals,
//! automatic possessivation, look-behind checking and case-fold expansion.
//!
//! An `Err` of the tuning functions is C's non-zero `r`, which is not always negative: a
//! look-behind whose items are all removed makes it 1.

use super::passes::*;
use super::Tuner;
use crate::enc::{
    CaseFoldCodeItems, Encoding, OnigCaseFoldCodeItem, ONIGENC_GET_CASE_FOLD_CODES_MAX_NUM,
};
use crate::parse::*;
use crate::syntax::*;
use crate::types::*;

/// `CHAR_LEN_NORMAL`.
const CHAR_LEN_NORMAL: i32 = 0;
/// `CHAR_LEN_TOP_ALT_FIXED`.
const CHAR_LEN_TOP_ALT_FIXED: i32 = 1;

const EXPAND_STRING_MAX_LENGTH: i32 = 100;
const MAX_NEST_LEVEL_GET_TREE_TAIL_LITERAL: i32 = 16;

const ALLOWED_ANCHOR_IN_LB: u32 = ANCR_LOOK_BEHIND
    | ANCR_BEGIN_LINE
    | ANCR_END_LINE
    | ANCR_BEGIN_BUF
    | ANCR_BEGIN_POSITION
    | ANCR_WORD_BOUNDARY
    | ANCR_NO_WORD_BOUNDARY
    | ANCR_WORD_BEGIN
    | ANCR_WORD_END
    | ANCR_TEXT_SEGMENT_BOUNDARY
    | ANCR_NO_TEXT_SEGMENT_BOUNDARY;

const ALLOWED_ANCHOR_IN_LB_NOT: u32 = ALLOWED_ANCHOR_IN_LB | ANCR_LOOK_BEHIND_NOT;

/// `distance_add`.
pub(super) fn distance_add(d1: OnigLen, d2: OnigLen) -> OnigLen {
    if d1 == INFINITE_LEN || d2 == INFINITE_LEN {
        INFINITE_LEN
    } else {
        d1.saturating_add(d2)
    }
}

/// `distance_multiply`.
pub(super) fn distance_multiply(d: OnigLen, m: i32) -> OnigLen {
    if m == 0 {
        return 0;
    }
    let m = m as OnigLen;
    if d < INFINITE_LEN / m {
        d * m
    } else {
        INFINITE_LEN
    }
}

/// `MinMaxCharLen`.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct MinMaxCharLen {
    pub min: OnigLen,
    pub max: OnigLen,
    pub min_is_sure: bool,
}

impl MinMaxCharLen {
    fn fixed(&self) -> bool {
        self.min == self.max && self.min != INFINITE_LEN
    }

    fn set(&mut self, len: OnigLen) {
        *self = Self {
            min: len,
            max: len,
            min_is_sure: true,
        };
    }

    fn set_min_max(&mut self, min: OnigLen, max: OnigLen, min_is_sure: bool) {
        *self = Self {
            min,
            max,
            min_is_sure,
        };
    }

    fn add(&mut self, add: &Self) {
        self.min = distance_add(self.min, add.min);
        self.max = distance_add(self.max, add.max);
        self.min_is_sure = add.min_is_sure && self.min_is_sure;
    }

    fn multiply(&mut self, m: i32) {
        self.min = distance_multiply(self.min, m);
        self.max = distance_multiply(self.max, m);
    }

    fn repeat_range_multiply(&mut self, mlow: i32, mhigh: i32) {
        self.min = distance_multiply(self.min, mlow);
        self.max = if mhigh == INFINITE_REPEAT {
            INFINITE_LEN
        } else {
            distance_multiply(self.max, mhigh)
        };
    }

    fn alt_merge(&mut self, alt: &Self) {
        if self.min > alt.min {
            self.min = alt.min;
            self.min_is_sure = alt.min_is_sure;
        } else if self.min == alt.min && alt.min_is_sure {
            self.min_is_sure = true;
        }
        if self.max < alt.max {
            self.max = alt.max;
        }
    }
}

/// `ND_IS_REAL_IGNORECASE`.
pub(super) fn is_real_ignorecase(n: &Node) -> bool {
    n.has_status(ND_ST_IGNORECASE)
        && !matches!(&n.kind, NodeKind::String(s) if s.flag & ND_STRING_CRUDE != 0)
}

impl Tuner<'_, '_> {
    /// `node_char_len`.
    pub(super) fn node_char_len(
        &mut self,
        node: NodeId,
        ci: &mut MinMaxCharLen,
    ) -> Result<i32, i32> {
        self.node_char_len1(node, ci, 0)
    }

    fn node_char_len1(
        &mut self,
        node: NodeId,
        ci: &mut MinMaxCharLen,
        level: u32,
    ) -> Result<i32, i32> {
        let level = level + 1;
        match &self.env.tree[node].kind {
            NodeKind::List(_) => return self.node_char_len_list(node, ci, level),
            NodeKind::Alt(_) => return self.node_char_len_alt(node, ci, level),
            NodeKind::String(s) => {
                if is_real_ignorecase(&self.env.tree[node])
                    && self.env.case_fold_flag & ONIGENC_CASE_FOLD_ASCII_ONLY == 0
                {
                    // ex. /(?i)(?<=\1)(a)/
                    return Err(ONIGERR_INVALID_LOOK_BEHIND_PATTERN);
                }
                let enc = self.reg.enc;
                let mut p = 0;
                let mut clen = 0;
                while p < s.s.len() {
                    p += enc.mbc_enc_len(&s.s, p);
                    clen = distance_add(clen, 1);
                }
                ci.set(clen);
            }
            NodeKind::Quant(q) => {
                let (lower, upper) = (q.lower, q.upper);
                if lower == upper && upper == 0 {
                    ci.set(0);
                } else {
                    let body = self.body(node)?;
                    let r = self.node_char_len1(body, ci, level)?;
                    if lower == upper {
                        ci.multiply(lower);
                    } else {
                        ci.repeat_range_multiply(lower, upper);
                    }
                    return Ok(r);
                }
            }
            NodeKind::Call(_) => {
                if self.env.tree[node].has_status(ND_ST_RECURSION) {
                    ci.set_min_max(0, INFINITE_LEN, false);
                } else {
                    let body = self.body(node)?;
                    return self.node_char_len1(body, ci, level);
                }
            }
            NodeKind::Ctype(_) | NodeKind::CClass(_) => ci.set(1),
            NodeKind::Bag(_) => return self.node_char_len_bag(node, ci, level),
            NodeKind::Gimmick(_) => ci.set(0),
            NodeKind::Anchor(_) => {
                // can't optimize look-behind if anchor exists.
                ci.set_min_max(0, 0, false);
            }
            NodeKind::BackRef(_) => return self.node_char_len_backref(node, ci, level),
        }
        Ok(CHAR_LEN_NORMAL)
    }

    fn node_char_len_list(
        &mut self,
        node: NodeId,
        ci: &mut MinMaxCharLen,
        level: u32,
    ) -> Result<i32, i32> {
        let mut r = CHAR_LEN_NORMAL;
        let mut first = true;
        let mut tci = MinMaxCharLen::default();
        let mut next = Some(node);
        while let Some(n) = next {
            let c = self.env.tree[n].cons();
            r = self.node_char_len1(c.car, &mut tci, level)?;
            if first {
                *ci = tci;
                first = false;
            } else {
                ci.add(&tci);
            }
            next = c.cdr;
        }
        Ok(r)
    }

    fn node_char_len_alt(
        &mut self,
        node: NodeId,
        ci: &mut MinMaxCharLen,
        level: u32,
    ) -> Result<i32, i32> {
        let c = self.env.tree[node].cons();
        self.node_char_len1(c.car, ci, level)?;

        let mut fixed = true;
        let mut tci = MinMaxCharLen::default();
        let mut next = c.cdr;
        while let Some(n) = next {
            let c = self.env.tree[n].cons();
            self.node_char_len1(c.car, &mut tci, level)?;
            if !tci.fixed() {
                fixed = false;
            }
            ci.alt_merge(&tci);
            next = c.cdr;
        }

        if !ci.fixed() && fixed && level == 1 {
            return Ok(CHAR_LEN_TOP_ALT_FIXED);
        }
        Ok(CHAR_LEN_NORMAL)
    }

    fn node_char_len_bag(
        &mut self,
        node: NodeId,
        ci: &mut MinMaxCharLen,
        level: u32,
    ) -> Result<i32, i32> {
        let body = self.body(node)?;
        if memory_regnum(&self.env.tree[node]).is_some() {
            let n = &self.env.tree[node];
            if n.has_status(ND_ST_FIXED_CLEN) {
                let b = n.bag();
                ci.set_min_max(
                    b.min_char_len,
                    b.max_char_len,
                    n.has_status(ND_ST_FIXED_CLEN_MIN_SURE),
                );
            } else if n.has_status(ND_ST_MARK1) {
                ci.set_min_max(0, INFINITE_LEN, false);
            } else {
                self.env.tree[node].status |= ND_ST_MARK1;
                let r = self.node_char_len1(body, ci, level);
                self.env.tree[node].status &= !ND_ST_MARK1;
                r?;

                let b = self.env.tree[node].bag_mut();
                b.min_char_len = ci.min;
                b.max_char_len = ci.max;
                self.env.tree[node].status |= ND_ST_FIXED_CLEN;
                if ci.min_is_sure {
                    self.env.tree[node].status |= ND_ST_FIXED_CLEN_MIN_SURE;
                }
            }
            // can't optimize look-behind if capture exists.
            ci.min_is_sure = false;
            // C keeps the result of the body, which cannot be TOP_ALT_FIXED below level 1.
            return Ok(CHAR_LEN_NORMAL);
        }

        let Some((then, els)) = if_else_parts(&self.env.tree[node]) else {
            return self.node_char_len1(body, ci, level);
        };

        let mut r = self.node_char_len1(body, ci, level)?;
        if let Some(then) = then {
            let mut tci = MinMaxCharLen::default();
            r = self.node_char_len1(then, &mut tci, level)?;
            ci.add(&tci);
        }
        let mut eci = MinMaxCharLen::default();
        match els {
            Some(els) => r = self.node_char_len1(els, &mut eci, level)?,
            None => eci.set(0),
        }
        ci.alt_merge(&eci);
        Ok(r)
    }

    fn node_char_len_backref(
        &mut self,
        node: NodeId,
        ci: &mut MinMaxCharLen,
        level: u32,
    ) -> Result<i32, i32> {
        let n = &self.env.tree[node];
        if n.has_status(ND_ST_CHECKER) {
            ci.set_min_max(0, 0, false);
            return Ok(CHAR_LEN_NORMAL);
        }
        if n.has_status(ND_ST_RECURSION) {
            if n.has_status(ND_ST_NEST_LEVEL) {
                ci.set_min_max(0, INFINITE_LEN, false);
            } else {
                ci.set_min_max(0, 0, false);
            }
            return Ok(CHAR_LEN_NORMAL);
        }

        let back = n
            .backref()
            .backs
            .first()
            .copied()
            .ok_or(ONIGERR_PARSER_BUG)?;
        let mem = self.mem_node(back)?;
        let mut r = self.node_char_len1(mem, ci, level)?;
        if !ci.fixed() {
            ci.min_is_sure = false;
        }

        for i in 1..self.env.tree[node].backref().backs.len() {
            let back = self.env.tree[node].backref().backs[i];
            let mem = self.mem_node(back)?;
            let mut tci = MinMaxCharLen::default();
            r = self.node_char_len1(mem, &mut tci, level)?;
            if !tci.fixed() {
                tci.min_is_sure = false;
            }
            ci.alt_merge(&tci);
        }
        Ok(r)
    }

    /// `node_min_byte_len`. Inlined only where that does not add to the native stack for each level.
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn node_min_byte_len(&mut self, node: NodeId) -> OnigLen {
        match &self.env.tree[node].kind {
            NodeKind::String(s) => s.s.len() as OnigLen,
            NodeKind::Ctype(_) | NodeKind::CClass(_) => self.env.enc.min_enc_len() as OnigLen,
            _ => self.node_min_byte_len_below(node),
        }
    }

    fn node_min_byte_len_below(&mut self, node: NodeId) -> OnigLen {
        let mut len: OnigLen = 0;
        match &self.env.tree[node].kind {
            NodeKind::BackRef(br) => {
                let n = &self.env.tree[node];
                if !n.has_status(ND_ST_CHECKER) && !n.has_status(ND_ST_RECURSION) {
                    for i in 0..br.backs.len() {
                        let back = self.env.tree[node].backref().backs[i];
                        let Ok(mem) = self.mem_node(back) else {
                            continue;
                        };
                        let tmin = self.node_min_byte_len(mem);
                        if i == 0 || len > tmin {
                            len = tmin;
                        }
                    }
                }
            }
            NodeKind::Call(c) => {
                if let Some(t) = c.body {
                    let n = &self.env.tree[t];
                    len = if n.has_status(ND_ST_FIXED_MIN) {
                        n.bag().min_len
                    } else {
                        self.node_min_byte_len(t)
                    };
                }
            }
            NodeKind::List(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    let tmin = self.node_min_byte_len(c.car);
                    len = distance_add(len, tmin);
                    next = c.cdr;
                }
            }
            NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    let tmin = self.node_min_byte_len(c.car);
                    if n == node || len > tmin {
                        len = tmin;
                    }
                    next = c.cdr;
                }
            }
            NodeKind::Quant(q) => {
                let (lower, body) = (q.lower, q.body);
                if let (true, Some(body)) = (lower > 0, body) {
                    len = self.node_min_byte_len(body);
                    len = distance_multiply(len, lower);
                }
            }
            NodeKind::Bag(_) => len = self.node_min_byte_len_bag(node),
            NodeKind::Gimmick(g) if g.gimmick == GimmickType::Fail => len = INFINITE_LEN,
            // and strings and classes, which don't come here
            _ => {}
        }
        len
    }

    fn node_min_byte_len_bag(&mut self, node: NodeId) -> OnigLen {
        let Some(body) = self.env.tree[node].body() else {
            return 0;
        };
        let n = &self.env.tree[node];
        if memory_regnum(n).is_some() {
            if n.has_status(ND_ST_FIXED_MIN) {
                return n.bag().min_len;
            }
            if n.has_status(ND_ST_MARK1) {
                return 0; // recursive
            }
            self.env.tree[node].status |= ND_ST_MARK1;
            let len = self.node_min_byte_len(body);
            self.env.tree[node].status &= !ND_ST_MARK1;

            self.env.tree[node].bag_mut().min_len = len;
            self.env.tree[node].status |= ND_ST_FIXED_MIN;
            return len;
        }

        let Some((then, els)) = if_else_parts(n) else {
            return self.node_min_byte_len(body);
        };
        let mut len = self.node_min_byte_len(body);
        if let Some(then) = then {
            // unsigned and unchecked in C
            len = len.wrapping_add(self.node_min_byte_len(then));
        }
        let elen = match els {
            Some(els) => self.node_min_byte_len(els),
            None => 0,
        };
        len.min(elen)
    }

    /// `is_strict_real_node`.
    pub(super) fn is_strict_real_node(&self, node: NodeId) -> bool {
        match &self.env.tree[node].kind {
            NodeKind::String(s) => !s.s.is_empty(),
            NodeKind::CClass(_) | NodeKind::Ctype(_) => true,
            _ => false,
        }
    }

    /// `is_exclusive`: no text can start both `x` and `y`.
    fn is_exclusive(&self, mut x: NodeId, mut y: NodeId) -> bool {
        let enc = self.reg.enc;
        loop {
            let (xn, yn) = (&self.env.tree[x].kind, &self.env.tree[y].kind);
            match (xn, yn) {
                (NodeKind::Ctype(xc), _) => {
                    if xc.ctype == CTYPE_ANYCHAR
                        || matches!(yn, NodeKind::Ctype(c) if c.ctype == CTYPE_ANYCHAR)
                    {
                        return false;
                    }
                    match yn {
                        NodeKind::Ctype(yc) => {
                            return yc.ctype == xc.ctype
                                && yc.not != xc.not
                                && yc.ascii_mode == xc.ascii_mode;
                        }
                        NodeKind::CClass(_) | NodeKind::String(_) => {}
                        _ => return false,
                    }
                }
                (NodeKind::CClass(xc), NodeKind::Ctype(yc)) => {
                    return ctype_cclass_exclusive(enc, yc, xc);
                }
                (NodeKind::CClass(xc), NodeKind::CClass(yc)) => return cclass_exclusive(xc, yc),
                (NodeKind::CClass(_), NodeKind::String(_)) => {}
                (NodeKind::String(xs), _) => return string_exclusive(enc, &xs.s, yn),
                _ => return false,
            }
            core::mem::swap(&mut x, &mut y);
        }
    }

    /// `get_tree_head_literal`: the node every match of `node` starts with. With `exact`, only a
    /// string that matches itself.
    pub(super) fn get_tree_head_literal(&self, node: NodeId, exact: bool) -> Option<NodeId> {
        let n = &self.env.tree[node];
        match &n.kind {
            NodeKind::Ctype(c) => (c.ctype != CTYPE_ANYCHAR && !exact).then_some(node),
            NodeKind::CClass(_) => (!exact).then_some(node),
            NodeKind::List(c) => self.get_tree_head_literal(c.car, exact),
            NodeKind::String(s) => {
                (!s.s.is_empty() && (!exact || !is_real_ignorecase(n))).then_some(node)
            }
            NodeKind::Quant(q) => {
                if q.lower > 0 {
                    q.head_exact
                        .or_else(|| self.get_tree_head_literal(q.body?, exact))
                } else {
                    None
                }
            }
            NodeKind::Bag(b) => match b.bag {
                BagType::Option { .. } | BagType::Memory { .. } | BagType::StopBacktrack => {
                    self.get_tree_head_literal(b.body?, exact)
                }
                BagType::IfElse { .. } => None,
            },
            NodeKind::Anchor(a) => {
                if a.anchor_type == ANCR_PREC_READ {
                    self.get_tree_head_literal(a.body?, exact)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// `get_tree_tail_literal`: `Ok` is `GET_VALUE_FOUND` with the node, `Err(true)` is
    /// `GET_VALUE_IGNORE` and `Err(false)` is `GET_VALUE_NONE`.
    fn get_tree_tail_literal(&mut self, node: NodeId, nest_level: i32) -> Result<NodeId, bool> {
        let nest_level = nest_level + 1;
        if nest_level >= MAX_NEST_LEVEL_GET_TREE_TAIL_LITERAL {
            return Err(false);
        }

        let n = &self.env.tree[node];
        match &n.kind {
            NodeKind::List(c) => {
                let c = *c;
                match c.cdr {
                    None => self.get_tree_tail_literal(c.car, nest_level),
                    Some(cdr) => match self.get_tree_tail_literal(cdr, nest_level) {
                        Err(true) => self.get_tree_tail_literal(c.car, nest_level),
                        r => r,
                    },
                }
            }
            NodeKind::Call(c) => match c.body {
                Some(body) => self.get_tree_tail_literal(body, nest_level),
                None => Err(false),
            },
            NodeKind::Ctype(c) => {
                if c.ctype == CTYPE_ANYCHAR {
                    Err(false)
                } else {
                    Ok(node)
                }
            }
            NodeKind::CClass(_) => Ok(node),
            NodeKind::String(s) => {
                if s.s.is_empty() {
                    Err(true)
                } else if is_real_ignorecase(n) {
                    Err(false)
                } else {
                    Ok(node)
                }
            }
            NodeKind::Quant(q) => match (q.lower, q.body) {
                (0, _) | (_, None) => Err(false),
                (_, Some(body)) => self.get_tree_tail_literal(body, nest_level),
            },
            NodeKind::Bag(b) => {
                let Some(body) = b.body else {
                    return Err(false);
                };
                if matches!(b.bag, BagType::Memory { .. }) {
                    if n.has_status(ND_ST_MARK1) {
                        return Err(false);
                    }
                    self.env.tree[node].status |= ND_ST_MARK1;
                    let r = self.get_tree_tail_literal(body, nest_level);
                    self.env.tree[node].status &= !ND_ST_MARK1;
                    r
                } else {
                    self.get_tree_tail_literal(body, nest_level)
                }
            }
            NodeKind::Anchor(_) | NodeKind::Gimmick(_) => Err(true),
            NodeKind::Alt(_) | NodeKind::BackRef(_) => Err(false),
        }
    }

    /// `check_called_node_in_look_behind`.
    fn check_called_node_in_look_behind(&mut self, node: NodeId) -> bool {
        match &self.env.tree[node].kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    if self.check_called_node_in_look_behind(c.car) {
                        return true;
                    }
                    next = c.cdr;
                }
                false
            }
            NodeKind::Quant(q) => match q.body {
                Some(body) => self.check_called_node_in_look_behind(body),
                None => false,
            },
            NodeKind::Bag(b) => {
                let Some(body) = b.body else {
                    return false;
                };
                if matches!(b.bag, BagType::Memory { .. }) {
                    if self.env.tree[node].has_status(ND_ST_MARK1) {
                        return false;
                    }
                    self.env.tree[node].status |= ND_ST_MARK1;
                    let r = self.check_called_node_in_look_behind(body);
                    self.env.tree[node].status &= !ND_ST_MARK1;
                    r
                } else {
                    if self.check_called_node_in_look_behind(body) {
                        return true;
                    }
                    let (then, els) = if_else_parts(&self.env.tree[node]).unwrap_or_default();
                    then.is_some_and(|t| self.check_called_node_in_look_behind(t))
                        || els.is_some_and(|e| self.check_called_node_in_look_behind(e))
                }
            }
            NodeKind::Anchor(a) => match a.body {
                Some(body) => self.check_called_node_in_look_behind(body),
                None => false,
            },
            NodeKind::Gimmick(_) => self.env.tree[node].has_status(ND_ST_ABSENT_WITH_SIDE_EFFECTS),
            _ => false,
        }
    }

    /// `check_node_in_look_behind`: true if the node may not be in a look-behind.
    fn check_node_in_look_behind(&mut self, node: NodeId, not: bool, used: &mut bool) -> bool {
        match &self.env.tree[node].kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    if self.check_node_in_look_behind(c.car, not, used) {
                        return true;
                    }
                    next = c.cdr;
                }
                false
            }
            NodeKind::Quant(q) => match q.body {
                Some(body) => self.check_node_in_look_behind(body, not, used),
                None => false,
            },
            NodeKind::Bag(_) => self.check_bag_in_look_behind(node, not, used),
            NodeKind::Anchor(a) => {
                let mask = if not {
                    ALLOWED_ANCHOR_IN_LB_NOT
                } else {
                    ALLOWED_ANCHOR_IN_LB
                };
                if a.anchor_type & mask == 0 {
                    return true;
                }
                match a.body {
                    Some(body) => self.check_node_in_look_behind(body, not, used),
                    None => false,
                }
            }
            NodeKind::Gimmick(g) => {
                if self.env.tree[node].has_status(ND_ST_ABSENT_WITH_SIDE_EFFECTS) {
                    return true;
                }
                if g.gimmick == GimmickType::Save && g.detail_type == SAVE_KEEP {
                    *used = true;
                }
                false
            }
            NodeKind::Call(c) => {
                if self.env.tree[node].has_status(ND_ST_RECURSION) {
                    *used = true;
                    false
                } else {
                    match c.body {
                        Some(body) => self.check_called_node_in_look_behind(body),
                        None => false,
                    }
                }
            }
            _ => false,
        }
    }

    fn check_bag_in_look_behind(&mut self, node: NodeId, not: bool, used: &mut bool) -> bool {
        let is_memory = memory_regnum(&self.env.tree[node]).is_some();
        if not && is_memory {
            return true;
        }
        let Some(body) = self.env.tree[node].body() else {
            return false;
        };
        if self.check_node_in_look_behind(body, not, used) {
            return true;
        }
        if is_memory {
            if self.env.tree[node].has_status(ND_ST_BACKREF | ND_ST_CALLED | ND_ST_REFERENCED) {
                *used = true;
            }
            false
        } else if let Some((then, els)) = if_else_parts(&self.env.tree[node]) {
            then.is_some_and(|t| self.check_node_in_look_behind(t, not, used))
                || els.is_some_and(|e| self.check_node_in_look_behind(e, not, used))
        } else {
            false
        }
    }

    /// `divide_look_behind_alternatives`: `(?<=A|B)` => `(?<=A)|(?<=B)` and `(?<!A|B)` =>
    /// `(?<!A)(?<!B)`.
    fn divide_look_behind_alternatives(&mut self, node: NodeId) -> Result<(), i32> {
        let anchor_type = self.env.tree[node].anchor().anchor_type;
        let head = self.body(node)?;
        let np = self.env.tree[head].cons().car;
        self.env.tree.swap(node, head);
        self.env.tree[node].cons_mut().car = head;
        self.env.tree[head].set_body(Some(np));

        let mut next = self.env.tree[node].cons().cdr;
        while let Some(np) = next {
            let insert_node = self.env.tree.onig_node_copy(head)?;
            let car = self.env.tree[np].cons().car;
            self.env.tree[insert_node].set_body(Some(car));
            self.env.tree[np].cons_mut().car = insert_node;
            next = self.env.tree[np].cons().cdr;
        }

        if anchor_type == ANCR_LOOK_BEHIND_NOT {
            let mut next = Some(node);
            while let Some(np) = next {
                let c = self.env.tree[np].cons();
                self.env.tree[np].kind = NodeKind::List(c);
                next = c.cdr;
            }
        }
        Ok(())
    }

    /// `node_reduce_in_look_behind`: true if the node is removed.
    fn node_reduce_in_look_behind(&mut self, node: NodeId) -> bool {
        let NodeKind::Quant(q) = &self.env.tree[node].kind else {
            return false;
        };
        let Some(body) = q.body else {
            return false;
        };
        if matches!(
            self.env.tree[body].kind,
            NodeKind::String(_) | NodeKind::Ctype(_) | NodeKind::CClass(_) | NodeKind::BackRef(_)
        ) {
            let q = self.env.tree[node].quant_mut();
            q.upper = q.lower;
            return q.upper == 0;
        }
        false
    }

    /// `list_reduce_in_look_behind`. A list of which every item is removed gives 1, which
    /// `onig_new` ends up returning.
    fn list_reduce_in_look_behind(&mut self, node: NodeId) -> i32 {
        match self.env.tree[node].kind {
            NodeKind::Quant(_) => {
                self.node_reduce_in_look_behind(node);
                0
            }
            NodeKind::List(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    if !self.node_reduce_in_look_behind(c.car) {
                        return 0;
                    }
                    next = c.cdr;
                }
                1
            }
            _ => 0,
        }
    }

    /// `alt_reduce_in_look_behind`.
    fn alt_reduce_in_look_behind(&mut self, node: NodeId) -> Result<(), i32> {
        let mut r = 0;
        if self.env.tree[node].is_alt() {
            let mut next = Some(node);
            while let Some(n) = next {
                let c = self.env.tree[n].cons();
                r = self.list_reduce_in_look_behind(c.car);
                if r != 0 {
                    break;
                }
                next = c.cdr;
            }
        } else {
            r = self.list_reduce_in_look_behind(node);
        }
        if r != 0 {
            return Err(r);
        }
        Ok(())
    }

    /// `tune_look_behind`.
    #[inline(never)]
    fn tune_look_behind(&mut self, node: NodeId, state: i32) -> Result<(), i32> {
        let anchor_type = self.env.tree[node].anchor().anchor_type;
        let not = anchor_type == ANCR_LOOK_BEHIND_NOT;
        let body = self.body(node)?;

        let mut used = false;
        if self.check_node_in_look_behind(body, not, &mut used) {
            return Err(ONIGERR_INVALID_LOOK_BEHIND_PATTERN);
        }

        let mut state1 = state | IN_LOOK_BEHIND;
        if not {
            state1 |= IN_NOT;
        }

        // Case-fold expansion must be done before node_char_len().
        self.tune_tree(body, state1)?;
        self.alt_reduce_in_look_behind(body)?;

        let mut ci = MinMaxCharLen::default();
        let r = self.node_char_len(body, &mut ci)?;

        // #177: overflow in onigenc_step_back()
        if (ci.max != INFINITE_LEN && ci.max > LOOK_BEHIND_MAX_CHAR_LEN)
            || ci.min > LOOK_BEHIND_MAX_CHAR_LEN
        {
            return Err(ONIGERR_INVALID_LOOK_BEHIND_PATTERN);
        }

        if ci.min == 0 && ci.min_is_sure && !used {
            if not {
                self.env.tree.onig_node_reset_fail(node);
            } else {
                self.env.tree.onig_node_reset_empty(node);
            }
            return Ok(());
        }

        if r == CHAR_LEN_TOP_ALT_FIXED {
            if self
                .env
                .syntax
                .is_behavior(ONIG_SYN_DIFFERENT_LEN_ALT_LOOK_BEHIND)
            {
                self.divide_look_behind_alternatives(node)?;
                return self.tune_tree(node, state);
            } else if !self
                .env
                .syntax
                .is_behavior(ONIG_SYN_VARIABLE_LEN_LOOK_BEHIND)
            {
                return Err(ONIGERR_INVALID_LOOK_BEHIND_PATTERN);
            }
        }

        if ci.min == INFINITE_LEN
            || (ci.min != ci.max
                && !self
                    .env
                    .syntax
                    .is_behavior(ONIG_SYN_VARIABLE_LEN_LOOK_BEHIND))
        {
            return Err(ONIGERR_INVALID_LOOK_BEHIND_PATTERN);
        }

        // lead_node is already set by a second call after divide_look_behind_alternatives()
        if self.env.tree[node].anchor().lead_node.is_none() {
            let a = self.env.tree[node].anchor_mut();
            a.char_min_len = ci.min;
            a.char_max_len = ci.max;
            if let Ok(tail) = self.get_tree_tail_literal(body, 0) {
                let copy = self.env.tree.onig_node_copy(tail)?;
                self.env.tree[node].anchor_mut().lead_node = Some(copy);
            }
        }
        Ok(())
    }

    /// `tune_next`.
    #[inline(never)]
    fn tune_next(&mut self, mut node: NodeId, next_node: NodeId) -> Result<(), i32> {
        let mut called = false;
        loop {
            match &self.env.tree[node].kind {
                NodeKind::Quant(q) => {
                    let (greedy, lower, upper, body) = (q.greedy, q.lower, q.upper, q.body);
                    if !greedy || upper != INFINITE_REPEAT {
                        break;
                    }
                    if !called {
                        if let Some(n) = self.get_tree_head_literal(next_node, true) {
                            // '\0': for UTF-16BE etc...
                            if self.env.tree[n].str_().s.first() != Some(&0) {
                                self.env.tree[node].quant_mut().next_head_exact = Some(n);
                            }
                        }
                    }
                    // automatic possessivation a*b ==> (?>a*)b
                    if let (true, Some(body)) = (lower <= 1, body) {
                        if self.is_strict_real_node(body) {
                            if let Some(x) = self.get_tree_head_literal(body, false) {
                                if let Some(y) = self.get_tree_head_literal(next_node, false) {
                                    if self.is_exclusive(x, y) {
                                        let en =
                                            self.env.tree.onig_node_new_bag(BagType::StopBacktrack);
                                        self.env.tree[en].status |= ND_ST_STRICT_REAL_REPEAT;
                                        self.env.tree.swap(node, en);
                                        self.env.tree[node].set_body(Some(en));
                                    }
                                }
                            }
                        }
                    }
                    break;
                }
                NodeKind::Bag(b) if matches!(b.bag, BagType::Memory { .. }) => {
                    let Some(body) = b.body else {
                        break;
                    };
                    if self.env.tree[node].has_status(ND_ST_CALLED) {
                        called = true;
                    }
                    node = body;
                }
                _ => break,
            }
        }
        Ok(())
    }

    fn new_cclass_with_codes(&mut self, codes: &[OnigCodePoint]) -> Result<NodeId, i32> {
        let enc = self.reg.enc;
        Ok(self.env.tree.onig_new_cclass_with_code_list(enc, codes))
    }

    /// `unravel_cf_string_add`: appends to the last string made, or starts a new one.
    fn unravel_string_add(
        &mut self,
        first: &mut Option<NodeId>,
        head: &mut Option<NodeId>,
        tail: &mut Option<NodeId>,
        sn: &mut Option<NodeId>,
        s: &[u8],
    ) {
        match *sn {
            Some(sn) if self.env.tree[sn].str_().flag == 0 => {
                self.env.tree.onig_node_str_cat(sn, s);
            }
            _ => {
                let n = self.env.tree.onig_node_new_str(s);
                self.unravel_list_push(first, head, tail, n);
                *sn = Some(n);
            }
        }
    }

    /// Appends `n` to the unraveled list without a temporary `Vec`.
    fn unravel_list_push(
        &mut self,
        first: &mut Option<NodeId>,
        head: &mut Option<NodeId>,
        tail: &mut Option<NodeId>,
        n: NodeId,
    ) {
        if let Some(t) = *tail {
            let cell = self.env.tree.onig_node_new_list(n, None);
            self.env.tree[t].cons_mut().cdr = Some(cell);
            *tail = Some(cell);
        } else if let Some(f) = *first {
            let cell = self.env.tree.onig_node_new_list(n, None);
            let h = self.env.tree.onig_node_new_list(f, Some(cell));
            *head = Some(h);
            *tail = Some(cell);
        } else {
            *first = Some(n);
        }
    }

    /// `unravel_cf_string_alt_or_cc_add`: `s` and its other spellings.
    fn unravel_alt_or_cc(
        &mut self,
        items: &[OnigCaseFoldCodeItem],
        s: &[u8],
    ) -> Result<NodeId, i32> {
        let enc = self.reg.enc;
        if items.iter().all(|item| item.code_len == 1) {
            let mut codes = [0 as OnigCodePoint; ONIGENC_GET_CASE_FOLD_CODES_MAX_NUM + 1];
            codes[0] = enc.mbc_to_code(s, 0, s.len());
            let mut n = 1;
            for item in items {
                codes[n] = item.code[0];
                n += 1;
            }
            return self.new_cclass_with_codes(&codes[..n]);
        }

        let mut alts = [None; ONIGENC_GET_CASE_FOLD_CODES_MAX_NUM + 1];
        alts[0] = Some(self.env.tree.onig_node_new_str(s));
        let mut count = 1;
        for item in items {
            // make_code_list_to_string
            let snode = self.env.tree.onig_node_new_str(&[]);
            for &code in &item.code[..usize::from(item.code_len)] {
                let mut buf = [0u8; 8];
                let len = enc.code_to_mbc(code, &mut buf);
                if len < 0 {
                    return Err(len);
                }
                self.env.tree.onig_node_str_cat(snode, &buf[..len as usize]);
            }
            alts[count] = Some(snode);
            count += 1;
        }
        let mut alt = None;
        for n in alts[..count].iter().rev().flatten() {
            alt = Some(self.env.tree.onig_node_new_alt(*n, alt));
        }
        alt.ok_or(ONIGERR_PARSER_BUG)
    }

    /// `unravel_cf_look_behind_add`: only the spellings as long as the original one.
    fn unravel_look_behind_add(
        &mut self,
        first: &mut Option<NodeId>,
        head: &mut Option<NodeId>,
        tail: &mut Option<NodeId>,
        sn: &mut Option<NodeId>,
        items: &[OnigCaseFoldCodeItem],
        s: &[u8],
    ) -> Result<(), i32> {
        let enc = self.reg.enc;
        let same = |item: &OnigCaseFoldCodeItem| {
            usize::from(item.byte_len) == s.len() && item.code_len == 1
        };
        if !items.iter().any(same) {
            self.unravel_string_add(first, head, tail, sn, s);
        } else {
            let mut codes = [0 as OnigCodePoint; ONIGENC_GET_CASE_FOLD_CODES_MAX_NUM + 1];
            codes[0] = enc.mbc_to_code(s, 0, s.len());
            let mut n = 1;
            for item in items {
                if same(item) {
                    codes[n] = item.code[0];
                    n += 1;
                }
            }
            let node = self.new_cclass_with_codes(&codes[..n])?;
            self.unravel_list_push(first, head, tail, node);
            *sn = None;
        }
        Ok(())
    }

    /// Emits a `CClassNode` directly for a non-`may_multi` ASCII letter `b0`, using static
    /// multi-byte tables for `'s'` (`U+017F`) and `'k'` (`U+212A`) when UTF-8 full folding.
    #[inline]
    fn unravel_ascii_alpha_cc(&mut self, b0: u8, utf8_full: bool) -> NodeId {
        let mut cc = CClassNode::default();
        bitset_set_bit(&mut cc.bs, u32::from(b0));
        bitset_set_bit(&mut cc.bs, u32::from(b0 ^ 0x20));
        if utf8_full {
            let c0 = b0 | 0x20;
            if c0 == b's' {
                cc.mbuf.set_static(&crate::enc::unicode::FOLD_S_MB);
            } else if c0 == b'k' {
                cc.mbuf.set_static(&crate::enc::unicode::FOLD_K_MB);
            }
        }
        self.env.tree.add(|| NodeKind::CClass(cc))
    }

    /// `unravel_case_fold_string`: rewrites a `(?i)` string as strings, classes and
    /// alternatives.
    #[inline(never)]
    fn unravel_case_fold_string(&mut self, node: NodeId, state: i32) -> Result<(), i32> {
        if self.env.tree[node].str_().flag & ND_STRING_CASE_EXPANDED != 0 {
            return Ok(());
        }
        self.env.tree[node].status &= !ND_ST_IGNORECASE;
        if self.env.tree[node].str_().s.is_empty() {
            return Ok(());
        }
        let s = core::mem::take(&mut self.env.tree[node].str_mut().s);

        let in_look_behind = state & IN_LOOK_BEHIND != 0;
        let enc = self.reg.enc;
        let flag = self.reg.case_fold_flag;
        let end = s.len();
        let multi = enc == Encoding::Utf8
            && !in_look_behind
            && flag & INTERNAL_ONIGENC_CASE_FOLD_MULTI_CHAR != 0;
        let utf8_full = enc == Encoding::Utf8 && flag & ONIGENC_CASE_FOLD_ASCII_ONLY == 0;

        let mut first = None;
        let mut head = None;
        let mut tail = None;
        let mut sn = None;
        let mut p = 0;
        while p < end {
            let b0 = s[p];
            if b0 < 0x80 {
                if !b0.is_ascii_alphabetic() {
                    let mut q = p + 1;
                    while q < end && s[q] < 0x80 && !s[q].is_ascii_alphabetic() {
                        q += 1;
                    }
                    if p == 0 && q == end {
                        self.env.tree[node].str_mut().s = s;
                        return Ok(());
                    }
                    self.unravel_string_add(&mut first, &mut head, &mut tail, &mut sn, &s[p..q]);
                    p = q;
                    continue;
                }
                let c0 = b0 | 0x20;
                let may_multi =
                    multi && p + 1 < end && crate::enc::unicode::ascii_may_multi_fold(c0, s[p + 1]);
                if !may_multi {
                    let added = self.unravel_ascii_alpha_cc(b0, utf8_full);
                    self.unravel_list_push(&mut first, &mut head, &mut tail, added);
                    sn = None;
                    p += 1;
                    continue;
                }
            }
            self.unravel_case_fold_slow(&s, p, state, &mut first, &mut head, &mut tail, &mut sn)?;
            break;
        }

        if let Some(h) = head {
            self.env.tree.swap(node, h);
        } else if let Some(one) = first {
            self.env.tree.swap(node, one);
        }
        Ok(())
    }

    /// Cold tail of `unravel_case_fold_string` once a non-ASCII or `may_multi` byte is hit:
    /// initializes `CaseFoldCodeItems` once for the remainder of `s`.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn unravel_case_fold_slow(
        &mut self,
        s: &[u8],
        mut p: usize,
        state: i32,
        first: &mut Option<NodeId>,
        head: &mut Option<NodeId>,
        tail: &mut Option<NodeId>,
        sn: &mut Option<NodeId>,
    ) -> Result<(), i32> {
        let in_look_behind = state & IN_LOOK_BEHIND != 0;
        let enc = self.reg.enc;
        let flag = self.reg.case_fold_flag;
        let end = s.len();
        let multi = enc == Encoding::Utf8
            && !in_look_behind
            && flag & INTERNAL_ONIGENC_CASE_FOLD_MULTI_CHAR != 0;
        let utf8_full = enc == Encoding::Utf8 && flag & ONIGENC_CASE_FOLD_ASCII_ONLY == 0;

        let mut items: CaseFoldCodeItems = Default::default();
        while p < end {
            let b0 = s[p];
            if b0 < 0x80 {
                if !b0.is_ascii_alphabetic() {
                    let mut q = p + 1;
                    while q < end && s[q] < 0x80 && !s[q].is_ascii_alphabetic() {
                        q += 1;
                    }
                    self.unravel_string_add(first, head, tail, sn, &s[p..q]);
                    p = q;
                    continue;
                }
                let c0 = b0 | 0x20;
                let may_multi =
                    multi && p + 1 < end && crate::enc::unicode::ascii_may_multi_fold(c0, s[p + 1]);
                if !may_multi {
                    let added = self.unravel_ascii_alpha_cc(b0, utf8_full);
                    self.unravel_list_push(first, head, tail, added);
                    *sn = None;
                    p += 1;
                    continue;
                }
            }

            let mut n = enc.get_case_fold_codes_by_str(flag, s, p, end, &mut items);
            let one_len = enc.mbc_enc_len(s, p);
            let q;
            if n == 0 {
                q = (p + one_len).min(end);
                self.unravel_string_add(first, head, tail, sn, &s[p..q]);
            } else if in_look_behind {
                q = (p + one_len).min(end);
                if usize::from(items[0].byte_len) != one_len {
                    n = enc.get_case_fold_codes_by_str(flag, s, p, q, &mut items);
                }
                self.unravel_look_behind_add(first, head, tail, sn, &items[..n], &s[p..q])?;
            } else {
                let min_len = items[..n].iter().map(|i| usize::from(i.byte_len)).min();
                let max_len = items[..n].iter().map(|i| usize::from(i.byte_len)).max();
                let (Some(min_len), Some(max_len)) = (min_len, max_len) else {
                    return Err(ONIGERR_PARSER_BUG);
                };
                if min_len != max_len || max_len == 0 || p + max_len > end {
                    return Err(ONIGERR_PARSER_BUG);
                }
                q = p + max_len;
                let added = self.unravel_alt_or_cc(&items[..n], &s[p..q])?;
                self.unravel_list_push(first, head, tail, added);
                *sn = None;
            }
            p = q;
        }
        Ok(())
    }

    /// `quantifiers_memory_node_info`.
    fn quantifiers_memory_node_info(&self, node: NodeId) -> BodyEmptyType {
        let mut r = BodyEmptyType::MayBeEmpty;
        let mut take = |v: BodyEmptyType| {
            if v as i32 > r as i32 {
                r = v;
            }
        };
        let n = &self.env.tree[node];
        match &n.kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    take(self.quantifiers_memory_node_info(c.car));
                    next = c.cdr;
                }
            }
            NodeKind::Call(c) => {
                if n.has_status(ND_ST_RECURSION) {
                    return BodyEmptyType::MayBeEmptyRec; // tiny version
                }
                if let Some(body) = c.body {
                    take(self.quantifiers_memory_node_info(body));
                }
            }
            NodeKind::Quant(q) => {
                if let (true, Some(body)) = (q.upper != 0, q.body) {
                    take(self.quantifiers_memory_node_info(body));
                }
            }
            NodeKind::Bag(b) => {
                if matches!(b.bag, BagType::Memory { .. }) {
                    return if n.has_status(ND_ST_RECURSION) {
                        BodyEmptyType::MayBeEmptyRec
                    } else {
                        BodyEmptyType::MayBeEmptyMem
                    };
                }
                if let Some(body) = b.body {
                    take(self.quantifiers_memory_node_info(body));
                }
                if let BagType::IfElse { then, els } = b.bag {
                    if let Some(then) = then {
                        take(self.quantifiers_memory_node_info(then));
                    }
                    if let Some(els) = els {
                        take(self.quantifiers_memory_node_info(els));
                    }
                }
            }
            _ => {}
        }
        r
    }

    /// Short-circuit check equivalent to `node_min_byte_len(node) == 0` when there are no
    /// subexp calls or backrefs (so `ND_ST_FIXED_MIN` on `Memory` nodes is never observed).
    /// Returns `None` if an `IfElse` with both `then` and `els` (or a `Call`/`BackRef`) needs
    /// the exact `node_min_byte_len` calculation.
    fn node_can_be_empty(&self, node: NodeId) -> Option<bool> {
        match &self.env.tree[node].kind {
            NodeKind::String(s) => Some(s.s.is_empty()),
            NodeKind::Ctype(_) | NodeKind::CClass(_) => Some(false),
            NodeKind::List(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    if !self.node_can_be_empty(c.car)? {
                        return Some(false);
                    }
                    next = c.cdr;
                }
                Some(true)
            }
            NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    if self.node_can_be_empty(c.car)? {
                        return Some(true);
                    }
                    next = c.cdr;
                }
                Some(false)
            }
            NodeKind::Quant(q) => {
                if q.lower <= 0 {
                    Some(true)
                } else {
                    match q.body {
                        Some(body) => self.node_can_be_empty(body),
                        None => Some(true),
                    }
                }
            }
            NodeKind::Bag(b) => {
                let Some(body) = b.body else {
                    return Some(true);
                };
                if let BagType::IfElse { then, els } = b.bag {
                    let Some(els) = els else {
                        return Some(true);
                    };
                    if self.node_can_be_empty(els)? {
                        return Some(true);
                    }
                    if then.is_some() {
                        // Preserve C's wrapping_add quirk for `(*FAIL)` in `IfElse` condition.
                        return None;
                    }
                    return self.node_can_be_empty(body);
                }
                self.node_can_be_empty(body)
            }
            NodeKind::Gimmick(g) => Some(g.gimmick != GimmickType::Fail),
            NodeKind::Anchor(_) => Some(true),
            NodeKind::Call(_) | NodeKind::BackRef(_) => None,
        }
    }

    /// `tune_quant`.
    fn tune_quant(&mut self, node: NodeId, mut state: i32) -> Result<(), i32> {
        let q = self.env.tree[node].quant();
        let (lower, upper) = (q.lower, q.upper);
        let body = self.body(node)?;

        if state & IN_REAL_REPEAT != 0 {
            self.env.tree[node].status |= ND_ST_IN_REAL_REPEAT;
        }
        if state & IN_MULTI_ENTRY != 0 {
            self.env.tree[node].status |= ND_ST_IN_MULTI_ENTRY;
        }

        if upper == INFINITE_REPEAT || upper >= 1 {
            let body_empty = if self.env.num_call == 0 && self.env.backref_num == 0 {
                self.node_can_be_empty(body)
                    .unwrap_or_else(|| self.node_min_byte_len(body) == 0)
            } else {
                self.node_min_byte_len(body) == 0
            };
            if body_empty {
                let emptiness = self.quantifiers_memory_node_info(body);
                self.env.tree[node].quant_mut().emptiness = emptiness;
                self.env.flags |= PE_FLAG_HAS_EMPTY_REPEAT;
            }
        }

        if upper == INFINITE_REPEAT || upper >= 2 {
            state |= IN_REAL_REPEAT;
        }
        if lower != upper {
            state |= IN_VAR_REPEAT;
        }

        self.tune_tree(body, state)?;
        self.tune_quant_after(node, body);
        Ok(())
    }

    #[cfg_attr(debug_assertions, inline(never))]
    fn tune_quant_after(&mut self, node: NodeId, body: NodeId) {
        let q = self.env.tree[node].quant();
        let (lower, upper, greedy, emptiness) = (q.lower, q.upper, q.greedy, q.emptiness);

        // expand string
        if lower != INFINITE_REPEAT && lower == upper && lower > 1 {
            if let NodeKind::String(s) = &self.env.tree[body].kind {
                if lower <= EXPAND_STRING_MAX_LENGTH
                    && (s.s.len() as u64) * (lower as u64) <= EXPAND_STRING_MAX_LENGTH as u64
                {
                    self.expand_repeated_string(node, body, lower as usize);
                    return;
                }
            }
        }

        if greedy && emptiness == BodyEmptyType::IsNotEmpty {
            let head = if let NodeKind::Quant(tq) = &mut self.env.tree[body].kind {
                let Some(head) = tq.head_exact.take() else {
                    return;
                };
                Some(head)
            } else {
                self.get_tree_head_literal(body, true)
            };
            self.env.tree[node].quant_mut().head_exact = head;
        }
    }

    #[cold]
    #[inline(never)]
    fn expand_repeated_string(&mut self, node: NodeId, body: NodeId, lower: usize) {
        let s = self.env.tree[body].str_();
        let expanded = s.s.repeat(lower);
        let flag = s.flag;
        let status = self.env.tree[body].status;
        let n = &mut self.env.tree[node];
        n.kind = NodeKind::String(StrNode {
            s: expanded[..].into(),
            flag,
        });
        n.status = status;
        n.parent = None;
    }

    /// What it calls that does not recurse is kept out of its frame: it recurses once per tree
    /// level, five of them per level of `(?~`.
    ///
    /// `tune_tree`: checks for empty loops, expands ignore-case strings, sets the memory status
    /// flags and `head_exact`, rejects invalid look-behinds and expands repeated strings.
    pub(super) fn tune_tree(&mut self, node: NodeId, state: i32) -> Result<(), i32> {
        match &self.env.tree[node].kind {
            NodeKind::List(_) => self.tune_list(node, state),
            NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    self.tune_tree(c.car, state | IN_ALT)?;
                    next = c.cdr;
                }
                Ok(())
            }
            NodeKind::String(_) => {
                if is_real_ignorecase(&self.env.tree[node]) {
                    self.unravel_case_fold_string(node, state)
                } else {
                    Ok(())
                }
            }
            NodeKind::BackRef(br) => {
                for &p in br.backs.iter() {
                    if p > self.env.num_mem {
                        return Err(ONIGERR_INVALID_BACKREF);
                    }
                    mem_status_on(&mut self.env.backrefed_mem, p);
                    mem_status_on(&mut self.env.backtrack_mem, p);
                }
                Ok(())
            }
            NodeKind::Bag(_) => self.tune_bag(node, state),
            NodeKind::Quant(_) => {
                if state & (IN_PREC_READ | IN_LOOK_BEHIND) != 0 {
                    self.env.tree[node].status |= ND_ST_INPEEK;
                }
                self.tune_quant(node, state)
            }
            NodeKind::Anchor(_) => self.tune_anchor(node, state),
            _ => Ok(()),
        }
    }

    fn tune_list(&mut self, node: NodeId, state: i32) -> Result<(), i32> {
        let mut prev = None;
        let mut next = Some(node);
        while let Some(n) = next {
            let car = self.env.tree[n].cons().car;
            // of these only a string with other cases has something to do
            if !self.env.tree[car].is_plain() || is_real_ignorecase(&self.env.tree[car]) {
                self.tune_tree(car, state)?;
            }
            if let Some(prev) = prev {
                let need_tune_next = match &self.env.tree[prev].kind {
                    NodeKind::Quant(_) => true,
                    NodeKind::Bag(BagNode {
                        bag: BagType::Memory { .. },
                        body: Some(body),
                        ..
                    }) => matches!(
                        self.env.tree[*body].kind,
                        NodeKind::Quant(_)
                            | NodeKind::Bag(BagNode {
                                bag: BagType::Memory { .. },
                                ..
                            })
                    ),
                    _ => false,
                };
                if need_tune_next {
                    self.tune_next(prev, car)?;
                }
            }
            prev = Some(car);
            next = self.env.tree[n].cons().cdr;
        }
        Ok(())
    }

    fn tune_anchor(&mut self, node: NodeId, state: i32) -> Result<(), i32> {
        match self.env.tree[node].anchor().anchor_type {
            ANCR_PREC_READ => {
                let body = self.body(node)?;
                self.tune_tree(body, state | IN_PREC_READ)
            }
            ANCR_PREC_READ_NOT => {
                let body = self.body(node)?;
                self.tune_tree(body, state | IN_PREC_READ | IN_NOT)
            }
            ANCR_LOOK_BEHIND | ANCR_LOOK_BEHIND_NOT => self.tune_look_behind(node, state),
            _ => Ok(()),
        }
    }

    fn tune_bag(&mut self, node: NodeId, mut state: i32) -> Result<(), i32> {
        let body = self.body(node)?;
        match self.env.tree[node].bag().bag {
            BagType::Option { options } => {
                let saved = self.reg.options;
                self.reg.options = options;
                let r = self.tune_tree(body, state);
                self.reg.options = saved;
                r
            }
            BagType::Memory {
                regnum,
                called_state,
                ..
            } => {
                state |= called_state;
                if state & (IN_ALT | IN_NOT | IN_VAR_REPEAT | IN_MULTI_ENTRY) != 0
                    || self.env.tree[node].has_status(ND_ST_RECURSION)
                {
                    mem_status_on(&mut self.env.backtrack_mem, regnum);
                }
                self.tune_tree(body, state)
            }
            BagType::StopBacktrack => {
                self.tune_tree(body, state)?;
                if let NodeKind::Quant(q) = &self.env.tree[body].kind {
                    // (?>a*), a*+ etc...
                    if q.upper == INFINITE_REPEAT
                        && q.lower <= 1
                        && q.greedy
                        && q.body.is_some_and(|b| self.is_strict_real_node(b))
                    {
                        self.env.tree[node].status |= ND_ST_STRICT_REAL_REPEAT;
                    }
                }
                Ok(())
            }
            BagType::IfElse { then, els } => {
                self.tune_tree(body, state | IN_ALT)?;
                if let Some(then) = then {
                    self.tune_tree(then, state | IN_ALT)?;
                }
                if let Some(els) = els {
                    self.tune_tree(els, state | IN_ALT)?;
                }
                Ok(())
            }
        }
    }
}

/// The `CClass`/word `Ctype` case of `is_exclusive`.
fn ctype_cclass_exclusive(enc: Encoding, y: &CtypeNode, xc: &CClassNode) -> bool {
    if y.ctype != ONIGENC_CTYPE_WORD as i32 {
        return false;
    }
    if xc.mbuf.is_some() || xc.is_not() {
        return false;
    }
    let hi = if !y.ascii_mode && enc == Encoding::Utf8 {
        crate::enc::unicode::words_below_256()
    } else {
        [0; 4]
    };
    let word: BitSet = [
        0,
        0x03ff_0000,
        0x87ff_fffe,
        0x07ff_fffe,
        hi[0],
        hi[1],
        hi[2],
        hi[3],
    ];
    let mask = if y.not { !0u32 } else { 0 };
    (0..BITSET_REAL_SIZE).all(|w| xc.bs[w] & (word[w] ^ mask) == 0)
}

fn cclass_exclusive(xc: &CClassNode, yc: &CClassNode) -> bool {
    if !((xc.mbuf.is_none() && !xc.is_not()) || (yc.mbuf.is_none() && !yc.is_not())) {
        return false;
    }
    let xnot = if xc.is_not() { !0u32 } else { 0 };
    let ynot = if yc.is_not() { !0u32 } else { 0 };
    (0..BITSET_REAL_SIZE).all(|w| (xc.bs[w] ^ xnot) & (yc.bs[w] ^ ynot) == 0)
}

/// The string case of `is_exclusive`.
fn string_exclusive(enc: Encoding, x: &[u8], y: &NodeKind) -> bool {
    if x.is_empty() {
        return false;
    }
    match y {
        NodeKind::Ctype(c) => {
            if c.ctype != ONIGENC_CTYPE_WORD as i32 {
                return false;
            }
            let word = if c.ascii_mode {
                enc.is_mbc_word_ascii(x, 0, x.len())
            } else {
                enc.is_mbc_word(x, 0, x.len())
            };
            word == c.not
        }
        NodeKind::CClass(cc) => {
            // C may read past the string; those bytes are zero.
            let code = enc.mbc_to_code(x, 0, enc.max_enc_len());
            !onig_is_code_in_cc(enc, code, cc)
        }
        NodeKind::String(ys) => x.iter().zip(ys.s.iter()).any(|(a, b)| a != b),
        _ => false,
    }
}
