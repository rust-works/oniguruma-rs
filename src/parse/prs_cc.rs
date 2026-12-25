//! Character classes and properties: `prs_cc` and what it calls.

use super::cclass::{self, and_cclass, bitset_set_range, or_cclass};
use super::node::*;
use super::token::{PToken, TokenSyms};
use super::Parser;
use crate::enc::{onigenc_step, onigenc_with_ascii_strncmp, ONIGENC_CODE_TO_MBC_MAXLEN};
use crate::syntax::*;
use crate::types::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CState {
    Value,
    Range,
    Complete,
    Start,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CVal {
    Undef,
    /// single byte
    Sb,
    /// multi-byte
    Mb,
    /// character property
    CProp,
}

const POSIX_BRACKETS: [(&[u8], OnigCtype); 14] = [
    (b"alnum", ONIGENC_CTYPE_ALNUM),
    (b"alpha", ONIGENC_CTYPE_ALPHA),
    (b"blank", ONIGENC_CTYPE_BLANK),
    (b"cntrl", ONIGENC_CTYPE_CNTRL),
    (b"digit", ONIGENC_CTYPE_DIGIT),
    (b"graph", ONIGENC_CTYPE_GRAPH),
    (b"lower", ONIGENC_CTYPE_LOWER),
    (b"print", ONIGENC_CTYPE_PRINT),
    (b"punct", ONIGENC_CTYPE_PUNCT),
    (b"space", ONIGENC_CTYPE_SPACE),
    (b"upper", ONIGENC_CTYPE_UPPER),
    (b"xdigit", ONIGENC_CTYPE_XDIGIT),
    (b"ascii", ONIGENC_CTYPE_ASCII),
    (b"word", ONIGENC_CTYPE_WORD),
];

/// The values `prs_cc` holds between tokens.
struct CcValues {
    from: OnigCodePoint,
    typ: CVal,
    state: CState,
}

impl Parser<'_> {
    /// Whether `c` occurs from `p` on. As in C's `code_exist_check`, an escape does not make
    /// the next character be skipped.
    fn code_exist_check(&self, c: OnigCodePoint, mut p: usize) -> bool {
        while !self.pend(p) {
            if self.fetch(&mut p) == c {
                return true;
            }
        }
        false
    }

    fn prs_posix_bracket(&mut self, cc: &mut CClassNode, src: &mut usize) -> Result<(), i32> {
        let enc = self.env.enc;
        let end = self.s.len();
        let mut p = *src;

        let mut not = false;
        if self.peek_is(p, b'^') {
            self.inc(&mut p);
            not = true;
        }

        for (name, ctype) in POSIX_BRACKETS {
            if onigenc_with_ascii_strncmp(enc, self.s, p, end, name, name.len()) == 0 {
                p = onigenc_step(enc, self.s, p, end, name.len() as i32).unwrap_or(end);
                if onigenc_with_ascii_strncmp(enc, self.s, p, end, b":]", 2) != 0 {
                    break;
                }

                self.env.add_ctype_to_cc(cc, ctype as i32, not)?;

                self.inc(&mut p);
                self.inc(&mut p);
                *src = p;
                return Ok(());
            }
        }

        Err(ONIGERR_INVALID_POSIX_BRACKET_TYPE)
    }

    /// The property name at `src`, up to `}`.
    fn fetch_char_property_to_ctype(&mut self, src: &mut usize) -> Result<OnigCtype, i32> {
        let mut p = *src;
        let start = p;

        while !self.pend(p) {
            let prev = p;
            let c = self.fetch(&mut p);
            if c == u32::from(b'}') {
                let r = self.env.enc.property_name_to_ctype(self.s, start, prev);
                if r >= 0 {
                    *src = p;
                    return Ok(r as OnigCtype);
                }
                self.set_error_string(*src, prev);
                return Err(r);
            } else if c == u32::from(b'(')
                || c == u32::from(b')')
                || c == u32::from(b'{')
                || c == u32::from(b'|')
            {
                break;
            }
        }

        Err(ONIGERR_END_PATTERN_WITH_UNMATCHED_PARENTHESIS)
    }

    pub(super) fn prs_char_property(
        &mut self,
        tok: &mut PToken,
        src: &mut usize,
    ) -> Result<NodeId, i32> {
        let ctype = self.fetch_char_property_to_ctype(src)?;

        if ctype == ONIGENC_CTYPE_WORD {
            return Ok(self
                .env
                .tree
                .node_new_ctype(ctype as i32, tok.prop.not, self.env.options));
        }

        let mut cc = CClassNode::default();
        self.env.add_ctype_to_cc(&mut cc, ctype as i32, false)?;
        if tok.prop.not {
            cc.set_not();
        }
        Ok(self.env.tree.add(NodeKind::CClass(cc)))
    }

    fn cc_cprop_next(&mut self, cc: &mut CClassNode, v: &mut CcValues) -> Result<(), i32> {
        if v.state == CState::Range {
            return Err(ONIGERR_CHAR_CLASS_VALUE_AT_END_OF_RANGE);
        }

        if v.state == CState::Value {
            if v.typ == CVal::Sb {
                bitset_set_bit(&mut cc.bs, v.from);
            } else if v.typ == CVal::Mb {
                self.env.add_code_range(&mut cc.mbuf, v.from, v.from)?;
            }
        }

        v.state = CState::Value;
        v.typ = CVal::CProp;
        Ok(())
    }

    fn cc_char_next(
        &mut self,
        cc: &mut CClassNode,
        v: &mut CcValues,
        to: OnigCodePoint,
        intype: CVal,
    ) -> Result<(), i32> {
        match v.state {
            CState::Value => {
                if v.typ == CVal::Sb {
                    if v.from > 0xff {
                        return Err(ONIGERR_INVALID_CODE_POINT_VALUE);
                    }
                    bitset_set_bit(&mut cc.bs, v.from);
                } else if v.typ == CVal::Mb {
                    self.env.add_code_range(&mut cc.mbuf, v.from, v.from)?;
                }
            }

            CState::Range => {
                let allow_empty = self
                    .env
                    .syntax
                    .is_behavior(ONIG_SYN_ALLOW_EMPTY_RANGE_IN_CC);
                if intype == v.typ {
                    if intype == CVal::Sb {
                        if v.from > 0xff || to > 0xff {
                            return Err(ONIGERR_INVALID_CODE_POINT_VALUE);
                        }
                        if v.from <= to {
                            bitset_set_range(&mut cc.bs, v.from as i32, to as i32);
                        } else if !allow_empty {
                            return Err(ONIGERR_EMPTY_RANGE_IN_CHAR_CLASS);
                        }
                    } else {
                        self.env.add_code_range(&mut cc.mbuf, v.from, to)?;
                    }
                } else if v.from <= to {
                    bitset_set_range(&mut cc.bs, v.from as i32, to.min(0xff) as i32);
                    self.env.add_code_range(&mut cc.mbuf, v.from, to)?;
                } else if !allow_empty {
                    return Err(ONIGERR_EMPTY_RANGE_IN_CHAR_CLASS);
                }
                v.state = CState::Complete;
            }

            CState::Complete | CState::Start => v.state = CState::Value,
        }

        v.from = to;
        v.typ = intype;
        Ok(())
    }

    /// Adds the pending value, as `cc_char_next(cc, &curr_code, 0, .., curr_type, ..)` does.
    fn cc_flush(&mut self, cc: &mut CClassNode, v: &mut CcValues) -> Result<(), i32> {
        let typ = v.typ;
        self.cc_char_next(cc, v, 0, typ)
    }

    /// A class, from after its `[` to after its `]`.
    pub(super) fn prs_cc(&mut self, tok: &mut PToken, src: &mut usize) -> Result<NodeId, i32> {
        self.enter()?;

        let mut v = CcValues {
            from: 0,
            typ: CVal::Undef,
            state: CState::Start,
        };
        let mut r = self.fetch_token_cc(tok, src, false);
        let neg = if r == Ok(TokenSyms::Char) && tok.code == u32::from(b'^') && !tok.escaped {
            r = self.fetch_token_cc(tok, src, false);
            true
        } else {
            false
        };

        let mut r = r?;
        if r == TokenSyms::CcClose {
            if !self.code_exist_check(u32::from(b']'), *src) {
                return Err(ONIGERR_EMPTY_CHAR_CLASS);
            }
            tok.typ = TokenSyms::Char; // allow []...]
            r = TokenSyms::Char;
        }

        let mut cc = CClassNode::default();
        let mut prev_cc: Option<CClassNode> = None;
        let mut and_start = false;

        let mut p = *src;
        while r != TokenSyms::CcClose {
            let mut fetched = false;
            // `val_entry`: a code point to add.
            let mut value: Option<OnigCodePoint> = None;
            match r {
                TokenSyms::Char => self.cc_any_char(&mut cc, &mut v, tok.code)?,

                TokenSyms::CrudeByte => {
                    let enc = self.env.enc;
                    let in_code;
                    let in_type;
                    // tok.base_num != 0 : octal or hexadec.
                    if !enc.is_singlebyte() && tok.base_num != 0 {
                        let mut buf = [0u8; ONIGENC_CODE_TO_MBC_MAXLEN];
                        let psave = p;
                        let base_num = tok.base_num;

                        buf[0] = tok.byte;
                        let mut i = 1;
                        while i < enc.max_enc_len() {
                            let t = self.fetch_token_cc(tok, &mut p, false)?;
                            if t != TokenSyms::CrudeByte || tok.base_num != base_num {
                                fetched = true;
                                break;
                            }
                            buf[i] = tok.byte;
                            i += 1;
                        }

                        let len = enc.mbc_enc_len(&buf, 0);
                        if i < len {
                            return Err(ONIGERR_TOO_SHORT_MULTI_BYTE_STRING);
                        } else if i > len {
                            // fetch back
                            p = psave;
                            for _ in 1..len {
                                self.fetch_token_cc(tok, &mut p, false)?;
                            }
                            fetched = false;
                        }

                        // C keeps the count in `i`, which fetching back leaves equal to `len`.
                        if len == 1 {
                            in_code = OnigCodePoint::from(buf[0]);
                            in_type = CVal::Sb;
                        } else {
                            if !enc.is_valid_mbc_string(&buf, 0, len) {
                                return Err(ONIGERR_INVALID_WIDE_CHAR_VALUE);
                            }
                            in_code = enc.mbc_to_code(&buf, 0, buf.len());
                            in_type = CVal::Mb;
                        }
                    } else {
                        in_code = OnigCodePoint::from(tok.byte);
                        in_type = CVal::Sb;
                    }
                    self.cc_char_next(&mut cc, &mut v, in_code, in_type)?;
                }

                TokenSyms::CodePoint => value = Some(tok.code),

                TokenSyms::CcPosixBracketOpen => {
                    self.prs_posix_bracket(&mut cc, &mut p)?;
                    self.cc_cprop_next(&mut cc, &mut v)?;
                }

                TokenSyms::CharType => {
                    self.env
                        .add_ctype_to_cc(&mut cc, tok.prop.ctype as i32, tok.prop.not)?;
                    self.cc_cprop_next(&mut cc, &mut v)?;
                }

                TokenSyms::CharProperty => {
                    let ctype = self.fetch_char_property_to_ctype(&mut p)?;
                    self.env
                        .add_ctype_to_cc(&mut cc, ctype as i32, tok.prop.not)?;
                    self.cc_cprop_next(&mut cc, &mut v)?;
                }

                TokenSyms::CcRange => {
                    let dash = u32::from(b'-');
                    if v.state == CState::Value {
                        let t = self.fetch_token_cc(tok, &mut p, true)?;
                        fetched = true;
                        if t == TokenSyms::CcClose || t == TokenSyms::CcAnd {
                            value = Some(dash); // allow [x-]
                        } else {
                            if v.typ == CVal::CProp {
                                return Err(ONIGERR_UNMATCHED_RANGE_SPECIFIER_IN_CHAR_CLASS);
                            }
                            v.state = CState::Range;
                        }
                    } else if v.state == CState::Start {
                        // [-xa] is allowed
                        let code = tok.code;
                        self.fetch_token_cc(tok, &mut p, false)?;
                        fetched = true;
                        value = Some(code);
                    } else if v.state == CState::Range {
                        // [!--] is allowed
                        self.cc_any_char(&mut cc, &mut v, tok.code)?;
                    } else {
                        // CState::Complete
                        let t = self.fetch_token_cc(tok, &mut p, false)?;
                        fetched = true;
                        // [a-b-], and [0-9-a] as [0-9\-a]
                        if t == TokenSyms::CcClose
                            || t == TokenSyms::CcAnd
                            || self
                                .env
                                .syntax
                                .is_behavior(ONIG_SYN_ALLOW_DOUBLE_RANGE_OP_IN_CC)
                        {
                            value = Some(dash);
                        } else {
                            return Err(ONIGERR_UNMATCHED_RANGE_SPECIFIER_IN_CHAR_CLASS);
                        }
                    }
                }

                TokenSyms::CcOpenCc => {
                    if v.state == CState::Value {
                        self.cc_flush(&mut cc, &mut v)?;
                    }
                    v.state = CState::Complete;

                    let anode = self.prs_cc(tok, &mut p)?;
                    let acc = self.env.tree[anode].cclass().clone();
                    or_cclass(&mut cc, &acc, self.env.enc)?;
                }

                TokenSyms::CcAnd => {
                    if v.state == CState::Value {
                        self.cc_flush(&mut cc, &mut v)?;
                    }
                    and_start = true;
                    v.state = CState::Start;

                    let done = core::mem::take(&mut cc);
                    match &mut prev_cc {
                        Some(prev) => and_cclass(prev, &done, self.env.enc)?,
                        None => prev_cc = Some(done),
                    }
                }

                TokenSyms::Eot => return Err(ONIGERR_PREMATURE_END_OF_CHAR_CLASS),
                _ => return Err(ONIGERR_PARSER_BUG),
            }

            if let Some(in_code) = value {
                let enc = self.env.enc;
                let len = enc.code_to_mbclen(in_code);
                if len < 0
                    && (v.state != CState::Range
                        || !self
                            .env
                            .syntax
                            .is_behavior(ONIG_SYN_ALLOW_INVALID_CODE_END_OF_RANGE_IN_CC)
                        || in_code < 0x100
                        || enc.max_enc_len() == 1)
                {
                    return Err(len);
                }
                let in_type = if len == 1 { CVal::Sb } else { CVal::Mb };
                self.cc_char_next(&mut cc, &mut v, in_code, in_type)?;
            }

            r = if fetched {
                tok.typ
            } else {
                self.fetch_token_cc(tok, &mut p, v.state == CState::Range)?
            };
        }
        // Only C's warnings read it.
        let _ = and_start;

        if v.state == CState::Value {
            self.cc_flush(&mut cc, &mut v)?;
        }

        if let Some(mut prev) = prev_cc {
            and_cclass(&mut prev, &cc, self.env.enc)?;
            cc = prev;
        }

        if neg {
            cc.set_not();
        } else {
            cc.clear_not();
        }
        if cc.is_not()
            && self
                .env
                .syntax
                .is_behavior(ONIG_SYN_NOT_NEWLINE_IN_NEGATIVE_CC)
        {
            let is_empty = cc.mbuf.is_none() && cc.bs.iter().all(|&w| w == 0);
            let newline = u32::from(crate::enc::NEWLINE_CODE);
            if !is_empty
                && self
                    .env
                    .enc
                    .is_code_ctype(newline, ONIGENC_CTYPE_NEWLINE)
            {
                if self.env.enc.code_to_mbclen(newline) == 1 {
                    bitset_set_bit(&mut cc.bs, newline);
                } else {
                    let _ = cclass::add_code_range_to_buf(&mut cc.mbuf, newline, newline);
                }
            }
        }
        *src = p;
        self.env.parse_depth -= 1;
        Ok(self.env.tree.add(NodeKind::CClass(cc)))
    }

    /// The `any_char_in` label.
    fn cc_any_char(
        &mut self,
        cc: &mut CClassNode,
        v: &mut CcValues,
        code: OnigCodePoint,
    ) -> Result<(), i32> {
        let len = self.env.enc.code_to_mbclen(code);
        if len < 0 {
            return Err(len);
        }
        let in_type = if len == 1 { CVal::Sb } else { CVal::Mb };
        self.cc_char_next(cc, v, code, in_type)
    }
}
