//! The tokenizer of `regparse.c`: `fetch_token`, `fetch_token_cc` and what they call.
//!
//! `PFETCH(c)` is [`Parser::fetch`] with the previous position saved in `prev`; `PUNFETCH` is
//! `p = prev`; `PINC` is [`Parser::inc`].

// The nesting is C's.
#![allow(clippy::collapsible_if, clippy::collapsible_match)]

use crate::bytes::Groups;

use super::Parser;
use crate::syntax::*;
use crate::types::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum TokenSyms {
    #[default]
    Eot,
    CrudeByte,
    Char,
    String,
    CodePoint,
    Anychar,
    CharType,
    Backref,
    Call,
    Anchor,
    Repeat,
    Interval,
    /// SQL `%` == `.*`
    AnycharAnytime,
    Alt,
    SubexpOpen,
    SubexpClose,
    OpenCc,
    QuoteOpen,
    CharProperty,
    Keep,
    GeneralNewline,
    NoNewline,
    TrueAnychar,
    TextSegment,
    // in cc
    CcClose,
    CcRange,
    CcPosixBracketOpen,
    CcAnd,
    CcOpenCc,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Repeat {
    pub lower: i32,
    pub upper: i32,
    pub greedy: bool,
    pub possessive: bool,
}

#[derive(Debug, Clone, Default)]
pub(super) struct TokBackref {
    /// `num` groups: `ref1` alone when `refs` is empty.
    pub refs: Groups,
    pub by_name: bool,
    pub exist_level: bool,
    /// `\k<name+n>`
    pub level: i32,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct TokCall {
    pub name: usize,
    pub name_end: usize,
    pub gnum: i32,
    pub by_number: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Prop {
    pub ctype: OnigCtype,
    pub not: bool,
}

/// `PToken`. C's union is separate fields here; no branch reads a member another one wrote.
#[derive(Debug, Clone, Default)]
pub(super) struct PToken {
    pub typ: TokenSyms,
    pub code_point_continue: bool,
    pub escaped: bool,
    /// is number: 8, 16 (used in [....])
    pub base_num: i32,
    pub backp: usize,
    pub byte: u8,
    pub code: OnigCodePoint,
    /// `anchor` and `subtype`.
    pub anchor: u32,
    pub repeat: Repeat,
    pub backref: TokBackref,
    pub call: TokCall,
    pub prop: Prop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)] // C's names
pub(super) enum RefNum {
    IsNotNum,
    IsAbsNum,
    IsRelNum,
}

const CPS_EMPTY: i32 = 0;
const CPS_START: i32 = 1;
const CPS_RANGE: i32 = 2;

/// What `get_next_code_point` found.
enum NextCode {
    Code(OnigCodePoint),
    EndOfSequence,
    Range,
}

/// What `fetch_interval` found.
#[derive(PartialEq, Eq)]
enum IntervalKind {
    /// `{n,m}`
    Normal,
    /// `{n}`
    Fixed,
    /// Not an interval: the brace is a normal character.
    NotInterval,
}

fn get_name_end_code_point(start: OnigCodePoint) -> OnigCodePoint {
    match start {
        0x3c => 0x3e, // < >
        0x27 => 0x27, // ' '
        0x28 => 0x29, // ( )
        _ => 0,
    }
}

fn is_code_point_divide(c: OnigCodePoint) -> bool {
    c == u32::from(b' ') || c == u32::from(b'\n')
}

const fn u(c: u8) -> OnigCodePoint {
    c as OnigCodePoint
}

impl Parser<'_, '_> {
    #[inline]
    pub(super) fn pend(&self, p: usize) -> bool {
        p >= self.s.len()
    }

    /// `PINC`.
    #[inline]
    pub(super) fn inc(&self, p: &mut usize) {
        if self.s.get(*p).is_some_and(|&b| b < 0xc0) {
            *p += 1;
        } else {
            *p += self.env.enc.mbc_enc_len(self.s, *p);
        }
    }

    /// `PFETCH_S`. Bytes `< 0xc0` are always single-byte and decode to themselves in both UTF-8
    /// and ASCII; bytes `>= 0xc0` go through the encoding so overlong UTF-8 is preserved.
    #[inline]
    pub(super) fn fetch(&self, p: &mut usize) -> OnigCodePoint {
        if let Some(&b) = self.s.get(*p) {
            if b < 0xc0 {
                *p += 1;
                return OnigCodePoint::from(b);
            }
        }
        let c = self.env.enc.mbc_to_code(self.s, *p, self.s.len());
        self.inc(p);
        c
    }

    /// `PPEEK`.
    #[inline]
    pub(super) fn peek(&self, p: usize) -> OnigCodePoint {
        if let Some(&b) = self.s.get(p) {
            if b < 0xc0 {
                return OnigCodePoint::from(b);
            }
            self.env.enc.mbc_to_code(self.s, p, self.s.len())
        } else {
            0
        }
    }

    #[inline]
    pub(super) fn peek_is(&self, p: usize, c: u8) -> bool {
        match self.s.get(p) {
            Some(&b) if b < 0xc0 => b == c,
            Some(_) => self.env.enc.mbc_to_code(self.s, p, self.s.len()) == u(c),
            None => c == 0,
        }
    }

    fn is_code_digit(&self, c: OnigCodePoint) -> bool {
        self.env.enc.is_code_ctype(c, ONIGENC_CTYPE_DIGIT)
    }

    fn is_code_digit_ascii(&self, c: OnigCodePoint) -> bool {
        c < 128 && self.is_code_digit(c)
    }

    fn is_code_xdigit_ascii(&self, c: OnigCodePoint) -> bool {
        c < 128 && self.env.enc.is_code_ctype(c, ONIGENC_CTYPE_XDIGIT)
    }

    fn is_code_word(&self, c: OnigCodePoint) -> bool {
        self.env.enc.is_code_word(c)
    }

    fn mc_esc(&self) -> OnigCodePoint {
        self.env.syntax.meta_char_table.esc
    }

    /// -1 is overflow.
    pub(super) fn scan_number(&self, src: &mut usize, end: usize) -> i32 {
        let mut p = *src;
        let mut num: i32 = 0;
        while p < end {
            let prev = p;
            let c = self.fetch(&mut p);
            if self.is_code_digit_ascii(c) {
                let val = (c - u(b'0')) as i32;
                if (i32::MAX - val) / 10 < num {
                    return -1; // overflow
                }
                num = num * 10 + val;
            } else {
                p = prev;
                break;
            }
        }
        *src = p;
        num
    }

    fn scan_hexadecimal_number(
        &self,
        src: &mut usize,
        minlen: u32,
        maxlen: u32,
    ) -> Result<OnigCodePoint, i32> {
        let mut p = *src;
        let mut code: u32 = 0;
        let mut n = 0;
        while !self.pend(p) && n < maxlen {
            let prev = p;
            let c = self.fetch(&mut p);
            if self.is_code_xdigit_ascii(c) {
                n += 1;
                let val = if self.is_code_digit_ascii(c) {
                    c - u(b'0')
                } else if self.env.enc.is_code_ctype(c, ONIGENC_CTYPE_UPPER) {
                    c - u(b'A') + 10
                } else {
                    c - u(b'a') + 10
                };
                if (u32::MAX - val) / 16 < code {
                    return Err(ONIGERR_TOO_BIG_NUMBER); // overflow
                }
                code = (code << 4) + val;
            } else {
                p = prev;
                break;
            }
        }
        if n < minlen {
            return Err(ONIGERR_INVALID_CODE_POINT_VALUE);
        }
        *src = p;
        Ok(code)
    }

    fn scan_octal_number(
        &self,
        src: &mut usize,
        minlen: u32,
        maxlen: u32,
    ) -> Result<OnigCodePoint, i32> {
        let mut p = *src;
        let mut code: u32 = 0;
        let mut n = 0;
        while !self.pend(p) && n < maxlen {
            let prev = p;
            let c = self.fetch(&mut p);
            if self.is_code_digit_ascii(c) && c < u(b'8') {
                n += 1;
                let val = c - u(b'0');
                if (u32::MAX - val) / 8 < code {
                    return Err(ONIGERR_TOO_BIG_NUMBER); // overflow
                }
                code = (code << 3) + val;
            } else {
                p = prev;
                break;
            }
        }
        if n < minlen {
            return Err(ONIGERR_INVALID_CODE_POINT_VALUE);
        }
        *src = p;
        Ok(code)
    }

    fn scan_number_of_base(
        &self,
        src: &mut usize,
        minlen: u32,
        base: i32,
    ) -> Result<OnigCodePoint, i32> {
        match base {
            16 => self.scan_hexadecimal_number(src, minlen, 8),
            8 => self.scan_octal_number(src, minlen, 11),
            _ => Err(ONIGERR_INVALID_CODE_POINT_VALUE),
        }
    }

    /// The error for a code point that runs on into another one.
    fn after_digit_error(&self, c: OnigCodePoint, base: i32) -> i32 {
        if (base == 16 && self.is_code_xdigit_ascii(c))
            || (base == 8 && self.is_code_digit_ascii(c) && c < u(b'8'))
        {
            ONIGERR_TOO_LONG_WIDE_CHAR_VALUE
        } else {
            ONIGERR_INVALID_CODE_POINT_VALUE
        }
    }

    fn check_code_point_sequence_cc(
        &self,
        mut p: usize,
        base: i32,
        mut state: i32,
    ) -> Result<i32, i32> {
        let mut end_digit = false;
        let mut n = 0;
        while !self.pend(p) {
            let mut prev = p;
            let mut c = self.fetch(&mut p);
            if c == u(b'}') {
                if state == CPS_RANGE {
                    return Err(ONIGERR_INVALID_CODE_POINT_VALUE);
                }
                return Ok(n);
            }

            if is_code_point_divide(c) {
                while !self.pend(p) {
                    prev = p;
                    c = self.fetch(&mut p);
                    if !is_code_point_divide(c) {
                        break;
                    }
                }
                if is_code_point_divide(c) {
                    return Err(ONIGERR_INVALID_CODE_POINT_VALUE);
                }
            } else if c != u(b'-') && end_digit {
                return Err(self.after_digit_error(c, base));
            }

            if c == u(b'}') {
                if state == CPS_RANGE {
                    return Err(ONIGERR_INVALID_CODE_POINT_VALUE);
                }
                return Ok(n);
            }
            if c == u(b'-') {
                if state != CPS_START || self.pend(p) {
                    return Err(ONIGERR_INVALID_CODE_POINT_VALUE);
                }
                end_digit = false;
                state = CPS_RANGE;
                continue;
            }

            p = prev;
            self.scan_number_of_base(&mut p, 1, base)?;
            n += 1;
            end_digit = true;
            state = if state == CPS_RANGE {
                CPS_EMPTY
            } else {
                CPS_START
            };
        }
        Err(ONIGERR_INVALID_CODE_POINT_VALUE)
    }

    fn check_code_point_sequence(&self, mut p: usize, base: i32) -> Result<i32, i32> {
        let mut end_digit = false;
        let mut n = 0;
        while !self.pend(p) {
            let mut prev = p;
            let mut c = self.fetch(&mut p);
            if c == u(b'}') {
                return Ok(n);
            }

            if is_code_point_divide(c) {
                while !self.pend(p) {
                    prev = p;
                    c = self.fetch(&mut p);
                    if !is_code_point_divide(c) {
                        break;
                    }
                }
                if is_code_point_divide(c) {
                    return Err(ONIGERR_INVALID_CODE_POINT_VALUE);
                }
            } else if end_digit {
                return Err(self.after_digit_error(c, base));
            }

            if c == u(b'}') {
                return Ok(n);
            }

            p = prev;
            self.scan_number_of_base(&mut p, 1, base)?;
            n += 1;
            end_digit = true;
        }
        Err(ONIGERR_INVALID_CODE_POINT_VALUE)
    }

    fn get_next_code_point(
        &self,
        src: &mut usize,
        base: i32,
        in_cc: bool,
    ) -> Result<NextCode, i32> {
        let mut p = *src;
        while !self.pend(p) {
            let prev = p;
            let c = self.fetch(&mut p);
            if !is_code_point_divide(c) {
                if c == u(b'}') {
                    *src = p;
                    return Ok(NextCode::EndOfSequence);
                } else if c == u(b'-') && in_cc {
                    *src = p;
                    return Ok(NextCode::Range);
                }
                p = prev;
                break;
            } else if self.pend(p) {
                return Err(ONIGERR_INVALID_CODE_POINT_VALUE);
            }
        }
        let code = self.scan_number_of_base(&mut p, 1, base)?;
        *src = p;
        Ok(NextCode::Code(code))
    }

    fn fetch_interval(&self, src: &mut usize, tok: &mut PToken) -> Result<IntervalKind, i32> {
        let syn = self.env.syntax;
        let end = self.s.len();
        let mut p = *src;
        let mut r = IntervalKind::Normal;
        let mut non_low = false;
        let syn_allow = syn.is_behavior(ONIG_SYN_ALLOW_INVALID_INTERVAL);

        if self.pend(p) {
            if syn_allow {
                return Ok(IntervalKind::NotInterval); // "....{" : OK!
            }
            return Err(ONIGERR_END_PATTERN_AT_LEFT_BRACE);
        }

        if !syn_allow {
            let c = self.peek(p);
            if c == u(b')') || c == u(b'(') || c == u(b'|') {
                return Err(ONIGERR_END_PATTERN_AT_LEFT_BRACE);
            }
        }

        let invalid = || {
            if syn_allow {
                Ok(IntervalKind::NotInterval)
            } else {
                Err(ONIGERR_INVALID_REPEAT_RANGE_PATTERN)
            }
        };

        let mut low = self.scan_number(&mut p, end);
        if !(0..=ONIG_MAX_REPEAT_NUM).contains(&low) {
            return Err(ONIGERR_TOO_BIG_NUMBER_FOR_REPEAT_RANGE);
        }

        if p == *src {
            // can't read low
            if syn.is_behavior(ONIG_SYN_ALLOW_INTERVAL_LOW_ABBREV) {
                // allow {,n} as {0,n}
                low = 0;
                non_low = true;
            } else {
                return invalid();
            }
        }

        if self.pend(p) {
            return invalid();
        }
        let prev_c = p;
        let c = self.fetch(&mut p);
        let mut up;
        if c == u(b',') {
            let prev = p;
            up = self.scan_number(&mut p, end);
            if !(0..=ONIG_MAX_REPEAT_NUM).contains(&up) {
                return Err(ONIGERR_TOO_BIG_NUMBER_FOR_REPEAT_RANGE);
            }
            if p == prev {
                if non_low {
                    return invalid();
                }
                up = INFINITE_REPEAT; // {n,} : {n,infinite}
            }
        } else {
            if non_low {
                return invalid();
            }
            p = prev_c;
            up = low; // {n} : exact n times
            r = IntervalKind::Fixed;
        }

        if self.pend(p) {
            return invalid();
        }
        let mut c = self.fetch(&mut p);
        if syn.is_op(ONIG_SYN_OP_ESC_BRACE_INTERVAL) {
            if c != self.mc_esc() || self.pend(p) {
                return invalid();
            }
            c = self.fetch(&mut p);
        }
        if c != u(b'}') {
            return invalid();
        }

        if up != INFINITE_REPEAT && low > up {
            // {n,m}+ supported case
            if syn.is_op2(ONIG_SYN_OP2_PLUS_POSSESSIVE_INTERVAL) {
                return Err(ONIGERR_UPPER_SMALLER_THAN_LOWER_IN_REPEAT_RANGE);
            }
            tok.repeat.possessive = true;
            core::mem::swap(&mut low, &mut up);
        } else {
            tok.repeat.possessive = false;
        }

        tok.typ = TokenSyms::Interval;
        tok.repeat.lower = low;
        tok.repeat.upper = up;
        *src = p;
        Ok(r)
    }

    fn conv_backslash_value(&self, c: OnigCodePoint) -> OnigCodePoint {
        if self.env.syntax.is_op(ONIG_SYN_OP_ESC_CONTROL_CHARS) {
            match char::from_u32(c) {
                Some('n') => return u(b'\n'),
                Some('t') => return u(b'\t'),
                Some('r') => return u(b'\r'),
                Some('f') => return 0x0c,
                Some('a') => return 0x07,
                Some('b') => return 0x08,
                Some('e') => return 0x1b,
                Some('v') => {
                    if self.env.syntax.is_op2(ONIG_SYN_OP2_ESC_V_VTAB) {
                        return 0x0b;
                    }
                }
                _ => {}
            }
        }
        c
    }

    /// `\M-`, `\C-`, `\c`, or `\...`
    fn fetch_escaped_value_raw(&self, src: &mut usize) -> Result<OnigCodePoint, i32> {
        let syn = self.env.syntax;
        let mut p = *src;

        if self.pend(p) {
            return Err(ONIGERR_END_PATTERN_AT_ESCAPE);
        }

        let mut c = self.fetch(&mut p);
        let mut control = false;
        if c == u(b'M') && syn.is_op2(ONIG_SYN_OP2_ESC_CAPITAL_M_BAR_META) {
            if self.pend(p) {
                return Err(ONIGERR_END_PATTERN_AT_META);
            }
            c = self.fetch(&mut p);
            if c != u(b'-') {
                return Err(ONIGERR_META_CODE_SYNTAX);
            }
            if self.pend(p) {
                return Err(ONIGERR_END_PATTERN_AT_META);
            }
            c = self.fetch(&mut p);
            if c == self.mc_esc() {
                c = self.fetch_escaped_value_raw(&mut p)?;
            }
            c = (c & 0xff) | 0x80;
        } else if c == u(b'C') && syn.is_op2(ONIG_SYN_OP2_ESC_CAPITAL_C_BAR_CONTROL) {
            if self.pend(p) {
                return Err(ONIGERR_END_PATTERN_AT_CONTROL);
            }
            c = self.fetch(&mut p);
            if c != u(b'-') {
                return Err(ONIGERR_CONTROL_CODE_SYNTAX);
            }
            control = true;
        } else if c == u(b'c') && syn.is_op(ONIG_SYN_OP_ESC_C_CONTROL) {
            control = true;
        } else {
            c = self.conv_backslash_value(c);
        }

        if control {
            if self.pend(p) {
                return Err(ONIGERR_END_PATTERN_AT_CONTROL);
            }
            c = self.fetch(&mut p);
            if c == u(b'?') {
                c = 0o177;
            } else {
                if c == self.mc_esc() {
                    c = self.fetch_escaped_value_raw(&mut p)?;
                }
                c &= 0x9f;
            }
        }

        *src = p;
        Ok(c)
    }

    fn fetch_escaped_value(&self, src: &mut usize) -> Result<OnigCodePoint, i32> {
        let val = self.fetch_escaped_value_raw(src)?;
        let len = self.env.enc.code_to_mbclen(val);
        if len < 0 {
            return Err(len);
        }
        Ok(val)
    }

    /// `\k<name+n>`, `\k<name-n>`, `\k<num+n>`, `\k<-num-n>` and the rest. Returns
    /// `(name_end, back_num, level, num_type)`.
    pub(super) fn fetch_name_with_level(
        &mut self,
        start_code: OnigCodePoint,
        src: &mut usize,
    ) -> Result<(usize, i32, Option<i32>, RefNum), i32> {
        let end = self.s.len();
        let mut p = *src;
        let mut c;
        let mut back_num = 0;
        let mut level = None;
        let mut num_type = RefNum::IsNotNum;
        let mut sign = 1;
        let mut pnum_head = *src;

        let end_code = get_name_end_code_point(start_code);

        let mut digit_count = 0;
        let mut name_end = end;
        let mut r = 0;
        if self.pend(p) {
            return Err(ONIGERR_EMPTY_GROUP_NAME);
        }
        c = self.fetch(&mut p);
        if c == end_code {
            return Err(ONIGERR_EMPTY_GROUP_NAME);
        }

        if self.is_code_digit_ascii(c) {
            num_type = RefNum::IsAbsNum;
            digit_count += 1;
        } else if c == u(b'-') {
            num_type = RefNum::IsRelNum;
            sign = -1;
            pnum_head = p;
        } else if c == u(b'+') {
            num_type = RefNum::IsRelNum;
            sign = 1;
            pnum_head = p;
        } else if !self.is_code_word(c) {
            r = ONIGERR_INVALID_CHAR_IN_GROUP_NAME;
        }

        while !self.pend(p) {
            name_end = p;
            c = self.fetch(&mut p);
            if c == end_code || c == u(b')') || c == u(b'+') || c == u(b'-') {
                if num_type != RefNum::IsNotNum && digit_count == 0 {
                    r = ONIGERR_INVALID_GROUP_NAME;
                }
                break;
            }

            if num_type != RefNum::IsNotNum {
                if self.is_code_digit_ascii(c) {
                    digit_count += 1;
                } else {
                    r = ONIGERR_INVALID_GROUP_NAME;
                    num_type = RefNum::IsNotNum;
                }
            } else if !self.is_code_word(c) {
                r = ONIGERR_INVALID_CHAR_IN_GROUP_NAME;
            }
        }

        if r == 0 && c != end_code {
            // `goto end` leaves this block with r == 0, `err` and `err2` set r.
            'block: {
                if c == u(b'+') || c == u(b'-') {
                    let flag = if c == u(b'-') { -1 } else { 1 };

                    if self.pend(p) {
                        r = ONIGERR_INVALID_CHAR_IN_GROUP_NAME;
                        break 'block;
                    }
                    let prev = p;
                    c = self.fetch(&mut p);
                    if self.is_code_digit_ascii(c) {
                        p = prev;
                        let lv = self.scan_number(&mut p, end);
                        if lv < 0 {
                            return Err(ONIGERR_TOO_BIG_NUMBER);
                        }
                        level = Some(lv * flag);

                        if !self.pend(p) {
                            c = self.fetch(&mut p);
                            if c == end_code {
                                break 'block;
                            }
                        }
                    }
                }
                name_end = end;
                r = ONIGERR_INVALID_GROUP_NAME;
            }
        }

        if r == 0 {
            if num_type != RefNum::IsNotNum {
                back_num = self.scan_number(&mut pnum_head, name_end);
                if back_num < 0 {
                    return Err(ONIGERR_TOO_BIG_NUMBER);
                } else if back_num == 0 && num_type == RefNum::IsRelNum {
                    r = ONIGERR_INVALID_GROUP_NAME;
                }
                back_num *= sign;
            }
        }
        if r == 0 {
            *src = p;
            Ok((name_end, back_num, level, num_type))
        } else {
            self.set_error_string(*src, name_end);
            Err(r)
        }
    }

    /// `is_ref`: false defines a name (number names are not allowed), true refers to one.
    /// Returns `(name_end, back_num, num_type)`.
    ///
    /// As in C, an error found after the first character is dropped if the name then ends
    /// properly, so `(?<a-b>)` defines `a-b`.
    pub(super) fn fetch_name(
        &mut self,
        start_code: OnigCodePoint,
        src: &mut usize,
        is_ref: bool,
    ) -> Result<(usize, i32, RefNum), i32> {
        let end = self.s.len();
        let mut p = *src;
        let mut c;
        let mut back_num = 0;

        let end_code = get_name_end_code_point(start_code);

        let mut name_end = end;
        let mut pnum_head = *src;
        let mut r = 0;
        let mut num_type = RefNum::IsNotNum;
        let mut sign = 1;
        if self.pend(p) {
            return Err(ONIGERR_EMPTY_GROUP_NAME);
        }
        c = self.fetch(&mut p);
        if c == end_code {
            return Err(ONIGERR_EMPTY_GROUP_NAME);
        }

        if self.is_code_digit_ascii(c) {
            if is_ref {
                num_type = RefNum::IsAbsNum;
            } else {
                r = ONIGERR_INVALID_GROUP_NAME;
            }
        } else if c == u(b'-') {
            if is_ref {
                num_type = RefNum::IsRelNum;
                sign = -1;
                pnum_head = p;
            } else {
                r = ONIGERR_INVALID_GROUP_NAME;
            }
        } else if c == u(b'+') {
            if is_ref {
                num_type = RefNum::IsRelNum;
                sign = 1;
                pnum_head = p;
            } else {
                r = ONIGERR_INVALID_GROUP_NAME;
            }
        } else if !self.is_code_word(c) {
            r = ONIGERR_INVALID_CHAR_IN_GROUP_NAME;
        }

        if r == 0 {
            // C also records errors here and never reads them: `c != end_code` sets its own,
            // and a number without digits fails the `back_num` checks below.
            while !self.pend(p) {
                name_end = p;
                c = self.fetch(&mut p);
                if c == end_code || c == u(b')') {
                    break;
                }

                if num_type != RefNum::IsNotNum && !self.is_code_digit_ascii(c) {
                    num_type = RefNum::IsNotNum;
                }
            }

            if c != end_code {
                r = ONIGERR_INVALID_GROUP_NAME;
            } else {
                if num_type != RefNum::IsNotNum {
                    back_num = self.scan_number(&mut pnum_head, name_end);
                    if back_num < 0 {
                        return Err(ONIGERR_TOO_BIG_NUMBER);
                    } else if back_num == 0 && num_type == RefNum::IsRelNum {
                        self.set_error_string(*src, name_end);
                        return Err(ONIGERR_INVALID_GROUP_NAME);
                    }
                    back_num *= sign;
                }

                *src = p;
                return Ok((name_end, back_num, num_type));
            }
        } else {
            while !self.pend(p) {
                name_end = p;
                c = self.fetch(&mut p);
                if c == end_code || c == u(b')') {
                    break;
                }
            }
            if self.pend(p) {
                name_end = end;
            }
        }

        self.set_error_string(*src, name_end);
        Err(r)
    }

    /// `find_str_position`: where the string `s` starts in `from..to`, and where it ends.
    pub(super) fn find_str_position(
        &self,
        s: &[OnigCodePoint],
        from: usize,
        to: usize,
    ) -> Option<(usize, usize)> {
        let enc = self.env.enc;
        let mut p = from;
        while p < to {
            let x = enc.mbc_to_code(self.s, p, to);
            let mut q = p + enc.mbc_enc_len(self.s, p);
            if x == s[0] {
                let mut i = 1;
                while i < s.len() && q < to {
                    if enc.mbc_to_code(self.s, q, to) != s[i] {
                        break;
                    }
                    q += enc.mbc_enc_len(self.s, q);
                    i += 1;
                }
                if i >= s.len() {
                    return Some((p, q));
                }
            }
            p = q;
        }
        None
    }

    fn is_head_of_bre_subexp(&self, p: usize) -> bool {
        let enc = self.env.enc;
        let syn = self.env.syntax;
        let end = self.s.len();
        let prev_head = |p: usize| crate::enc::onigenc_get_prev_char_head(enc, self.s, 0, p);
        if p == 0 {
            return true;
        }
        let Some(mut p) = prev_head(p) else {
            return true;
        };
        if p > 0 {
            let code = enc.mbc_to_code(self.s, p, end);
            if code == u(b'(') || (code == u(b'|') && syn.is_op(ONIG_SYN_OP_ESC_VBAR_ALT)) {
                p = prev_head(p).unwrap_or(0);
                let code = enc.mbc_to_code(self.s, p, end);
                if syn.is_mc_esc_code(code) {
                    let mut count = 0;
                    while p > 0 {
                        p = prev_head(p).unwrap_or(0);
                        if !syn.is_mc_esc_code(enc.mbc_to_code(self.s, p, end)) {
                            break;
                        }
                        count += 1;
                    }
                    return count % 2 == 0;
                }
            }
        }
        false
    }

    fn is_end_of_bre_subexp(&self, mut p: usize) -> bool {
        let enc = self.env.enc;
        let syn = self.env.syntax;
        let end = self.s.len();
        if p == end {
            return true;
        }
        let code = enc.mbc_to_code(self.s, p, end);
        if syn.is_mc_esc_code(code) {
            p += enc.mbc_enc_len(self.s, p);
            if p < end {
                let code = enc.mbc_to_code(self.s, p, end);
                if code == u(b')') || (code == u(b'|') && syn.is_op(ONIG_SYN_OP_ESC_VBAR_ALT)) {
                    return true;
                }
            }
        }
        false
    }

    fn is_posix_bracket_start(&self, from: usize) -> bool {
        let mut n = 0;
        let mut p = from;
        while !self.pend(p) {
            let mut x = self.fetch(&mut p);
            if x == u(b':') {
                if !self.pend(p) {
                    x = self.peek(p);
                    if x == u(b']') {
                        return n != 0;
                    }
                }
                return false;
            } else if x == u(b'^') && n == 0 {
            } else if !self.env.enc.is_code_ctype(x, ONIGENC_CTYPE_ALPHA) {
                break;
            }
            n += 1;
        }
        false
    }

    /// The `brace_code_point_entry` label: `\x{..}` or `\o{..}` whose first number, `code`, has
    /// been read; `prev` is at the brace. `cc_state` is set inside a class.
    fn brace_code_point(
        &self,
        tok: &mut PToken,
        p: &mut usize,
        prev: usize,
        code: OnigCodePoint,
        cc_state: Option<bool>,
    ) -> Result<(), i32> {
        if *p > prev + self.env.enc.mbc_enc_len(self.s, prev) {
            if self.pend(*p) {
                return Err(ONIGERR_INVALID_CODE_POINT_VALUE);
            }
            if self.peek_is(*p, b'}') {
                self.inc(p);
            } else {
                let n = match cc_state {
                    Some(in_range) => {
                        let curr = if in_range { CPS_EMPTY } else { CPS_START };
                        self.check_code_point_sequence_cc(*p, tok.base_num, curr)?
                    }
                    None => self.check_code_point_sequence(*p, tok.base_num)?,
                };
                if n == 0 {
                    return Err(ONIGERR_INVALID_CODE_POINT_VALUE);
                }
                tok.code_point_continue = true;
            }
            tok.typ = TokenSyms::CodePoint;
            tok.code = code;
        } else {
            // can't read nothing or invalid format
            *p = prev;
        }
        Ok(())
    }

    /// `\o{..}`, with `p` after the `o`.
    fn escape_o(&self, tok: &mut PToken, p: &mut usize, cc_state: Option<bool>) -> Result<(), i32> {
        if self.pend(*p) {
            return Ok(());
        }
        let prev = *p;
        if self.peek_is(*p, b'{') && self.env.syntax.is_op(ONIG_SYN_OP_ESC_O_BRACE_OCTAL) {
            self.inc(p);
            let code = self.scan_octal_number(p, 0, 11)?;
            if !self.pend(*p) && self.is_code_digit_ascii(self.peek(*p)) {
                return Err(ONIGERR_TOO_LONG_WIDE_CHAR_VALUE);
            }
            tok.base_num = 8;
            self.brace_code_point(tok, p, prev, code, cc_state)?;
        }
        Ok(())
    }

    /// `\x{..}` or `\xHH`, with `p` after the `x`.
    fn escape_x(&self, tok: &mut PToken, p: &mut usize, cc_state: Option<bool>) -> Result<(), i32> {
        if self.pend(*p) {
            return Ok(());
        }
        let prev = *p;
        if self.peek_is(*p, b'{') && self.env.syntax.is_op(ONIG_SYN_OP_ESC_X_BRACE_HEX8) {
            self.inc(p);
            let code = self.scan_hexadecimal_number(p, 0, 8)?;
            if !self.pend(*p) && self.is_code_xdigit_ascii(self.peek(*p)) {
                return Err(ONIGERR_TOO_LONG_WIDE_CHAR_VALUE);
            }
            tok.base_num = 16;
            self.brace_code_point(tok, p, prev, code, cc_state)?;
        } else if self.env.syntax.is_op(ONIG_SYN_OP_ESC_X_HEX2) {
            // Nothing to read is code 0, not an error.
            let code = self.scan_hexadecimal_number(p, 0, 2)?;
            tok.typ = TokenSyms::CrudeByte;
            tok.base_num = 16;
            tok.byte = code as u8;
        }
        Ok(())
    }

    /// The `u_hex_digits` label.
    fn u_hex_digits(&self, tok: &mut PToken, p: &mut usize, digits: u32) -> Result<(), i32> {
        let code = self.scan_hexadecimal_number(p, digits, digits)?;
        tok.typ = TokenSyms::CodePoint;
        tok.base_num = 16;
        tok.code = code;
        Ok(())
    }

    fn char_type(tok: &mut PToken, ctype: OnigCtype, not: bool) {
        tok.typ = TokenSyms::CharType;
        tok.prop.ctype = ctype;
        tok.prop.not = not;
    }

    /// The `\p{` part: `p` is at the brace, `not` is for `\P`.
    fn char_property_open(&self, tok: &mut PToken, p: &mut usize, not: bool) {
        self.inc(p);
        tok.typ = TokenSyms::CharProperty;
        tok.prop.not = not;

        if !self.pend(*p)
            && self
                .env
                .syntax
                .is_op2(ONIG_SYN_OP2_ESC_P_BRACE_CIRCUMFLEX_NOT)
        {
            let prev = *p;
            if self.fetch(p) == u(b'^') {
                tok.prop.not = !tok.prop.not;
            } else {
                *p = prev;
            }
        }
    }

    pub(super) fn fetch_token_cc(
        &self,
        tok: &mut PToken,
        src: &mut usize,
        cc_range_state: bool,
    ) -> Result<TokenSyms, i32> {
        let syn = self.env.syntax;
        let mut p = *src;
        if tok.code_point_continue {
            match self.get_next_code_point(&mut p, tok.base_num, true)? {
                NextCode::EndOfSequence => tok.code_point_continue = false,
                NextCode::Range => {
                    tok.typ = TokenSyms::CcRange;
                    *src = p;
                    return Ok(tok.typ);
                }
                NextCode::Code(code) => {
                    tok.typ = TokenSyms::CodePoint;
                    tok.code = code;
                    *src = p;
                    return Ok(tok.typ);
                }
            }
        }

        if self.pend(p) {
            tok.typ = TokenSyms::Eot;
            return Ok(tok.typ);
        }

        let mut c = self.fetch(&mut p);
        tok.typ = TokenSyms::Char;
        tok.base_num = 0;
        tok.code = c;
        tok.escaped = false;

        if c == u(b']') {
            tok.typ = TokenSyms::CcClose;
        } else if c == u(b'-') {
            tok.typ = TokenSyms::CcRange;
        } else if c == self.mc_esc() {
            if syn.is_behavior(ONIG_SYN_BACKSLASH_ESCAPE_IN_CC) {
                if self.pend(p) {
                    return Err(ONIGERR_END_PATTERN_AT_ESCAPE);
                }

                let prev = p;
                c = self.fetch(&mut p);
                tok.escaped = true;
                tok.code = c;
                match u8::try_from(c).unwrap_or(0) {
                    b'w' => Self::char_type(tok, ONIGENC_CTYPE_WORD, false),
                    b'W' => Self::char_type(tok, ONIGENC_CTYPE_WORD, true),
                    b'd' => Self::char_type(tok, ONIGENC_CTYPE_DIGIT, false),
                    b'D' => Self::char_type(tok, ONIGENC_CTYPE_DIGIT, true),
                    b's' => Self::char_type(tok, ONIGENC_CTYPE_SPACE, false),
                    b'S' => Self::char_type(tok, ONIGENC_CTYPE_SPACE, true),
                    b'h' => {
                        if syn.is_op2(ONIG_SYN_OP2_ESC_H_XDIGIT) {
                            Self::char_type(tok, ONIGENC_CTYPE_XDIGIT, false);
                        }
                    }
                    b'H' => {
                        if syn.is_op2(ONIG_SYN_OP2_ESC_H_XDIGIT) {
                            Self::char_type(tok, ONIGENC_CTYPE_XDIGIT, true);
                        }
                    }
                    b'p' | b'P' => {
                        if !self.pend(p)
                            && self.peek_is(p, b'{')
                            && syn.is_op2(ONIG_SYN_OP2_ESC_P_BRACE_CHAR_PROPERTY)
                        {
                            self.char_property_open(tok, &mut p, c == u(b'P'));
                        }
                    }
                    b'o' => self.escape_o(tok, &mut p, Some(cc_range_state))?,
                    b'x' => self.escape_x(tok, &mut p, Some(cc_range_state))?,
                    b'u' => {
                        if !self.pend(p) && syn.is_op2(ONIG_SYN_OP2_ESC_U_HEX4) {
                            self.u_hex_digits(tok, &mut p, 4)?;
                        }
                    }
                    b'U' => {
                        if !self.pend(p) && syn.is_behavior(ONIG_SYN_PYTHON) {
                            self.u_hex_digits(tok, &mut p, 8)?;
                        }
                    }
                    b'0'..=b'7' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_OCTAL3) {
                            p = prev;
                            let code = self.scan_octal_number(&mut p, 0, 3)?;
                            if code >= 256 {
                                return Err(ONIGERR_TOO_BIG_NUMBER);
                            }
                            tok.typ = TokenSyms::CrudeByte;
                            tok.base_num = 8;
                            tok.byte = code as u8;
                        }
                    }
                    _ => {
                        p = prev;
                        let c2 = self.fetch_escaped_value(&mut p)?;
                        if tok.code != c2 {
                            tok.code = c2;
                            tok.typ = TokenSyms::CodePoint;
                        }
                    }
                }
            }
        } else if c == u(b'[') {
            let mut cc_in_cc = true;
            if syn.is_op(ONIG_SYN_OP_POSIX_BRACKET) && self.peek_is(p, b':') {
                tok.backp = p; // point at '[' is read
                let before = p;
                self.inc(&mut p);
                if self.is_posix_bracket_start(p) {
                    tok.typ = TokenSyms::CcPosixBracketOpen;
                    cc_in_cc = false;
                } else {
                    p = before;
                }
            }
            if cc_in_cc && syn.is_op2(ONIG_SYN_OP2_CCLASS_SET_OP) {
                tok.typ = TokenSyms::CcOpenCc;
            }
        } else if c == u(b'&')
            && syn.is_op2(ONIG_SYN_OP2_CCLASS_SET_OP)
            && !self.pend(p)
            && self.peek_is(p, b'&')
        {
            self.inc(&mut p);
            tok.typ = TokenSyms::CcAnd;
        }

        *src = p;
        Ok(tok.typ)
    }

    /// The `greedy_check` and `greedy_check2` labels of `fetch_token`.
    fn greedy_check(&self, tok: &mut PToken, p: &mut usize) {
        if !self.pend(*p)
            && self.peek_is(*p, b'?')
            && self.env.syntax.is_op(ONIG_SYN_OP_QMARK_NON_GREEDY)
            && !tok.repeat.possessive
        {
            self.inc(p);
            tok.repeat.greedy = false;
            tok.repeat.possessive = false;
        } else {
            self.possessive_check(tok, p);
        }
    }

    fn possessive_check(&self, tok: &mut PToken, p: &mut usize) {
        let syn = self.env.syntax;
        tok.repeat.greedy = true;
        if !self.pend(*p)
            && self.peek_is(*p, b'+')
            && ((syn.is_op2(ONIG_SYN_OP2_PLUS_POSSESSIVE_REPEAT) && tok.typ != TokenSyms::Interval)
                || (syn.is_op2(ONIG_SYN_OP2_PLUS_POSSESSIVE_INTERVAL)
                    && tok.typ == TokenSyms::Interval))
            && !tok.repeat.possessive
        {
            self.inc(p);
            tok.repeat.possessive = true;
        }
    }

    fn repeat_token(&self, tok: &mut PToken, p: &mut usize, lower: i32, upper: i32) {
        tok.typ = TokenSyms::Repeat;
        tok.repeat.lower = lower;
        tok.repeat.upper = upper;
        tok.repeat.possessive = false;
        self.greedy_check(tok, p);
    }

    /// `{`: an interval, or a normal character.
    fn interval_token(&self, tok: &mut PToken, p: &mut usize) -> Result<(), i32> {
        match self.fetch_interval(p, tok)? {
            IntervalKind::Normal => self.greedy_check(tok, p),
            IntervalKind::Fixed => {
                if self
                    .env
                    .syntax
                    .is_behavior(ONIG_SYN_FIXED_INTERVAL_IS_GREEDY_ONLY)
                {
                    self.possessive_check(tok, p);
                } else {
                    self.greedy_check(tok, p);
                }
            }
            IntervalKind::NotInterval => {}
        }
        Ok(())
    }

    /// The `backref_start` label: `p` is after the opening character `c`.
    fn backref_start(
        &mut self,
        tok: &mut PToken,
        p: &mut usize,
        c: OnigCodePoint,
        allow_num: bool,
    ) -> Result<(), i32> {
        let syn = self.env.syntax;
        let prev = *p;
        let (name_end, mut back_num, level, num_type) = self.fetch_name_with_level(c, p)?;
        tok.backref.exist_level = level.is_some();
        tok.backref.level = level.unwrap_or(0);

        if num_type != RefNum::IsNotNum {
            if !allow_num {
                return Err(ONIGERR_INVALID_BACKREF);
            }
            if num_type == RefNum::IsRelNum {
                back_num = self.backref_rel_to_abs(back_num);
            }
            if back_num <= 0 {
                return Err(ONIGERR_INVALID_BACKREF);
            }
            if syn.is_behavior(ONIG_SYN_STRICT_CHECK_BACKREF) && !self.is_closed_group(back_num) {
                return Err(ONIGERR_INVALID_BACKREF);
            }
            tok.typ = TokenSyms::Backref;
            tok.backref.by_name = false;
            tok.backref.refs = back_num.into();
        } else {
            let backs = self.name_to_group_numbers(prev, name_end)?;
            if syn.is_behavior(ONIG_SYN_STRICT_CHECK_BACKREF)
                && !backs.iter().all(|&b| self.is_closed_group(b))
            {
                return Err(ONIGERR_INVALID_BACKREF);
            }
            tok.typ = TokenSyms::Backref;
            tok.backref.by_name = true;
            tok.backref.refs = backs;
        }
        Ok(())
    }

    /// The `call_start` label: `p` is after the opening character `c`.
    fn call_start(
        &mut self,
        tok: &mut PToken,
        p: &mut usize,
        c: OnigCodePoint,
        allow_num: bool,
    ) -> Result<(), i32> {
        let prev = *p;
        let (name_end, mut gnum, num_type) = self.fetch_name(c, p, true)?;

        if num_type != RefNum::IsNotNum {
            if !allow_num {
                return Err(ONIGERR_UNDEFINED_GROUP_REFERENCE);
            }
            if num_type == RefNum::IsRelNum {
                gnum = self.backref_rel_to_abs(gnum);
                if gnum < 0 {
                    self.set_error_string(prev, name_end);
                    return Err(ONIGERR_UNDEFINED_GROUP_REFERENCE);
                }
            }
            tok.call.by_number = true;
            tok.call.gnum = gnum;
        } else {
            tok.call.by_number = false;
            tok.call.gnum = 0;
        }

        tok.typ = TokenSyms::Call;
        tok.call.name = prev;
        tok.call.name_end = name_end;
        Ok(())
    }

    /// `backref_rel_to_abs`; a negative result is an error to the caller.
    pub(super) fn backref_rel_to_abs(&self, rel_no: i32) -> i32 {
        let num_mem = self.env.num_mem;
        if rel_no > 0 {
            if rel_no > i32::MAX - num_mem {
                return ONIGERR_INVALID_BACKREF;
            }
            num_mem + rel_no
        } else {
            num_mem.wrapping_add(1).wrapping_add(rel_no)
        }
    }

    /// Whether group `n` has been closed (for `ONIG_SYN_STRICT_CHECK_BACKREF`).
    pub(super) fn is_closed_group(&self, n: i32) -> bool {
        n <= self.env.num_mem
            && self
                .env
                .mem_env
                .get(n as usize)
                .is_some_and(|m| m.mem_node.is_some())
    }

    /// What follows `(?` with `ONIG_SYN_OP2_QMARK_PERL_SUBEXP_CALL`. False means the `(` is
    /// an ordinary group opening, with `p` back at the `?`.
    fn perl_call_token(
        &mut self,
        tok: &mut PToken,
        p: &mut usize,
        c: OnigCodePoint,
        prev: usize,
    ) -> Result<bool, i32> {
        // On entry `p` is at `c`, and `prev` at the `?`.
        match u8::try_from(c).unwrap_or(0) {
            b'&' => {
                self.inc(p);
                let name = *p;
                let (name_end, _, _) = self.fetch_name(u(b'('), p, false)?;

                tok.typ = TokenSyms::Call;
                tok.call.by_number = false;
                tok.call.gnum = 0;
                tok.call.name = name;
                tok.call.name_end = name_end;
                return Ok(true);
            }
            b'R' => {
                tok.typ = TokenSyms::Call;
                tok.call.by_number = true;
                tok.call.gnum = 0;
                tok.call.name = *p;
                self.inc(p);
                if !self.peek_is(*p, b')') {
                    return Err(ONIGERR_UNDEFINED_GROUP_OPTION);
                }
                tok.call.name_end = *p;
                return Ok(true);
            }
            b'-' | b'+' => {
                let mut is_num = false;
                if !self.pend(*p) {
                    let before = *p;
                    self.inc(p);
                    if !self.pend(*p) && self.is_code_digit(self.peek(*p)) {
                        *p = before;
                        is_num = true;
                    }
                }
                if !is_num {
                    *p = prev;
                    return Ok(false);
                }
            }
            _ => {
                if !self.is_code_digit(c) {
                    *p = prev;
                    return Ok(false);
                }
            }
        }

        // lparen_qmark_num
        let name = *p;
        let (name_end, mut gnum, num_type) = self.fetch_name(u(b'('), p, true)?;

        if num_type == RefNum::IsNotNum {
            return Err(ONIGERR_INVALID_GROUP_NAME);
        }
        if num_type == RefNum::IsRelNum {
            gnum = self.backref_rel_to_abs(gnum);
            if gnum < 0 {
                self.set_error_string(name, name_end);
                return Err(ONIGERR_UNDEFINED_GROUP_REFERENCE);
            }
        }
        tok.call.by_number = true;
        tok.call.gnum = gnum;
        tok.typ = TokenSyms::Call;
        tok.call.name = name;
        tok.call.name_end = name_end;
        Ok(true)
    }

    pub(super) fn fetch_token(
        &mut self,
        tok: &mut PToken,
        src: &mut usize,
    ) -> Result<TokenSyms, i32> {
        let end = self.s.len();
        let syn = self.env.syntax;
        let mut p = *src;

        if tok.code_point_continue {
            match self.get_next_code_point(&mut p, tok.base_num, false)? {
                NextCode::Code(code) => {
                    tok.typ = TokenSyms::CodePoint;
                    tok.code = code;
                    *src = p;
                    return Ok(tok.typ);
                }
                _ => tok.code_point_continue = false,
            }
        }

        // `goto start` is `continue`; falling out of the loop body is `goto out`.
        loop {
            if self.pend(p) {
                tok.typ = TokenSyms::Eot;
                return Ok(tok.typ);
            }

            tok.typ = TokenSyms::String;
            tok.base_num = 0;
            tok.backp = p;

            let mut prev = p;
            let mut c = self.fetch(&mut p);
            if syn.is_mc_esc_code(c) {
                if self.pend(p) {
                    return Err(ONIGERR_END_PATTERN_AT_ESCAPE);
                }

                tok.backp = p;
                prev = p;
                c = self.fetch(&mut p);

                tok.code = c;
                tok.escaped = true;
                match u8::try_from(c).unwrap_or(0) {
                    b'*' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_ASTERISK_ZERO_INF) {
                            self.repeat_token(tok, &mut p, 0, INFINITE_REPEAT);
                        }
                    }
                    b'+' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_PLUS_ONE_INF) {
                            self.repeat_token(tok, &mut p, 1, INFINITE_REPEAT);
                        }
                    }
                    b'?' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_QMARK_ZERO_ONE) {
                            self.repeat_token(tok, &mut p, 0, 1);
                        }
                    }
                    b'{' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_BRACE_INTERVAL) {
                            self.interval_token(tok, &mut p)?;
                        }
                    }
                    b'|' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_VBAR_ALT) {
                            tok.typ = TokenSyms::Alt;
                        }
                    }
                    b'(' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_LPAREN_SUBEXP) {
                            tok.typ = TokenSyms::SubexpOpen;
                        }
                    }
                    b')' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_LPAREN_SUBEXP) {
                            tok.typ = TokenSyms::SubexpClose;
                        }
                    }
                    b'w' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_W_WORD) {
                            Self::char_type(tok, ONIGENC_CTYPE_WORD, false);
                        }
                    }
                    b'W' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_W_WORD) {
                            Self::char_type(tok, ONIGENC_CTYPE_WORD, true);
                        }
                    }
                    b'b' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_B_WORD_BOUND) {
                            tok.typ = TokenSyms::Anchor;
                            tok.anchor = ANCR_WORD_BOUNDARY;
                        }
                    }
                    b'B' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_B_WORD_BOUND) {
                            tok.typ = TokenSyms::Anchor;
                            tok.anchor = ANCR_NO_WORD_BOUNDARY;
                        }
                    }
                    // C tests the OP2 bit against `op`, where it is ESC_CONTROL_CHARS.
                    b'y' => {
                        if syn.is_op(ONIG_SYN_OP2_ESC_X_Y_TEXT_SEGMENT) {
                            tok.typ = TokenSyms::Anchor;
                            tok.anchor = ANCR_TEXT_SEGMENT_BOUNDARY;
                        }
                    }
                    b'Y' => {
                        if syn.is_op(ONIG_SYN_OP2_ESC_X_Y_TEXT_SEGMENT) {
                            tok.typ = TokenSyms::Anchor;
                            tok.anchor = ANCR_NO_TEXT_SEGMENT_BOUNDARY;
                        }
                    }
                    b'<' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_LTGT_WORD_BEGIN_END) {
                            tok.typ = TokenSyms::Anchor;
                            tok.anchor = ANCR_WORD_BEGIN;
                        }
                    }
                    b'>' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_LTGT_WORD_BEGIN_END) {
                            tok.typ = TokenSyms::Anchor;
                            tok.anchor = ANCR_WORD_END;
                        }
                    }
                    b's' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_S_WHITE_SPACE) {
                            Self::char_type(tok, ONIGENC_CTYPE_SPACE, false);
                        }
                    }
                    b'S' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_S_WHITE_SPACE) {
                            Self::char_type(tok, ONIGENC_CTYPE_SPACE, true);
                        }
                    }
                    b'd' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_D_DIGIT) {
                            Self::char_type(tok, ONIGENC_CTYPE_DIGIT, false);
                        }
                    }
                    b'D' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_D_DIGIT) {
                            Self::char_type(tok, ONIGENC_CTYPE_DIGIT, true);
                        }
                    }
                    b'h' => {
                        if syn.is_op2(ONIG_SYN_OP2_ESC_H_XDIGIT) {
                            Self::char_type(tok, ONIGENC_CTYPE_XDIGIT, false);
                        }
                    }
                    b'H' => {
                        if syn.is_op2(ONIG_SYN_OP2_ESC_H_XDIGIT) {
                            Self::char_type(tok, ONIGENC_CTYPE_XDIGIT, true);
                        }
                    }
                    b'K' => {
                        if syn.is_op2(ONIG_SYN_OP2_ESC_CAPITAL_K_KEEP) {
                            tok.typ = TokenSyms::Keep;
                        }
                    }
                    b'R' => {
                        if syn.is_op2(ONIG_SYN_OP2_ESC_CAPITAL_R_GENERAL_NEWLINE) {
                            tok.typ = TokenSyms::GeneralNewline;
                        }
                    }
                    b'N' => {
                        if syn.is_op2(ONIG_SYN_OP2_ESC_CAPITAL_N_O_SUPER_DOT) {
                            tok.typ = TokenSyms::NoNewline;
                        }
                    }
                    b'O' => {
                        if syn.is_op2(ONIG_SYN_OP2_ESC_CAPITAL_N_O_SUPER_DOT) {
                            tok.typ = TokenSyms::TrueAnychar;
                        }
                    }
                    b'X' => {
                        if syn.is_op2(ONIG_SYN_OP2_ESC_X_Y_TEXT_SEGMENT) {
                            tok.typ = TokenSyms::TextSegment;
                        }
                    }
                    b'A' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_AZ_BUF_ANCHOR) {
                            tok.typ = TokenSyms::Anchor;
                            tok.anchor = ANCR_BEGIN_BUF;
                        }
                    }
                    b'Z' => {
                        if syn.is_behavior(ONIG_SYN_PYTHON) {
                            tok.typ = TokenSyms::Anchor;
                            tok.anchor = ANCR_END_BUF;
                        } else if syn.is_op(ONIG_SYN_OP_ESC_AZ_BUF_ANCHOR) {
                            tok.typ = TokenSyms::Anchor;
                            tok.anchor = ANCR_SEMI_END_BUF;
                        }
                    }
                    b'z' => {
                        if syn.is_behavior(ONIG_SYN_PYTHON) {
                            return Err(ONIGERR_UNDEFINED_OPERATOR);
                        }
                        if syn.is_op(ONIG_SYN_OP_ESC_AZ_BUF_ANCHOR) {
                            tok.typ = TokenSyms::Anchor;
                            tok.anchor = ANCR_END_BUF;
                        }
                    }
                    b'G' => {
                        if syn.is_op(ONIG_SYN_OP_ESC_CAPITAL_G_BEGIN_ANCHOR) {
                            tok.typ = TokenSyms::Anchor;
                            tok.anchor = ANCR_BEGIN_POSITION;
                        }
                    }
                    b'`' => {
                        if syn.is_op2(ONIG_SYN_OP2_ESC_GNU_BUF_ANCHOR) {
                            tok.typ = TokenSyms::Anchor;
                            tok.anchor = ANCR_BEGIN_BUF;
                        }
                    }
                    b'\'' => {
                        if syn.is_op2(ONIG_SYN_OP2_ESC_GNU_BUF_ANCHOR) {
                            tok.typ = TokenSyms::Anchor;
                            tok.anchor = ANCR_END_BUF;
                        }
                    }
                    b'o' => self.escape_o(tok, &mut p, None)?,
                    b'x' => self.escape_x(tok, &mut p, None)?,
                    b'u' => {
                        if !self.pend(p) && syn.is_op2(ONIG_SYN_OP2_ESC_U_HEX4) {
                            self.u_hex_digits(tok, &mut p, 4)?;
                        }
                    }
                    b'U' => {
                        if !self.pend(p) && syn.is_behavior(ONIG_SYN_PYTHON) {
                            self.u_hex_digits(tok, &mut p, 8)?;
                        }
                    }
                    d @ b'0'..=b'9' => {
                        let mut octal = d == b'0';
                        if d != b'0' {
                            p = prev;
                            let r = self.scan_number(&mut p, end);
                            if (0..=ONIG_MAX_BACKREF_NUM).contains(&r)
                                && syn.is_op(ONIG_SYN_OP_DECIMAL_BACKREF)
                                && (r <= self.env.num_mem || r <= 9)
                            {
                                // This spec. from GNU regex
                                if syn.is_behavior(ONIG_SYN_STRICT_CHECK_BACKREF)
                                    && !self.is_closed_group(r)
                                {
                                    return Err(ONIGERR_INVALID_BACKREF);
                                }
                                tok.typ = TokenSyms::Backref;
                                tok.backref.refs = r.into();
                                tok.backref.by_name = false;
                                tok.backref.exist_level = false;
                            } else if d == b'8' || d == b'9' {
                                // skip_backref: normal char
                                p = prev;
                                self.inc(&mut p);
                            } else {
                                p = prev;
                                octal = true;
                            }
                        }
                        if octal {
                            if syn.is_op(ONIG_SYN_OP_ESC_OCTAL3) {
                                let maxlen = if d == b'0' { 2 } else { 3 };
                                // C checks the return value, not the code, against 256.
                                let code = self
                                    .scan_octal_number(&mut p, 0, maxlen)
                                    .map_err(|_| ONIGERR_TOO_BIG_NUMBER)?;
                                tok.typ = TokenSyms::CrudeByte;
                                tok.base_num = 8;
                                tok.byte = code as u8;
                            } else if d != b'0' {
                                self.inc(&mut p);
                            }
                        }
                    }
                    b'k' => {
                        if !self.pend(p) && syn.is_op2(ONIG_SYN_OP2_ESC_K_NAMED_BACKREF) {
                            let before = p;
                            let c = self.fetch(&mut p);
                            if c == u(b'<') || c == u(b'\'') {
                                self.backref_start(tok, &mut p, c, true)?;
                            } else {
                                p = before;
                            }
                        }
                    }
                    b'g' => {
                        if !self.pend(p) && syn.is_op2(ONIG_SYN_OP2_ESC_G_SUBEXP_CALL) {
                            let before = p;
                            let c = self.fetch(&mut p);
                            if c == u(b'<') || c == u(b'\'') {
                                self.call_start(tok, &mut p, c, true)?;
                            } else {
                                p = before;
                            }
                        }
                    }
                    b'Q' => {
                        if syn.is_op2(ONIG_SYN_OP2_ESC_CAPITAL_Q_QUOTE) {
                            tok.typ = TokenSyms::QuoteOpen;
                        }
                    }
                    d @ (b'p' | b'P') => {
                        if !self.pend(p)
                            && self.peek_is(p, b'{')
                            && syn.is_op2(ONIG_SYN_OP2_ESC_P_BRACE_CHAR_PROPERTY)
                        {
                            self.char_property_open(tok, &mut p, d == b'P');
                        }
                    }
                    _ => {
                        p = prev;
                        let c2 = self.fetch_escaped_value(&mut p)?;
                        if tok.code != c2 {
                            tok.typ = TokenSyms::CodePoint;
                            tok.code = c2;
                        } else {
                            // string
                            p = tok.backp + self.env.enc.mbc_enc_len(self.s, tok.backp);
                        }
                    }
                }
            } else {
                tok.code = c;
                tok.escaped = false;

                if c != ONIG_INEFFECTIVE_META_CHAR
                    && syn.is_op(ONIG_SYN_OP_VARIABLE_META_CHARACTERS)
                {
                    let m = syn.meta_char_table;
                    let done = if c == m.anychar {
                        tok.typ = TokenSyms::Anychar;
                        true
                    } else if c == m.anytime {
                        self.repeat_token(tok, &mut p, 0, INFINITE_REPEAT);
                        true
                    } else if c == m.zero_or_one_time {
                        self.repeat_token(tok, &mut p, 0, 1);
                        true
                    } else if c == m.one_or_more_time {
                        self.repeat_token(tok, &mut p, 1, INFINITE_REPEAT);
                        true
                    } else if c == m.anychar_anytime {
                        tok.typ = TokenSyms::AnycharAnytime;
                        true
                    } else {
                        false
                    };
                    if done {
                        *src = p;
                        return Ok(tok.typ);
                    }
                }

                match u8::try_from(c).unwrap_or(0) {
                    b'.' => {
                        if syn.is_op(ONIG_SYN_OP_DOT_ANYCHAR) {
                            tok.typ = TokenSyms::Anychar;
                        }
                    }
                    b'*' => {
                        if syn.is_op(ONIG_SYN_OP_ASTERISK_ZERO_INF) {
                            self.repeat_token(tok, &mut p, 0, INFINITE_REPEAT);
                        }
                    }
                    b'+' => {
                        if syn.is_op(ONIG_SYN_OP_PLUS_ONE_INF) {
                            self.repeat_token(tok, &mut p, 1, INFINITE_REPEAT);
                        }
                    }
                    b'?' => {
                        if syn.is_op(ONIG_SYN_OP_QMARK_ZERO_ONE) {
                            self.repeat_token(tok, &mut p, 0, 1);
                        }
                    }
                    b'{' => {
                        if syn.is_op(ONIG_SYN_OP_BRACE_INTERVAL) {
                            self.interval_token(tok, &mut p)?;
                        }
                    }
                    b'|' => {
                        if syn.is_op(ONIG_SYN_OP_VBAR_ALT) {
                            tok.typ = TokenSyms::Alt;
                        }
                    }
                    b'(' => {
                        if !self.pend(p)
                            && self.peek_is(p, b'?')
                            && syn.is_op2(ONIG_SYN_OP2_QMARK_GROUP_EFFECT)
                        {
                            let qmark = p;
                            self.inc(&mut p);
                            let mut handled = false;
                            if !self.pend(p) {
                                let c = self.peek(p);
                                if c == u(b'#') {
                                    self.inc(&mut p);
                                    loop {
                                        if self.pend(p) {
                                            return Err(ONIGERR_END_PATTERN_IN_GROUP);
                                        }
                                        let c = self.fetch(&mut p);
                                        if c == self.mc_esc() {
                                            if !self.pend(p) {
                                                self.inc(&mut p);
                                            }
                                        } else if c == u(b')') {
                                            break;
                                        }
                                    }
                                    continue; // goto start
                                } else if syn.is_op2(ONIG_SYN_OP2_QMARK_PERL_SUBEXP_CALL) {
                                    if self.perl_call_token(tok, &mut p, c, qmark)? {
                                        handled = true;
                                    }
                                } else if c == u(b'P')
                                    && syn.is_op2(ONIG_SYN_OP2_QMARK_CAPITAL_P_NAME)
                                {
                                    self.inc(&mut p); // skip 'P'
                                    if self.pend(p) {
                                        return Err(ONIGERR_END_PATTERN_IN_GROUP);
                                    }
                                    let c = self.fetch(&mut p);
                                    if c == u(b'=') {
                                        self.backref_start(tok, &mut p, u(b'('), false)?;
                                        handled = true;
                                    } else if c == u(b'>') {
                                        self.call_start(tok, &mut p, u(b'('), false)?;
                                        handled = true;
                                    } else {
                                        p = qmark;
                                    }
                                } else {
                                    p = qmark;
                                }
                            } else {
                                p = qmark;
                            }
                            if !handled && syn.is_op(ONIG_SYN_OP_LPAREN_SUBEXP) {
                                tok.typ = TokenSyms::SubexpOpen;
                            }
                        } else if syn.is_op(ONIG_SYN_OP_LPAREN_SUBEXP) {
                            tok.typ = TokenSyms::SubexpOpen;
                        }
                    }
                    b')' => {
                        if syn.is_op(ONIG_SYN_OP_LPAREN_SUBEXP) {
                            tok.typ = TokenSyms::SubexpClose;
                        }
                    }
                    b'^' => {
                        if syn.is_op(ONIG_SYN_OP_LINE_ANCHOR)
                            && (!syn.is_behavior(ONIG_SYN_BRE_ANCHOR_AT_EDGE_OF_SUBEXP)
                                || self.is_head_of_bre_subexp(prev))
                        {
                            tok.typ = TokenSyms::Anchor;
                            tok.anchor = if self.env.options & ONIG_OPTION_SINGLELINE != 0 {
                                ANCR_BEGIN_BUF
                            } else {
                                ANCR_BEGIN_LINE
                            };
                        }
                    }
                    b'$' => {
                        if syn.is_op(ONIG_SYN_OP_LINE_ANCHOR)
                            && (!syn.is_behavior(ONIG_SYN_BRE_ANCHOR_AT_EDGE_OF_SUBEXP)
                                || self.is_end_of_bre_subexp(p))
                        {
                            tok.typ = TokenSyms::Anchor;
                            tok.anchor = if self.env.options & ONIG_OPTION_SINGLELINE != 0 {
                                ANCR_SEMI_END_BUF
                            } else {
                                ANCR_END_LINE
                            };
                        }
                    }
                    b'[' => {
                        if syn.is_op(ONIG_SYN_OP_BRACKET_CC) {
                            tok.typ = TokenSyms::OpenCc;
                        }
                    }
                    b'#' => {
                        if self.env.options & ONIG_OPTION_EXTEND != 0 {
                            while !self.pend(p) {
                                let c = self.fetch(&mut p);
                                if self.env.enc.is_code_ctype(c, ONIGENC_CTYPE_NEWLINE) {
                                    break;
                                }
                            }
                            continue; // goto start
                        }
                    }
                    b' ' | b'\t' | b'\n' | b'\r' | 0x0c => {
                        if self.env.options & ONIG_OPTION_EXTEND != 0 {
                            continue; // goto start
                        }
                    }
                    _ => {} // string
                }
            }

            *src = p;
            return Ok(tok.typ);
        }
    }
}
