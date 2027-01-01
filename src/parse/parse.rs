//! `prs_exp`, `prs_branch`, `prs_alts` and the quantifiers.

use alloc::vec::Vec;

use super::node::*;
use super::token::{PToken, TokenSyms};
use super::{cclass, onig_is_code_in_cc, Parser, PE_FLAG_HAS_CALL_ZERO};
use crate::enc::unicode::{folds1_unfolds, onigenc_unicode_fold1_key};
use crate::enc::ONIGENC_CODE_TO_MBC_MAXLEN;
use crate::syntax::*;
use crate::types::*;

/// `ReduceType`.
#[derive(Clone, Copy)]
enum Rq {
    /// as is
    Asis,
    /// delete parent
    Del,
    /// to '*'
    A,
    /// to '+'
    P,
    /// to '*?'
    Aq,
    /// to '??'
    Qq,
    /// to '+)??'
    PQq,
}

#[rustfmt::skip]
const REDUCE_TYPE_TABLE: [[Rq; 6]; 6] = {
    use Rq::{A, Aq, Asis, Del, P, PQq, Qq};
    [
        [Del,  A,    A,    Qq,   Aq,   Asis], // '?'
        [Del,  Del,  Del,  PQq,  PQq,  Del],  // '*'
        [A,    A,    Del,  Asis, PQq,  Del],  // '+'
        [Del,  Aq,   Aq,   Del,  Aq,   Aq],   // '??'
        [Del,  Del,  Del,  Del,  Del,  Del],  // '*?'
        [Asis, A,    P,    Aq,   Aq,   Del],  // '+?'
    ]
};

/// ?:0, *:1, +:2, ??:3, *?:4, +?:5
fn quantifier_type_num(q: &QuantNode) -> Option<usize> {
    let base = if q.greedy { 0 } else { 3 };
    if q.lower == 0 {
        if q.upper == 1 {
            return Some(base);
        } else if q.upper == INFINITE_REPEAT {
            return Some(base + 1);
        }
    } else if q.lower == 1 && q.upper == INFINITE_REPEAT {
        return Some(base + 2);
    }
    None
}

/// `onig_positive_int_multiply`.
fn positive_int_multiply(x: i32, y: i32) -> i32 {
    if x == 0 || y == 0 {
        0
    } else if x < i32::MAX / y {
        x * y
    } else {
        -1
    }
}

impl Tree {
    fn set_quant(&mut self, node: NodeId, lower: i32, upper: i32, greedy: bool) {
        let q = self[node].quant_mut();
        q.lower = lower;
        q.upper = upper;
        q.greedy = greedy;
    }

    /// `onig_reduce_nested_quantifier`: `pnode` and its body are both quantifiers.
    pub fn onig_reduce_nested_quantifier(&mut self, pnode: NodeId) -> Result<(), i32> {
        let Some(cnode) = self[pnode].body() else {
            return Ok(());
        };
        let p = self[pnode].quant();
        let c = self[cnode].quant();
        let (plower, pupper, clower, cupper) = (p.lower, p.upper, c.lower, c.upper);
        let cbody = c.body;

        let (Some(pnum), Some(cnum)) = (quantifier_type_num(p), quantifier_type_num(c)) else {
            if plower == pupper && clower == cupper {
                let n = positive_int_multiply(plower, clower);
                if n < 0 {
                    return Err(ONIGERR_TOO_BIG_NUMBER_FOR_REPEAT_RANGE);
                }
                let p = self[pnode].quant_mut();
                p.lower = n;
                p.upper = n;
                p.body = cbody;
            }
            return Ok(());
        };

        match REDUCE_TYPE_TABLE[cnum][pnum] {
            Rq::Del => self.assign(pnode, cnode),
            Rq::A => {
                self[pnode].set_body(cbody);
                self.set_quant(pnode, 0, INFINITE_REPEAT, true);
            }
            Rq::P => {
                self[pnode].set_body(cbody);
                self.set_quant(pnode, 1, INFINITE_REPEAT, true);
            }
            Rq::Aq => {
                self[pnode].set_body(cbody);
                self.set_quant(pnode, 0, INFINITE_REPEAT, false);
            }
            Rq::Qq => {
                self[pnode].set_body(cbody);
                self.set_quant(pnode, 0, 1, false);
            }
            Rq::PQq => {
                self.set_quant(pnode, 0, 1, false);
                self.set_quant(cnode, 1, INFINITE_REPEAT, true);
            }
            Rq::Asis => {}
        }
        Ok(())
    }

