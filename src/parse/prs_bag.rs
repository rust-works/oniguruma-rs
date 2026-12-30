//! `prs_bag`: everything that opens with `(`.

use super::node::*;
use super::token::{PToken, RefNum, TokenSyms};
use super::{Parser, PE_FLAG_HAS_ABSENT_STOPPER, PE_FLAG_HAS_WHOLE_OPTIONS};
use crate::bytes::Groups;
use crate::syntax::*;
use crate::types::*;

/// What `prs_bag` made: C's return value 0, 1 or 2.
const BAG: i32 = 0;
const GROUP: i32 = 1;
const OPTION_ONLY: i32 = 2;

const fn u(c: u8) -> OnigCodePoint {
    c as OnigCodePoint
}

/// `OPTION_NEGATE`.
fn option_negate(option: &mut OnigOptionType, flag: OnigOptionType, negate: bool) {
    if negate {
        *option &= !flag;
    } else {
        *option |= flag;
    }
}

impl Parser<'_, '_> {
    fn set_whole_options(&mut self, option: OnigOptionType) -> Result<(), i32> {
        if self.env.flags & PE_FLAG_HAS_WHOLE_OPTIONS != 0 {
            return Err(ONIGERR_INVALID_GROUP_OPTION);
        }
        self.env.flags |= PE_FLAG_HAS_WHOLE_OPTIONS;

        if option & ONIG_OPTION_DONT_CAPTURE_GROUP != 0 {
            self.reg.options |= ONIG_OPTION_DONT_CAPTURE_GROUP;
            let both = ONIG_OPTION_DONT_CAPTURE_GROUP | ONIG_OPTION_CAPTURE_GROUP;
            if option & both == both {
                return Err(ONIGERR_INVALID_COMBINATION_OF_OPTIONS);
            }
        }

        if option & ONIG_OPTION_IGNORECASE_IS_ASCII != 0 {
            self.reg.case_fold_flag &=
                !(INTERNAL_ONIGENC_CASE_FOLD_MULTI_CHAR | ONIGENC_CASE_FOLD_TURKISH_AZERI);
            self.reg.case_fold_flag |= ONIGENC_CASE_FOLD_ASCII_ONLY;
            self.reg.options |= ONIG_OPTION_IGNORECASE_IS_ASCII;
        }

        if option & ONIG_OPTION_FIND_LONGEST != 0 {
            self.reg.options |= ONIG_OPTION_FIND_LONGEST;
        }
        Ok(())
    }

    /// A group whose `(` has been read. The second value is [`BAG`], [`GROUP`] (no node of
    /// its own) or [`OPTION_ONLY`].
    pub(super) fn prs_bag(
        &mut self,
        tok: &mut PToken,
        term: TokenSyms,
        src: &mut usize,
    ) -> Result<(NodeId, i32), i32> {
        let syn = self.env.syntax;
        let mut p = *src;
        if self.pend(p) {
            return Err(ONIGERR_END_PATTERN_WITH_UNMATCHED_PARENTHESIS);
        }

        let option = self.env.options;
        let mut c = self.peek(p);
        let np;
        if c == u(b'?') && syn.is_op2(ONIG_SYN_OP2_QMARK_GROUP_EFFECT) {
            self.inc(&mut p);
            if self.pend(p) {
                return Err(ONIGERR_END_PATTERN_IN_GROUP);
            }

            c = self.fetch(&mut p);
            match u8::try_from(c).unwrap_or(0) {
                // (?:...) grouping only
                b':' => return self.group(tok, term, p, src),

                b'=' => np = self.env.tree.node_new_anchor(ANCR_PREC_READ),
                b'!' => np = self.env.tree.node_new_anchor(ANCR_PREC_READ_NOT),
                // (?>...) stop backtrack
                b'>' => np = self.env.tree.onig_node_new_bag(BagType::StopBacktrack),

                b'\'' => {
                    if !syn.is_op2(ONIG_SYN_OP2_QMARK_LT_NAMED_GROUP) {
                        return Err(ONIGERR_UNDEFINED_GROUP_OPTION);
                    }
                    np = self.named_group(c, &mut p, false)?;
                }

                // look behind (?<=...), (?<!...)
                b'<' => {
                    if self.pend(p) {
                        return Err(ONIGERR_END_PATTERN_WITH_UNMATCHED_PARENTHESIS);
                    }
                    let prev = p;
                    c = self.fetch(&mut p);
                    if c == u(b'=') {
                        np = self.env.tree.node_new_anchor(ANCR_LOOK_BEHIND);
                    } else if c == u(b'!') {
                        np = self.env.tree.node_new_anchor(ANCR_LOOK_BEHIND_NOT);
                    } else if syn.is_op2(ONIG_SYN_OP2_QMARK_LT_NAMED_GROUP) {
                        p = prev;
                        np = self.named_group(u(b'<'), &mut p, false)?;
                    } else {
                        return Err(ONIGERR_UNDEFINED_GROUP_OPTION);
                    }
                }

                b'~' => {
                    if !syn.is_op2(ONIG_SYN_OP2_QMARK_TILDE_ABSENT_GROUP) {
                        return Err(ONIGERR_UNDEFINED_GROUP_OPTION);
                    }
                    let node = self.absent_group(tok, term, &mut p)?;
                    *src = p;
                    return Ok((node, BAG));
                }

                b'{' => {
                    if !syn.is_op2(ONIG_SYN_OP2_QMARK_BRACE_CALLOUT_CONTENTS) {
                        return Err(ONIGERR_UNDEFINED_GROUP_OPTION);
                    }
                    let node = self.prs_callout_of_contents(b')', &mut p)?;
                    *src = p;
                    return Ok((node, BAG));
                }

                // (?()...)
                b'(' => {
                    if !syn.is_op2(ONIG_SYN_OP2_QMARK_LPAREN_IF_ELSE) {
                        return Err(ONIGERR_UNDEFINED_GROUP_OPTION);
                    }
                    let node = self.if_else_group(tok, term, &mut p)?;
                    *src = p;
                    return Ok((node, BAG));
                }

                b'@' => {
                    if !syn.is_op2(ONIG_SYN_OP2_ATMARK_CAPTURE_HISTORY) {
                        return Err(ONIGERR_UNDEFINED_GROUP_OPTION);
                    }
                    let mut named = None;
                    if syn.is_op2(ONIG_SYN_OP2_QMARK_LT_NAMED_GROUP) {
                        let prev = p;
                        c = self.fetch(&mut p);
                        if c == u(b'<') || c == u(b'\'') {
                            // (?@<name>...)
                            named = Some(self.named_group(c, &mut p, true)?);
                        } else {
                            p = prev;
                        }
                    }
                    np = match named {
                        Some(node) => node,
                        None => {
                            let node = self.env.tree.node_new_memory(false);
                            let num = self.env.scan_env_add_mem_entry()?;
                            if num >= MEM_STATUS_BITS_NUM {
                                return Err(ONIGERR_GROUP_NUMBER_OVER_FOR_CAPTURE_HISTORY);
                            }
                            self.set_regnum(node, num);
                            mem_status_on_simple(&mut self.env.cap_history, num);
                            node
                        }
                    };
                }

                b'C' | b'I' | b'L' => {
                    if !syn.is_behavior(ONIG_SYN_WHOLE_OPTIONS) {
                        return Err(ONIGERR_UNDEFINED_GROUP_OPTION);
                    }
                    return self.options_group(tok, term, c, option, p, src);
                }

                b'P' if syn.is_op2(ONIG_SYN_OP2_QMARK_CAPITAL_P_NAME) => {
                    if self.pend(p) {
                        return Err(ONIGERR_END_PATTERN_IN_GROUP);
                    }
                    c = self.fetch(&mut p);
                    if c != u(b'<') {
                        return Err(ONIGERR_UNDEFINED_GROUP_OPTION);
                    }
                    np = self.named_group(c, &mut p, false)?;
                }

                b'P' | b'W' | b'D' | b'S' | b'y' => {
                    if !syn.is_op2(ONIG_SYN_OP2_OPTION_ONIGURUMA) {
                        return Err(ONIGERR_UNDEFINED_GROUP_OPTION);
                    }
                    return self.options_group(tok, term, c, option, p, src);
                }

                b'a' | b'-' | b'i' | b'm' | b's' | b'x' => {
                    return self.options_group(tok, term, c, option, p, src);
                }

                _ => return Err(ONIGERR_UNDEFINED_GROUP_OPTION),
            }
        } else if c == u(b'*') && syn.is_op2(ONIG_SYN_OP2_ASTERISK_CALLOUT_NAME) {
            self.inc(&mut p);
            let node = self.prs_callout_of_name(b')', &mut p)?;
            *src = p;
            return Ok((node, BAG));
        } else {
            if self.env.options & ONIG_OPTION_DONT_CAPTURE_GROUP != 0 {
                return self.group(tok, term, p, src);
            }
            np = self.env.tree.node_new_memory(false);
            let num = self.env.scan_env_add_mem_entry()?;
            self.set_regnum(np, num);
        }

        self.fetch_token(tok, &mut p)?;
        let target = self.prs_alts(tok, term, &mut p, false)?;
        self.env.tree[np].set_body(Some(target));

        if let NodeKind::Bag(BagNode {
            bag: BagType::Memory { regnum, .. },
            ..
        }) = self.env.tree[np].kind
        {
            // Don't move this to previous of prs_alts()
            self.env.scan_env_set_mem_node(regnum, np)?;
        }

        *src = p;
        Ok((np, BAG))
    }