    /// `onig_new_cclass_with_code_list`.
    pub fn onig_new_cclass_with_code_list(
        &mut self,
        enc: crate::enc::Encoding,
        codes: &[OnigCodePoint],
    ) -> NodeId {
        let node = self.node_new_cclass();
        for &code in codes {
            cclass::add_code_into_cc(self[node].cclass_mut(), code, enc);
        }
        node
    }

    fn is_invalid_quantifier_target(&self, node: NodeId) -> bool {
        match self[node].kind {
            NodeKind::Anchor(_) | NodeKind::Gimmick(_) => true,
            // C returns 0 both inside and after the loop.
            NodeKind::List(_) => false,
            NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self[n].cons();
                    if self.is_invalid_quantifier_target(c.car) {
                        return true;
                    }
                    next = c.cdr;
                }
                false
            }
            _ => false,
        }
    }
}

/// Where the node being quantified hangs: C's `Node** tp`.
#[derive(Clone, Copy)]
enum Slot {
    Root,
    Car(NodeId),
}

impl Parser<'_, '_> {
    /// `INC_PARSE_DEPTH`.
    pub(super) fn inc_parse_depth(&self, depth: &mut u32) -> Result<(), i32> {
        *depth += 1;
        if *depth > self.env.parse_depth_limit {
            return Err(ONIGERR_PARSE_DEPTH_LIMIT_OVER);
        }
        Ok(())
    }

    pub(super) fn enter(&mut self) -> Result<(), i32> {
        let mut depth = self.env.parse_depth;
        self.inc_parse_depth(&mut depth)?;
        self.env.parse_depth = depth;
        Ok(())
    }

    /// Returns 1 for `x{1,1}`, 2 when `target`'s last character was split off.
    fn assign_quantifier_body(
        &mut self,
        qnode: NodeId,
        target: NodeId,
        group: i32,
    ) -> Result<i32, i32> {
        let tree = &mut self.env.tree;
        let q = tree[qnode].quant();
        if q.lower == 1 && q.upper == 1 {
            return Ok(1);
        }

        match &tree[target].kind {
            NodeKind::String(_) => {
                if group == 0 && tree.str_node_can_be_split(target, self.env.enc) {
                    if let Some(n) = tree.str_node_split_last_char(target, self.env.enc) {
                        tree[qnode].set_body(Some(n));
                        return Ok(2);
                    }
                }
            }
            NodeKind::Quant(qnt) => {
                // check redundant double repeat.
                let nestq_num = quantifier_type_num(q);
                let targetq_num = quantifier_type_num(qnt);
                if targetq_num.is_some() && nestq_num.is_none() {
                    // (?:a*){n,m}, (?:a+){n,m} => (?:a*){n,n}, (?:a+){n,n}
                    if matches!(targetq_num, Some(1 | 2)) {
                        let q = tree[qnode].quant_mut();
                        if q.upper != INFINITE_REPEAT && q.upper > 1 && q.greedy {
                            q.upper = if q.lower == 0 { 1 } else { q.lower };
                        }
                    }
                } else {
                    tree[qnode].set_body(Some(target));
                    tree.onig_reduce_nested_quantifier(qnode)?;
                    return Ok(0);
                }
            }
            _ => {}
        }

        tree[qnode].set_body(Some(target));
        Ok(0)
    }