    fn set_regnum(&mut self, node: NodeId, num: i32) {
        if let BagType::Memory { regnum, .. } = &mut self.env.tree[node].bag_mut().bag {
            *regnum = num;
        }
    }

    /// The `group` label.
    fn group(
        &mut self,
        tok: &mut PToken,
        term: TokenSyms,
        mut p: usize,
        src: &mut usize,
    ) -> Result<(NodeId, i32), i32> {
        self.fetch_token(tok, &mut p)?;
        let node = self.prs_alts(tok, term, &mut p, false)?;
        *src = p;
        Ok((node, GROUP))
    }

    /// The `named_group1` and `named_group2` labels: `p` is at the name, after `c`.
    fn named_group(
        &mut self,
        c: OnigCodePoint,
        p: &mut usize,
        list_capture: bool,
    ) -> Result<NodeId, i32> {
        let name = *p;
        let (name_end, _, _) = self.fetch_name(c, p, false)?;

        let num = self.env.scan_env_add_mem_entry()?;
        if list_capture && num >= MEM_STATUS_BITS_NUM {
            return Err(ONIGERR_GROUP_NUMBER_OVER_FOR_CAPTURE_HISTORY);
        }

        self.name_add(name, name_end, num)?;
        let node = self.env.tree.node_new_memory(true);
        self.set_regnum(node, num);
        if list_capture {
            mem_status_on_simple(&mut self.env.cap_history, num);
        }
        self.env.num_named += 1;
        Ok(node)
    }