    /// `i_apply_case_fold`, for one fold.
    fn i_apply_case_fold(
        &mut self,
        cc: &mut CClassNode,
        alts: &mut Vec<NodeId>,
        from: OnigCodePoint,
        to: &[OnigCodePoint],
    ) {
        let enc = self.env.enc;
        if to.len() == 1 {
            let is_in = onig_is_code_in_cc(enc, from, cc);
            if is_in != cc.is_not() {
                cclass::add_code_into_cc(cc, to[0], enc);
            }
            return;
        }

        if cc.is_not() || !onig_is_code_in_cc(enc, from, cc) {
            return;
        }
        let tree = &mut self.env.tree;
        let mut ns: Vec<NodeId> = Vec::new();
        for &code in to {
            // None is C's negative index; a non-Unicode encoding keeps index 0.
            let index = if enc.is_unicode_encoding() {
                onigenc_unicode_fold1_key(code)
            } else {
                None
            };
            if let Some(index) = index {
                let csnode = tree.node_new_cclass();
                let cs_cc = tree[csnode].cclass_mut();
                for &c in folds1_unfolds(index) {
                    cclass::add_code_into_cc(cs_cc, c, enc);
                }
                cclass::add_code_into_cc(cs_cc, code, enc);
                ns.push(csnode);
            } else {
                let mut buf = [0u8; ONIGENC_CODE_TO_MBC_MAXLEN];
                let len = enc.code_to_mbc(code, &mut buf).max(0) as usize;
                match ns.last() {
                    Some(&last) if matches!(tree[last].kind, NodeKind::String(_)) => {
                        tree.onig_node_str_cat(last, &buf[..len]);
                    }
                    _ => {
                        let csnode = tree.onig_node_new_str(&buf[..len]);
                        if enc.is_unicode_encoding() {
                            tree[csnode].str_mut().flag |= ND_STRING_CASE_EXPANDED;
                        } else {
                            tree[csnode].status |= ND_ST_IGNORECASE;
                        }
                        ns.push(csnode);
                    }
                }
            }
        }

        let list_node = if ns.len() == 1 {
            ns[0]
        } else {
            tree.make_list(&ns)
        };
        alts.push(list_node);
    }

    /// A character class, expanded for `ONIG_OPTION_IGNORECASE`.
    fn prs_cc_exp(&mut self, tok: &mut PToken, src: &mut usize) -> Result<NodeId, i32> {
        let np = self.prs_cc(tok, src)?;
        if self.env.options & ONIG_OPTION_IGNORECASE != 0 {
            return self.apply_cc_case_fold(np);
        }
        Ok(np)
    }

    /// Expands `cc` node `np` for `ONIG_OPTION_IGNORECASE`.
    #[inline(never)]
    fn apply_cc_case_fold(&mut self, mut np: NodeId) -> Result<NodeId, i32> {
        const ASCII_ALPHA_MASK: u32 = 0x07ff_fffe;
        const BIT_K: u32 = 1 << (b'k' & 31);
        const BIT_S: u32 = 1 << (b's' & 31);

        let enc = self.env.enc;
        let flag = self.reg.case_fold_flag;
        if enc == crate::enc::Encoding::Ascii {
            let cc = self.env.tree[np].cclass_mut();
            let alpha = (cc.bs[2] | cc.bs[3]) & ASCII_ALPHA_MASK;
            cc.bs[2] |= alpha;
            cc.bs[3] |= alpha;
            return Ok(np);
        }

        // UTF-8 with no multi-byte ranges (positive or negative): fold ASCII in 3 bitwise ops
        // and attach the static U+017F / U+212A range table without heap allocation.
        if self.env.tree[np].cclass().mbuf.is_none() {
            let cc = self.env.tree[np].cclass_mut();
            let alpha = (cc.bs[2] | cc.bs[3]) & ASCII_ALPHA_MASK;
            cc.bs[2] |= alpha;
            cc.bs[3] |= alpha;
            if flag & ONIGENC_CASE_FOLD_ASCII_ONLY == 0 {
                match (alpha & BIT_S != 0, alpha & BIT_K != 0) {
                    (true, true) => cc.mbuf.set_static(&crate::enc::unicode::FOLD_SK_MB),
                    (true, false) => cc.mbuf.set_static(&crate::enc::unicode::FOLD_S_MB),
                    (false, true) => cc.mbuf.set_static(&crate::enc::unicode::FOLD_K_MB),
                    (false, false) => {}
                }
            }
            return Ok(np);
        }

        // UTF-8 ASCII-only without multi-char folds: only ASCII <-> ASCII folds apply.
        if flag & ONIGENC_CASE_FOLD_ASCII_ONLY != 0
            && flag & INTERNAL_ONIGENC_CASE_FOLD_MULTI_CHAR == 0
        {
            let cc = self.env.tree[np].cclass_mut();
            let alpha = (cc.bs[2] | cc.bs[3]) & ASCII_ALPHA_MASK;
            cc.bs[2] |= alpha;
            cc.bs[3] |= alpha;
            return Ok(np);
        }

        let mut cc = core::mem::take(self.env.tree[np].cclass_mut());
        let mut alts = Vec::new();

        // Small multi-byte class (<= 128 non-ASCII code points): fold ASCII via bitmask,
        // fold FOLDS1 via O(1) gperf per code point, and only scan FOLDS2/FOLDS3 when `mbuf`
        // overlaps [0x00df, 0xfb17].
        let mut small_codes = [0 as OnigCodePoint; 128];
        let mut small_len = 0usize;
        let mut is_small = true;
        let mut overlaps_multi = false;
        if let Some(ranges) = cc.mbuf.as_deref() {
            let n = ranges[0] as usize;
            'count: for r in ranges[1..1 + n * 2].as_chunks::<2>().0 {
                let from = r[0].max(0x80);
                let to = r[1];
                if from <= to {
                    if from <= 0xfb17 && to >= 0x00df {
                        overlaps_multi = true;
                    }
                    let count = u64::from(to - from) + 1;
                    if (small_len as u64).saturating_add(count) > 128 {
                        is_small = false;
                        break 'count;
                    }
                    for c in from..=to {
                        small_codes[small_len] = c;
                        small_len += 1;
                    }
                }
            }
        }