    /// `(?~...)`, with `p` after the `~`.
    fn absent_group(
        &mut self,
        tok: &mut PToken,
        term: TokenSyms,
        p: &mut usize,
    ) -> Result<NodeId, i32> {
        if self.pend(*p) {
            return Err(ONIGERR_END_PATTERN_IN_GROUP);
        }

        let mut head_bar = false;
        if self.peek_is(*p, b'|') {
            // (?~|generator|absent)
            self.inc(p);
            if self.pend(*p) {
                return Err(ONIGERR_END_PATTERN_IN_GROUP);
            }

            head_bar = true;
            if self.peek_is(*p, b')') {
                // (?~|)  : range clear
                self.inc(p);
                let node = self.make_range_clear();
                self.env.flags |= PE_FLAG_HAS_ABSENT_STOPPER;
                return Ok(node);
            }
        }

        self.fetch_token(tok, p)?;
        let mut absent = self.prs_alts(tok, term, p, true)?;

        let mut expr = None;
        let mut is_range_cutter = false;
        if head_bar {
            match self.env.tree[absent].kind {
                NodeKind::Alt(ConsAltNode {
                    car,
                    cdr: Some(cdr),
                    ..
                }) => {
                    absent = car;
                    let rest = self.env.tree[cdr].cons();
                    expr = Some(if rest.cdr.is_none() { rest.car } else { cdr });
                }
                _ => {
                    is_range_cutter = true;
                    self.env.flags |= PE_FLAG_HAS_ABSENT_STOPPER;
                }
            }
        }

        Ok(self.make_absent_tree(absent, expr, is_range_cutter))
    }

    /// The groups `name_to_group_numbers` or a number refers to must be closed with
    /// `ONIG_SYN_STRICT_CHECK_BACKREF`.
    fn check_strict_backrefs(&self, backs: &[i32]) -> Result<(), i32> {
        if self.env.syntax.is_behavior(ONIG_SYN_STRICT_CHECK_BACKREF)
            && !backs.iter().all(|&b| self.is_closed_group(b))
        {
            return Err(ONIGERR_INVALID_BACKREF);
        }
        Ok(())
    }

    /// `(?(...)...)`, with `p` after the second `(`.
    fn if_else_group(
        &mut self,
        tok: &mut PToken,
        term: TokenSyms,
        p: &mut usize,
    ) -> Result<NodeId, i32> {
        if self.pend(*p) {
            return Err(ONIGERR_END_PATTERN_IN_GROUP);
        }
        let cpos = *p;
        let c = self.fetch(p);
        if self.pend(*p) {
            return Err(ONIGERR_END_PATTERN_IN_GROUP);
        }

        let condition = self.if_condition(c, cpos, p)?;
        let (condition, condition_is_checker) = match condition {
            Some(found) => found,
            None => {
                *p = cpos;
                self.fetch_token(tok, p)?;
                (self.prs_alts(tok, term, p, false)?, false)
            }
        };

        if self.pend(*p) {
            return Err(ONIGERR_END_PATTERN_IN_GROUP);
        }

        if self.peek_is(*p, b')') {
            // case: empty body: make backref checker
            if !condition_is_checker {
                return Err(ONIGERR_INVALID_IF_ELSE_SYNTAX);
            }
            self.inc(p);
            return Ok(condition);
        }

        // if-else
        let mut then_is_empty = false;
        if self.peek_is(*p, b'|') {
            self.inc(p);
            then_is_empty = true;
        }

        self.fetch_token(tok, p)?;
        let target = self.prs_alts(tok, term, p, true)?;

        let (then, els) = if then_is_empty {
            (None, Some(target))
        } else if self.env.tree[target].is_alt() {
            let ConsAltNode { car, cdr, .. } = self.env.tree[target].cons();
            let els = cdr.map(|cdr| {
                let rest = self.env.tree[cdr].cons();
                if rest.cdr.is_none() {
                    rest.car
                } else {
                    cdr
                }
            });
            (Some(car), els)
        } else {
            (Some(target), None)
        };

        Ok(self.env.tree.node_new_bag_if_else(condition, then, els))
    }

    /// A condition of `if_else_group` that is no pattern, and whether it is a back reference
    /// check; `None` is `any_condition`. `c` is at `cpos` and `p` is after it.
    #[inline(never)]
    fn if_condition(
        &mut self,
        c: OnigCodePoint,
        cpos: usize,
        p: &mut usize,
    ) -> Result<Option<(NodeId, bool)>, i32> {
        let syn = self.env.syntax;
        let mut condition = None;

        let digit = c < 128 && self.env.enc.is_code_ctype(c, ONIGENC_CTYPE_DIGIT);
        if digit || c == u(b'-') || c == u(b'+') || c == u(b'<') || c == u(b'\'') {
            let is_enclosed = c == u(b'<') || c == u(b'\'');
            if !is_enclosed {
                *p = cpos;
            }
            let prev = *p;
            let start_code = if is_enclosed { c } else { u(b'(') };
            match self.fetch_name_with_level(start_code, p) {
                Err(r) => {
                    if is_enclosed {
                        return Err(r);
                    }
                }
                Ok((name_end, mut back_num, level, num_type)) => {
                    let (backs, by_name) = if num_type != RefNum::IsNotNum {
                        if num_type == RefNum::IsRelNum {
                            back_num = self.backref_rel_to_abs(back_num);
                        }
                        if back_num <= 0 {
                            return Err(ONIGERR_INVALID_BACKREF);
                        }
                        (Groups::from(back_num), false)
                    } else {
                        (self.name_to_group_numbers(prev, name_end)?, true)
                    };
                    self.check_strict_backrefs(&backs)?;
                    let node = self.env.node_new_backref_checker(
                        &backs,
                        by_name,
                        level.is_some(),
                        level.unwrap_or(0),
                    );

                    if is_enclosed && (self.pend(*p) || self.fetch(p) != u(b')')) {
                        return Err(ONIGERR_END_PATTERN_IN_GROUP);
                    }
                    condition = Some((node, true));
                }
            }
        } else if c == u(b'?') {
            // condition part is callouts of contents: (?(?{...})THEN|ELSE)
            if syn.is_op2(ONIG_SYN_OP2_QMARK_BRACE_CALLOUT_CONTENTS)
                && !self.pend(*p)
                && self.peek_is(*p, b'{')
            {
                self.inc(p);
                let node = self.prs_callout_of_contents(b')', p)?;
                condition = Some((node, false));
            }
        } else if c == u(b'*') && syn.is_op2(ONIG_SYN_OP2_ASTERISK_CALLOUT_NAME) {
            let node = self.prs_callout_of_name(b')', p)?;
            condition = Some((node, false));
        }
        Ok(condition)
    }