        let r = if is_small {
            let alpha = (cc.bs[2] | cc.bs[3]) & ASCII_ALPHA_MASK;
            cc.bs[2] |= alpha;
            cc.bs[3] |= alpha;
            // Collect all `UNICODE_FOLDS1` group indices touched by the class (including ASCII
            // `'k'`/`'s'`, which have non-ASCII unfolds `U+212A`/`U+017F`), then sort and
            // deduplicate so groups replay in C's exact `UNICODE_FOLDS1` table order.
            let mut groups = [0usize; 130];
            let mut group_len = 0usize;
            if flag & ONIGENC_CASE_FOLD_ASCII_ONLY == 0 {
                if alpha & BIT_K != 0 {
                    if let Some(idx) =
                        crate::enc::unicode::unicode_fold1_group(OnigCodePoint::from(b'k'), flag)
                    {
                        groups[group_len] = idx;
                        group_len += 1;
                    }
                }
                if alpha & BIT_S != 0 {
                    if let Some(idx) =
                        crate::enc::unicode::unicode_fold1_group(OnigCodePoint::from(b's'), flag)
                    {
                        groups[group_len] = idx;
                        group_len += 1;
                    }
                }
            }
            for &c in &small_codes[..small_len] {
                if let Some(idx) = crate::enc::unicode::unicode_fold1_group(c, flag) {
                    groups[group_len] = idx;
                    group_len += 1;
                }
            }
            let g = &mut groups[..group_len];
            g.sort_unstable();
            let mut prev = usize::MAX;
            for &idx in g.iter() {
                if idx == prev {
                    continue;
                }
                prev = idx;
                crate::enc::unicode::unicode_fold1_apply_group(idx, flag, |from, to| {
                    if onig_is_code_in_cc(enc, from, &cc) != cc.is_not() {
                        if (0x00df..=0xfb17).contains(&to) {
                            overlaps_multi = true;
                        }
                        cclass::add_code_into_cc(&mut cc, to, enc);
                    }
                });
            }
            if overlaps_multi && flag & INTERNAL_ONIGENC_CASE_FOLD_MULTI_CHAR != 0 {
                crate::enc::unicode::onigenc_unicode_apply_multi_case_fold(flag, &mut |from, to| {
                    self.i_apply_case_fold(&mut cc, &mut alts, from, to);
                    0
                })
            } else {
                0
            }
        } else {
            enc.apply_all_case_fold(flag, |from, to| {
                self.i_apply_case_fold(&mut cc, &mut alts, from, to);
                0
            })
        };