    /// The `options_start` label: `c` is the first option letter and `p` is after it.
    fn options_group(
        &mut self,
        tok: &mut PToken,
        term: TokenSyms,
        mut c: OnigCodePoint,
        mut option: OnigOptionType,
        mut p: usize,
        src: &mut usize,
    ) -> Result<(NodeId, i32), i32> {
        let syn = self.env.syntax;
        let enc = self.env.enc;
        let undefined = ONIGERR_UNDEFINED_GROUP_OPTION;
        let oniguruma = syn.is_op2(ONIG_SYN_OP2_OPTION_ONIGURUMA);
        let whole = syn.is_behavior(ONIG_SYN_WHOLE_OPTIONS);
        let mut whole_options = false;
        let mut neg = false;
        loop {
            match u8::try_from(c).unwrap_or(0) {
                b':' | b')' => {}
                b'-' => neg = true,
                b'x' => option_negate(&mut option, ONIG_OPTION_EXTEND, neg),
                b'i' => option_negate(&mut option, ONIG_OPTION_IGNORECASE, neg),
                b's' => {
                    if !syn.is_op2(ONIG_SYN_OP2_OPTION_PERL) {
                        return Err(undefined);
                    }
                    option_negate(&mut option, ONIG_OPTION_MULTILINE, neg);
                }
                b'm' => {
                    if syn.is_op2(ONIG_SYN_OP2_OPTION_PERL) {
                        option_negate(&mut option, ONIG_OPTION_SINGLELINE, !neg);
                    } else if syn.is_op2(ONIG_SYN_OP2_OPTION_ONIGURUMA | ONIG_SYN_OP2_OPTION_RUBY) {
                        option_negate(&mut option, ONIG_OPTION_MULTILINE, neg);
                    } else {
                        return Err(undefined);
                    }
                }
                d @ (b'W' | b'D' | b'S' | b'P') => {
                    if !oniguruma {
                        return Err(undefined);
                    }
                    let flag = match d {
                        b'W' => ONIG_OPTION_WORD_IS_ASCII,
                        b'D' => ONIG_OPTION_DIGIT_IS_ASCII,
                        b'S' => ONIG_OPTION_SPACE_IS_ASCII,
                        _ => ONIG_OPTION_POSIX_IS_ASCII,
                    };
                    option_negate(&mut option, flag, neg);
                }
                b'y' => {
                    // y{g}, y{w}
                    if !oniguruma || neg {
                        return Err(undefined);
                    }
                    if self.pend(p) {
                        return Err(ONIGERR_END_PATTERN_IN_GROUP);
                    }
                    if !self.peek_is(p, b'{') {
                        return Err(undefined);
                    }
                    self.inc(&mut p);
                    if self.pend(p) {
                        return Err(ONIGERR_END_PATTERN_IN_GROUP);
                    }
                    c = self.fetch(&mut p);
                    let egc = ONIG_OPTION_TEXT_SEGMENT_EXTENDED_GRAPHEME_CLUSTER;
                    let word = ONIG_OPTION_TEXT_SEGMENT_WORD;
                    let (on, off) = match u8::try_from(c).unwrap_or(0) {
                        b'g' => (egc, word),
                        b'w' => (word, egc),
                        _ => return Err(undefined),
                    };
                    if !enc.is_unicode_encoding() {
                        return Err(undefined);
                    }
                    option_negate(&mut option, on, false);
                    option_negate(&mut option, off, true);
                    if self.pend(p) {
                        return Err(ONIGERR_END_PATTERN_IN_GROUP);
                    }
                    c = self.fetch(&mut p);
                    if c != u(b'}') {
                        return Err(undefined);
                    }
                }
                b'a' => {
                    if !syn.is_behavior(ONIG_SYN_PYTHON) {
                        return Err(undefined);
                    }
                    option_negate(&mut option, ONIG_OPTION_POSIX_IS_ASCII, neg);
                }
                d @ (b'C' | b'I' | b'L') => {
                    if !whole {
                        return Err(undefined);
                    }
                    if neg {
                        return Err(ONIGERR_INVALID_GROUP_OPTION);
                    }
                    let flag = match d {
                        b'C' => ONIG_OPTION_DONT_CAPTURE_GROUP,
                        b'I' => ONIG_OPTION_IGNORECASE_IS_ASCII,
                        _ => ONIG_OPTION_FIND_LONGEST,
                    };
                    option_negate(&mut option, flag, neg);
                    whole_options = true;
                }
                _ => return Err(undefined),
            }

            if c == u(b')') {
                let node = self.env.tree.node_new_option(option);
                if whole_options {
                    self.set_whole_options(option)?;
                    self.env.tree[node].status |= ND_ST_WHOLE_OPTIONS;
                }
                *src = p;
                return Ok((node, OPTION_ONLY));
            } else if c == u(b':') {
                let prev = self.env.options;
                self.env.options = option;
                if whole_options {
                    self.set_whole_options(option)?;
                }
                self.fetch_token(tok, &mut p)?;
                let target = self.prs_alts(tok, term, &mut p, false);
                self.env.options = prev;
                let target = target?;

                let node = self.env.tree.node_new_option(option);
                self.env.tree[node].set_body(Some(target));
                self.env.tree[node].status |= ND_ST_WHOLE_OPTIONS;
                *src = p;
                return Ok((node, BAG));
            }

            if self.pend(p) {
                return Err(ONIGERR_END_PATTERN_IN_GROUP);
            }
            c = self.fetch(&mut p);
        }
    }
}