        *self.env.tree[np].cclass_mut() = cc;
        if r != 0 {
            return Err(r);
        }
        if !alts.is_empty() {
            alts.insert(0, np);
            np = self.env.tree.make_alt(&alts);
        }
        Ok(np)
    }

    /// One term and its quantifiers. Also returns the token that ended it.
    fn prs_exp(
        &mut self,
        tok: &mut PToken,
        term: TokenSyms,
        src: &mut usize,
        group_head: bool,
    ) -> Result<(NodeId, TokenSyms), i32> {
        loop {
            // `retry`
            let mut group = 0;
            if tok.typ == term || matches!(tok.typ, TokenSyms::Alt | TokenSyms::Eot) {
                return Ok((self.env.tree.node_new_empty(), tok.typ));
            }

            let np;
            // Set when the token after the term has already been fetched.
            let mut fetched: Option<Result<TokenSyms, i32>> = None;

            match tok.typ {
                TokenSyms::SubexpOpen => {
                    let (node, r) = self.prs_bag(tok, TokenSyms::SubexpClose, src)?;
                    let mut node = node;
                    if r == 1 {
                        // group
                        if !group_head {
                            group = 1;
                        } else {
                            node = self.env.tree.node_new_group(node);
                            group = 2;
                        }
                    } else if r == 2 {
                        // option only
                        let BagType::Option { options } = self.env.tree[node].bag().bag else {
                            return Err(ONIGERR_PARSER_BUG);
                        };
                        if self
                            .env
                            .syntax
                            .is_behavior(ONIG_SYN_ISOLATED_OPTION_CONTINUE_BRANCH)
                        {
                            self.env.options = options;
                            self.fetch_token(tok, src)?;
                            continue;
                        }
                        let prev = self.env.options;
                        self.env.options = options;
                        self.fetch_token(tok, src)?;
                        let target = self.prs_alts(tok, term, src, false);
                        self.env.options = prev;
                        self.env.tree[node].set_body(Some(target?));
                        return Ok((node, tok.typ));
                    }
                    np = node;
                }

                _ => (np, fetched) = self.plain_term(tok, src)?,
            }

            // `re_entry` and `repeat`
            let r = match fetched {
                Some(r) => r?,
                None => self.fetch_token(tok, src)?,
            };
            if matches!(r, TokenSyms::Repeat | TokenSyms::Interval) {
                return self.quantified(tok, src, np, r, group);
            }
            return Ok((np, r));
        }
    }

    /// The terms of `prs_exp` that are not groups, and the token after the term where it has
    /// been fetched. Apart, as `quantified` is, so that their locals are not in the frame of
    /// `prs_exp`, which recurses once per nested group.
    #[inline(never)]
    fn plain_term(
        &mut self,
        tok: &mut PToken,
        src: &mut usize,
    ) -> Result<(NodeId, Option<Result<TokenSyms, i32>>), i32> {
        let options = self.env.options;
        let np;
        let mut fetched = None;
        match tok.typ {
            TokenSyms::SubexpClose => {
                if !self
                    .env
                    .syntax
                    .is_behavior(ONIG_SYN_ALLOW_UNMATCHED_CLOSE_SUBEXP)
                {
                    return Err(ONIGERR_UNMATCHED_CLOSE_PARENTHESIS);
                }
                if tok.escaped {
                    let (node, r) = self.crude_byte_term(tok, tok.code as u8, src)?;
                    np = node;
                    fetched = Some(r);
                } else {
                    let (node, r) = self.string_term(tok, src)?;
                    np = node;
                    fetched = Some(Ok(r));
                }
            }

            TokenSyms::String => {
                let (node, r) = self.string_term(tok, src)?;
                np = node;
                fetched = Some(Ok(r));
            }

            TokenSyms::CrudeByte => {
                let (node, r) = self.crude_byte_term(tok, tok.byte, src)?;
                np = node;
                fetched = Some(r);
            }

            TokenSyms::CodePoint => {
                let mut buf = [0u8; ONIGENC_CODE_TO_MBC_MAXLEN];
                let len = self.env.enc.code_to_mbclen(tok.code);
                if len < 0 {
                    return Err(len);
                }
                let len = self.env.enc.code_to_mbc(tok.code, &mut buf);
                np = self
                    .env
                    .tree
                    .node_new_str_with_options(&buf[..len.max(0) as usize], options);
                // The bytes may be no character, as those for 0x140000 to 0x1fffff in UTF-8 are.
                self.env.tree.may_reduce = true;
            }

            TokenSyms::QuoteOpen => {
                let end_op = [self.env.syntax.meta_char_table.esc, u32::from(b'E')];
                let end = self.s.len();
                let qstart = *src;
                let (qend, nextp) = self
                    .find_str_position(&end_op, qstart, end)
                    .unwrap_or((end, end));
                np = self
                    .env
                    .tree
                    .node_new_str_with_options(&self.s[qstart..qend], options);
                *src = nextp;
            }

            TokenSyms::CharType => match tok.prop.ctype {
                ONIGENC_CTYPE_WORD => {
                    np = self
                        .env
                        .tree
                        .node_new_ctype(tok.prop.ctype as i32, tok.prop.not, options);
                }
                ONIGENC_CTYPE_SPACE | ONIGENC_CTYPE_DIGIT | ONIGENC_CTYPE_XDIGIT => {
                    let mut cc = CClassNode::default();
                    self.env
                        .add_ctype_to_cc(&mut cc, tok.prop.ctype as i32, false)?;
                    if tok.prop.not {
                        cc.set_not();
                    }
                    np = self.env.tree.add(|| NodeKind::CClass(cc));
                }
                _ => return Err(ONIGERR_PARSER_BUG),
            },

            TokenSyms::CharProperty => np = self.prs_char_property(tok, src)?,

            TokenSyms::OpenCc => np = self.prs_cc_exp(tok, src)?,

            TokenSyms::Anychar => np = self.env.tree.node_new_anychar(options),

            TokenSyms::AnycharAnytime => {
                let any = self.env.tree.node_new_anychar(options);
                let qn = self.env.tree.node_new_quantifier(0, INFINITE_REPEAT, false);
                self.env.tree[qn].set_body(Some(any));
                np = qn;
            }

            TokenSyms::Backref => {
                np = self.env.node_new_backref(
                    &tok.backref.refs,
                    tok.backref.by_name,
                    tok.backref.exist_level,
                    tok.backref.level,
                );
            }

            TokenSyms::Call => {
                let gnum = tok.call.gnum;
                np = self.env.tree.add(|| {
                    NodeKind::Call(CallNode {
                        body: None,
                        by_number: tok.call.by_number,
                        called_gnum: gnum,
                        name: tok.call.name,
                        name_end: tok.call.name_end,
                        entry_count: 1,
                    })
                });
                self.env.num_call += 1;
                if tok.call.by_number && gnum == 0 {
                    self.env.flags |= PE_FLAG_HAS_CALL_ZERO;
                }
            }

            TokenSyms::Anchor => {
                np = self
                    .env
                    .tree
                    .node_new_anchor_with_options(tok.anchor, options);
            }

            TokenSyms::Repeat | TokenSyms::Interval => {
                if self
                    .env
                    .syntax
                    .is_behavior(ONIG_SYN_CONTEXT_INDEP_REPEAT_OPS)
                {
                    if self
                        .env
                        .syntax
                        .is_behavior(ONIG_SYN_CONTEXT_INVALID_REPEAT_OPS)
                    {
                        return Err(ONIGERR_TARGET_OF_REPEAT_OPERATOR_NOT_SPECIFIED);
                    }
                    np = self.env.tree.node_new_empty();
                } else {
                    let (node, r) = self.string_term(tok, src)?;
                    np = node;
                    fetched = Some(Ok(r));
                }
            }

            TokenSyms::Keep => np = self.env.node_new_keep(),
            TokenSyms::GeneralNewline => np = self.env.node_new_general_newline()?,
            TokenSyms::NoNewline => np = self.env.tree.node_new_no_newline(),
            TokenSyms::TrueAnychar => np = self.env.tree.node_new_true_anychar(),
            TokenSyms::TextSegment => np = self.make_text_segment(),

            _ => return Err(ONIGERR_PARSER_BUG),
        }
        Ok((np, fetched))
    }

    /// The `repeat` label: the quantifiers after the term `np`, where `r` is the token after
    /// it. `group` is 1 for a group and 2 for one at the head of a group.
    #[inline(never)]
    fn quantified(
        &mut self,
        tok: &mut PToken,
        src: &mut usize,
        np: NodeId,
        mut r: TokenSyms,
        mut group: i32,
    ) -> Result<(NodeId, TokenSyms), i32> {
        let mut parse_depth = self.env.parse_depth;
        let mut root = np;
        let mut tp = Slot::Root;
        while matches!(r, TokenSyms::Repeat | TokenSyms::Interval) {
            let current = match tp {
                Slot::Root => root,
                Slot::Car(n) => self.env.tree[n].cons().car,
            };
            if self.env.tree.is_invalid_quantifier_target(current) {
                return Err(ONIGERR_TARGET_OF_REPEAT_OPERATOR_INVALID);
            }

            self.inc_parse_depth(&mut parse_depth)?;

            let mut qn = self.env.tree.node_new_quantifier(
                tok.repeat.lower,
                tok.repeat.upper,
                r == TokenSyms::Interval,
            );
            self.env.tree[qn].quant_mut().greedy = tok.repeat.greedy;
            let target = if group == 2 {
                self.env.tree.node_drop_group(current)
            } else {
                current
            };
            let split = self.assign_quantifier_body(qn, target, group)?;

            if tok.repeat.possessive {
                qn = self.env.tree.node_new_stop_backtrack(Some(qn));
            }

            let replacement = match split {
                0 => qn,
                // x{1,1} ==> x
                1 => target,
                // split case: /abc+/
                _ => {
                    let tmp = self.env.tree.onig_node_new_list(qn, None);
                    let list = self.env.tree.onig_node_new_list(current, Some(tmp));
                    match tp {
                        Slot::Root => root = list,
                        Slot::Car(n) => self.env.tree[n].cons_mut().car = list,
                    }
                    tp = Slot::Car(tmp);
                    group = 0;
                    r = self.fetch_token(tok, src)?;
                    continue;
                }
            };
            match tp {
                Slot::Root => root = replacement,
                Slot::Car(n) => {
                    // it comes after a string
                    self.env.tree.may_reduce |= self.env.tree[replacement].is_string();
                    self.env.tree[n].cons_mut().car = replacement;
                }
            }
            group = 0;
            r = self.fetch_token(tok, src)?;
        }

        Ok((root, r))
    }

    /// The `tk_byte` label: a run of ordinary characters.
    fn string_term(
        &mut self,
        tok: &mut PToken,
        src: &mut usize,
    ) -> Result<(NodeId, TokenSyms), i32> {
        /// Bit 0: plain even under `ONIG_OPTION_EXTEND`.
        /// Bit 1: plain when `ONIG_OPTION_EXTEND` is off (whitespace and `#`).
        const PLAIN_BYTE: [u8; 128] = {
            let mut t = [1u8; 128];
            let special = b"\\.*+?{|()^$[";
            let mut i = 0;
            while i < special.len() {
                t[special[i] as usize] = 0;
                i += 1;
            }
            let extend_special = [b'#', b' ', b'\t', b'\n', b'\r', 0x0c];
            let mut j = 0;
            while j < extend_special.len() {
                t[extend_special[j] as usize] = 2;
                j += 1;
            }
            t
        };

        let syn = self.env.syntax;
        let can_scan = !tok.code_point_continue
            && syn.meta_char_table.esc == u32::from(b'\\')
            && !syn.is_op(ONIG_SYN_OP_VARIABLE_META_CHARACTERS);
        let mask: u8 = if self.env.options & ONIG_OPTION_EXTEND != 0 {
            1
        } else {
            3
        };
        let is_utf8 = self.env.enc == crate::enc::Encoding::Utf8;
        let scan_plain = |s: &[u8], mut p: usize| -> usize {
            while p < s.len() {
                let b = s[p];
                if b < 128 {
                    if PLAIN_BYTE[usize::from(b)] & mask == 0 {
                        break;
                    }
                    p += 1;
                } else if !is_utf8 {
                    p += 1;
                } else {
                    // Break on 0xc0/0xc1/0xe0/0xf0 (and >= 0xf5) so overlong UTF-8 sequences
                    // that decode to ASCII metacharacters still go through `fetch_token`.
                    let step = match b {
                        0xc2..=0xdf => 2,
                        0xe1..=0xef => 3,
                        0xf1..=0xf4 => 4,
                        _ => break,
                    };
                    if p + step > s.len() {
                        break;
                    }
                    p += step;
                }
            }
            p
        };

        let node = if can_scan && tok.backp <= *src && *src <= self.s.len() {
            let p = scan_plain(self.s, *src);
            let s = &self.s[tok.backp..p];
            *src = p;
            self.env.tree.node_new_str_with_options(s, self.env.options)
        } else {
            let s = self.s.get(tok.backp..*src).unwrap_or_default();
            self.env.tree.node_new_str_with_options(s, self.env.options)
        };

        loop {
            let r = self.fetch_token(tok, src)?;
            if r != TokenSyms::String {
                return Ok((node, r));
            }
            if can_scan && !tok.code_point_continue && tok.backp <= *src && *src <= self.s.len() {
                let p = scan_plain(self.s, *src);
                let s = &self.s[tok.backp..p];
                *src = p;
                self.env.tree.onig_node_str_cat(node, s);
            } else {
                let s = self.s.get(tok.backp..*src).unwrap_or_default();
                self.env.tree.onig_node_str_cat(node, s);
            }
        }
    }

    /// The `tk_crude_byte` label. An error from the token after the last byte is reported only
    /// if the bytes are a valid character, so it is returned beside the node.
    fn crude_byte_term(
        &mut self,
        tok: &mut PToken,
        byte: u8,
        src: &mut usize,
    ) -> Result<(NodeId, Result<TokenSyms, i32>), i32> {
        let enc = self.env.enc;
        let node = self
            .env
            .tree
            .node_new_str_crude_char(byte, self.env.options);
        let mut len = 1;
        let next = loop {
            if len == enc.mbc_enc_len(&self.env.tree[node].str_().s, 0) {
                break self.fetch_token(tok, src);
            }
            if self.fetch_token(tok, src)? != TokenSyms::CrudeByte {
                return Err(ONIGERR_TOO_SHORT_MULTI_BYTE_STRING);
            }
            self.env.tree.onig_node_str_cat(node, &[tok.byte]);
            len += 1;
        };

        let s = &self.env.tree[node].str_().s;
        if !enc.is_valid_mbc_string(s, 0, s.len()) {
            return Err(ONIGERR_INVALID_WIDE_CHAR_VALUE);
        }
        self.env.tree[node].str_mut().flag &= !ND_STRING_CRUDE;
        Ok((node, next))
    }

    /// Terms up to `|` or `term`.
    fn prs_branch(
        &mut self,
        tok: &mut PToken,
        term: TokenSyms,
        src: &mut usize,
        group_head: bool,
    ) -> Result<(NodeId, TokenSyms), i32> {
        self.enter()?;

        let (node, mut r) = self.prs_exp(tok, term, src, group_head)?;
        let top;
        if r == TokenSyms::Eot || r == term || r == TokenSyms::Alt {
            top = node;
        } else {
            top = self.env.tree.onig_node_new_list(node, None);
            let mut tail = top;
            let mut is_after_string = self.env.tree[node].is_string();
            while r != TokenSyms::Eot && r != term && r != TokenSyms::Alt {
                let (mut node, next) = self.prs_exp(tok, term, src, false)?;
                r = next;
                if self.env.tree[node].is_list() {
                    let car = self.env.tree[node].cons().car;
                    self.env.tree.may_reduce |= is_after_string & self.env.tree[car].is_string();
                    self.env.tree[tail].cons_mut().cdr = Some(node);
                    while let Some(cdr) = self.env.tree[node].cons().cdr {
                        node = cdr;
                    }
                    tail = node;
                    let car = self.env.tree[node].cons().car;
                    is_after_string = self.env.tree[car].is_string();
                } else {
                    let is_string = self.env.tree[node].is_string();
                    self.env.tree.may_reduce |= is_after_string & is_string;
                    is_after_string = is_string;
                    let cell = self.env.tree.onig_node_new_list(node, None);
                    self.env.tree[tail].cons_mut().cdr = Some(cell);
                    tail = cell;
                }
            }
        }

        self.env.parse_depth -= 1;
        Ok((top, r))
    }

    /// Branches up to `term`, which is `Eot` or `SubexpClose`.
    pub(super) fn prs_alts(
        &mut self,
        tok: &mut PToken,
        term: TokenSyms,
        src: &mut usize,
        group_head: bool,
    ) -> Result<NodeId, i32> {
        self.enter()?;
        let save_options = self.env.options;

        let error = if term == TokenSyms::SubexpClose {
            ONIGERR_END_PATTERN_WITH_UNMATCHED_PARENTHESIS
        } else {
            ONIGERR_PARSER_BUG
        };

        let (node, mut r) = self.prs_branch(tok, term, src, group_head)?;
        let top;
        if r == term {
            top = node;
        } else if r == TokenSyms::Alt {
            top = self.env.tree.onig_node_new_alt(node, None);
            let mut tail = top;
            while r == TokenSyms::Alt {
                self.fetch_token(tok, src)?;
                let (node, next) = self.prs_branch(tok, term, src, false)?;
                r = next;
                let cell = self.env.tree.onig_node_new_alt(node, None);
                self.env.tree[tail].cons_mut().cdr = Some(cell);
                tail = cell;
            }
            if tok.typ != term {
                return Err(error);
            }
        } else {
            return Err(error);
        }

        self.env.options = save_options;
        self.env.parse_depth -= 1;
        Ok(top)
    }

    pub(super) fn prs_regexp(&mut self) -> Result<NodeId, i32> {
        let mut tok = PToken::default();
        let mut src = 0;
        self.fetch_token(&mut tok, &mut src)?;
        self.prs_alts(&mut tok, TokenSyms::Eot, &mut src, false)
    }

    /// Wraps the tree in group 0, for `\g<0>`.
    pub(super) fn make_call_zero_body(&mut self, node: NodeId) -> Result<NodeId, i32> {
        let x = self.env.tree.node_new_memory(false);
        self.env.tree[x].set_body(Some(node));
        self.env.scan_env_set_mem_node(0, x)?;
        Ok(x)
    }
}
