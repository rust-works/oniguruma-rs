//! Callouts: `(?{...})` and `(*NAME)`, their tags and the builtin names.
//!
//! The parser only records them. The builtins are those `onig_initialize` registers (ascii.c).

use alloc::vec::Vec;

use super::node::NodeId;
use super::{Extras, Parser};
use crate::types::*;

pub const CALLOUT_TAG_LIST_FLAG_TAG_EXIST: u32 = 1;

const MAX_CALLOUT_ARG_BYTE_LENGTH: usize = 128;

/// An `OnigValue` of a callout argument.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CalloutValue {
    #[default]
    None,
    Long(i64),
    Char(OnigCodePoint),
    /// C's `s.start..s.end`, which can be longer than the text copied into it; the rest is
    /// zero here.
    Str(Vec<u8>),
    /// A tag, as a range of the pattern, until the parse ends.
    TagName {
        start: usize,
        end: usize,
    },
    /// The callout number of a tag.
    Tag(i32),
}

/// `CalloutListEntry`.
#[derive(Debug, Clone, Default)]
pub struct CalloutListEntry {
    /// `CALLOUT_TAG_LIST_FLAG_*`.
    pub flag: u32,
    /// `ONIG_CALLOUT_OF_*`.
    pub of: u32,
    /// `ONIG_CALLOUT_IN_*`.
    pub in_: u32,
    pub name_id: i32,
    pub callout_type: u32,
    /// `tag_start..tag_end`, a range of the pattern.
    pub tag: Option<(usize, usize)>,
    /// The code of a callout of contents.
    pub content: Vec<u8>,
    pub arg_num: usize,
    pub passed_num: usize,
    pub types: [u32; ONIG_CALLOUT_MAX_ARGS_NUM],
    pub vals: [CalloutValue; ONIG_CALLOUT_MAX_ARGS_NUM],
}

#[derive(Clone, Copy)]
enum Default1 {
    Char(u8),
    Long(i64),
}

struct Builtin {
    name: &'static [u8],
    in_: u32,
    types: &'static [u32],
    /// The optional arguments are the last ones; there is at most one.
    default: Option<Default1>,
}

const TAG_OR_LONG: u32 = ONIG_TYPE_TAG | ONIG_TYPE_LONG;

/// In registration order: the name id is the index plus one.
const BUILTINS: [Builtin; 7] = [
    Builtin {
        name: b"FAIL",
        in_: ONIG_CALLOUT_IN_PROGRESS,
        types: &[],
        default: None,
    },
    Builtin {
        name: b"MISMATCH",
        in_: ONIG_CALLOUT_IN_PROGRESS,
        types: &[],
        default: None,
    },
    Builtin {
        name: b"MAX",
        in_: ONIG_CALLOUT_IN_BOTH,
        types: &[TAG_OR_LONG, ONIG_TYPE_CHAR],
        default: Some(Default1::Char(b'X')),
    },
    Builtin {
        name: b"ERROR",
        in_: ONIG_CALLOUT_IN_PROGRESS,
        types: &[ONIG_TYPE_LONG],
        default: Some(Default1::Long(ONIG_ABORT as i64)),
    },
    Builtin {
        name: b"COUNT",
        in_: ONIG_CALLOUT_IN_BOTH,
        types: &[ONIG_TYPE_CHAR],
        default: Some(Default1::Char(b'>')),
    },
    Builtin {
        name: b"TOTAL_COUNT",
        in_: ONIG_CALLOUT_IN_BOTH,
        types: &[ONIG_TYPE_CHAR],
        default: Some(Default1::Char(b'>')),
    },
    Builtin {
        name: b"CMP",
        in_: ONIG_CALLOUT_IN_PROGRESS,
        types: &[TAG_OR_LONG, ONIG_TYPE_STRING, TAG_OR_LONG],
        default: None,
    },
];

fn is_name_code(c: OnigCodePoint) -> bool {
    u8::try_from(c).is_ok_and(|c| c.is_ascii_alphanumeric() || c == b'_')
}

type ArgTypes = [u32; ONIG_CALLOUT_MAX_ARGS_NUM];
type ArgVals = [CalloutValue; ONIG_CALLOUT_MAX_ARGS_NUM];

impl Parser<'_, '_> {
    /// `is_allowed_callout_name` and `is_allowed_callout_tag_name`, which agree.
    fn is_allowed_callout_name(&self, start: usize, end: usize) -> bool {
        if start >= end {
            return false;
        }
        let mut p = start;
        while p < end {
            let c = self.env.enc.mbc_to_code(self.s, p, end);
            if !is_name_code(c) || (p == start && (0x30..=0x39).contains(&c)) {
                return false;
            }
            self.inc(&mut p);
        }
        true
    }

    /// `get_callout_name_id_by_name`. The builtins are all of the "single" kind.
    fn get_callout_name_id(
        &self,
        is_not_single: bool,
        start: usize,
        end: usize,
    ) -> Result<usize, i32> {
        if !self.is_allowed_callout_name(start, end) {
            return Err(ONIGERR_INVALID_CALLOUT_NAME);
        }
        let name = &self.s[start..end];
        BUILTINS
            .iter()
            .position(|b| !is_not_single && b.name == name)
            .ok_or(ONIGERR_UNDEFINED_CALLOUT_NAME)
    }

    fn reg_callout_list_entry(&mut self) -> i32 {
        let callouts = &mut self.reg.extra.make().callouts;
        callouts.push(CalloutListEntry {
            in_: ONIG_CALLOUT_OF_CONTENTS,
            ..CalloutListEntry::default()
        });
        callouts.len() as i32
    }

    fn callout_tag_entry(&mut self, start: usize, end: usize, num: i32) -> Result<(), i32> {
        let name = &self.s[start..end];
        let found = self.reg.extra.callout_tags.iter().any(|(t, _)| t == name);
        if found {
            self.set_error_string(start, end);
        } else {
            self.reg
                .extra
                .make()
                .callout_tags
                .push((name.to_vec(), num));
        }
        self.reg.extra.make().callouts[num as usize - 1].tag = Some((start, end));
        if found {
            return Err(ONIGERR_MULTIPLEX_DEFINED_NAME);
        }
        Ok(())
    }

    /// `setup_ext_callout_list_values`.
    pub(super) fn setup_ext_callout_list_values(&mut self) -> Result<(), i32> {
        let Extras {
            callouts,
            callout_tags: tags,
            ..
        } = self.reg.extra.make();
        for &(_, num) in &*tags {
            callouts[num as usize - 1].flag |= CALLOUT_TAG_LIST_FLAG_TAG_EXIST;
        }

        for e in callouts {
            if e.of != ONIG_CALLOUT_OF_NAME {
                continue;
            }
            for j in 0..e.arg_num {
                if e.types[j] == ONIG_TYPE_TAG {
                    let CalloutValue::TagName { start, end } = e.vals[j] else {
                        return Err(ONIGERR_PARSER_BUG);
                    };
                    let name = &self.s[start..end];
                    let num = tags
                        .iter()
                        .find(|(t, _)| t == name)
                        .map(|&(_, n)| n)
                        .ok_or(ONIGERR_INVALID_CALLOUT_TAG_NAME)?;
                    e.vals[j] = CalloutValue::Tag(num);
                }
            }
        }
        Ok(())
    }

    /// The `[tag]` after a callout: `p` is after the `[`. Returns the tag's range and the
    /// character after `]`.
    fn callout_tag(&self, p: &mut usize) -> Result<((usize, usize), OnigCodePoint), i32> {
        if self.pend(*p) {
            return Err(ONIGERR_END_PATTERN_IN_GROUP);
        }
        let tag_start = *p;
        let mut tag_end = *p;
        while !self.pend(*p) {
            tag_end = *p;
            if self.fetch(p) == u32::from(b']') {
                break;
            }
        }
        if !self.is_allowed_callout_name(tag_start, tag_end) {
            return Err(ONIGERR_INVALID_CALLOUT_TAG_NAME);
        }

        if self.pend(*p) {
            return Err(ONIGERR_END_PATTERN_IN_GROUP);
        }
        let c = self.fetch(p);
        Ok(((tag_start, tag_end), c))
    }

    /// `(?{...}[tag][+-])`, `(?{{...}}[tag][+-])`: `src` is after the first `{`.
    pub(super) fn prs_callout_of_contents(
        &mut self,
        cterm: u8,
        src: &mut usize,
    ) -> Result<NodeId, i32> {
        let close = u32::from(b'}');
        let mut p = *src;

        if self.pend(p) {
            return Err(ONIGERR_INVALID_CALLOUT_PATTERN);
        }

        let mut brace_nest = 0;
        while self.peek_is(p, b'{') {
            brace_nest += 1;
            self.inc(&mut p);
            if self.pend(p) {
                return Err(ONIGERR_INVALID_CALLOUT_PATTERN);
            }
        }

        let mut in_ = ONIG_CALLOUT_IN_PROGRESS;
        let code_start = p;
        let code_end;
        loop {
            if self.pend(p) {
                return Err(ONIGERR_INVALID_CALLOUT_PATTERN);
            }

            let end = p;
            if self.fetch(&mut p) == close {
                let mut i = brace_nest;
                while i > 0 {
                    if self.pend(p) {
                        return Err(ONIGERR_INVALID_CALLOUT_PATTERN);
                    }
                    if self.fetch(&mut p) == close {
                        i -= 1;
                    } else {
                        break;
                    }
                }
                if i == 0 {
                    code_end = end;
                    break;
                }
            }
        }

        if self.pend(p) {
            return Err(ONIGERR_END_PATTERN_IN_GROUP);
        }

        let mut c = self.fetch(&mut p);
        let mut tag = None;
        if c == u32::from(b'[') {
            let (range, next) = self.callout_tag(&mut p)?;
            tag = Some(range);
            c = next;
        }

        if c == u32::from(b'X') || c == u32::from(b'<') || c == u32::from(b'>') {
            if c == u32::from(b'X') {
                in_ |= ONIG_CALLOUT_IN_RETRACTION;
            } else if c == u32::from(b'<') {
                in_ = ONIG_CALLOUT_IN_RETRACTION;
            }
            if self.pend(p) {
                return Err(ONIGERR_END_PATTERN_IN_GROUP);
            }
            c = self.fetch(&mut p);
        }

        if c != u32::from(cterm) {
            return Err(ONIGERR_INVALID_CALLOUT_PATTERN);
        }

        let num = self.reg_callout_list_entry();
        if let Some((start, end)) = tag {
            self.callout_tag_entry(start, end, num)?;
        }

        let node = self
            .env
            .node_new_callout(ONIG_CALLOUT_OF_CONTENTS, num, ONIG_NON_NAME_ID);

        let content = self.s[code_start..code_end].to_vec();
        let e = &mut self.reg.extra.make().callouts[num as usize - 1];
        e.of = ONIG_CALLOUT_OF_CONTENTS;
        e.in_ = in_;
        e.name_id = ONIG_NON_NAME_ID;
        e.content = content;

        *src = p;
        Ok(node)
    }

    /// `prs_long`, of an argument's bytes.
    fn prs_long(&self, s: &[u8]) -> Option<i64> {
        if s.is_empty() {
            return None;
        }

        let mut sign_on = true;
        let mut flag = 1;
        let mut v: i64 = 0;
        let mut p = 0;
        while p < s.len() {
            let c = self.env.enc.mbc_to_code(s, p, s.len());
            p += self.env.enc.mbc_enc_len(s, p);
            if (0x30..=0x39).contains(&c) {
                let d = i64::from(c - 0x30);
                if v > (i64::MAX - d) / 10 {
                    return None;
                }
                v = v * 10 + d;
            } else if sign_on && (c == u32::from(b'-') || c == u32::from(b'+')) {
                if c == u32::from(b'-') {
                    flag = -1;
                }
            } else {
                return None;
            }
            sign_on = false;
        }

        Some(flag * v)
    }

    /// The arguments of `(*name{a,b,..})`, from after the `{`; returns how many there are.
    /// With no `out`, only checks the syntax (C's `skip_mode`).
    fn prs_callout_args(
        &self,
        cterm: u8,
        src: &mut usize,
        max_arg_num: Option<usize>,
        mut out: Option<(&mut ArgTypes, &mut ArgVals)>,
    ) -> Result<usize, i32> {
        let cterm = u32::from(cterm);
        let comma = u32::from(b',');
        let backslash = u32::from(b'\\');
        let mut p = *src;

        if self.pend(p) {
            return Err(ONIGERR_INVALID_CALLOUT_PATTERN);
        }

        let mut c = 0;
        let mut n = 0;
        let mut buf: Vec<u8> = Vec::new();
        while n < ONIG_CALLOUT_MAX_ARGS_NUM {
            let mut cn = 0;
            let mut esc = false;
            let mut eesc = None;
            buf.clear();
            let s = p;
            let mut e;
            loop {
                if self.pend(p) {
                    return Err(ONIGERR_INVALID_CALLOUT_PATTERN);
                }

                e = p;
                c = self.fetch(&mut p);
                if esc {
                    esc = false;
                    if !(c == backslash || c == cterm || c == comma) {
                        // The backslash stays, and counts as a character.
                        e = eesc.unwrap_or(e);
                        cn += 1;
                    }
                } else if c == backslash {
                    esc = true;
                    eesc = Some(e);
                    continue;
                } else if c == cterm || c == comma {
                    break;
                }

                // `add_char`
                if out.is_some() {
                    let bytes = self.s.get(e..p).unwrap_or_default();
                    if buf.len() + bytes.len() > MAX_CALLOUT_ARG_BYTE_LENGTH {
                        return Err(ONIGERR_INVALID_CALLOUT_ARG); // too long argument
                    }
                    buf.extend_from_slice(bytes);
                }
                cn += 1;
            }

            if cn != 0 {
                if max_arg_num.is_some_and(|max| n >= max) {
                    return Err(ONIGERR_INVALID_CALLOUT_ARG);
                }

                if let Some((types, vals)) = &mut out {
                    if types[n] & ONIG_TYPE_LONG != 0 {
                        if let Some(l) = self.prs_long(&buf) {
                            vals[n] = CalloutValue::Long(l);
                            types[n] = ONIG_TYPE_LONG;
                        } else {
                            types[n] &= !ONIG_TYPE_LONG;
                            if types[n] == ONIG_TYPE_VOID {
                                return Err(ONIGERR_INVALID_CALLOUT_ARG);
                            }
                        }
                    }

                    match types[n] {
                        ONIG_TYPE_CHAR => {
                            if cn != 1 {
                                return Err(ONIGERR_INVALID_CALLOUT_ARG);
                            }
                            vals[n] =
                                CalloutValue::Char(self.env.enc.mbc_to_code(&buf, 0, buf.len()));
                        }
                        ONIG_TYPE_STRING => {
                            let mut v = buf.clone();
                            v.resize(e - s, 0);
                            vals[n] = CalloutValue::Str(v);
                        }
                        ONIG_TYPE_TAG => {
                            if eesc.is_some() || !self.is_allowed_callout_name(s, e) {
                                return Err(ONIGERR_INVALID_CALLOUT_TAG_NAME);
                            }
                            vals[n] = CalloutValue::TagName { start: s, end: e };
                        }
                        ONIG_TYPE_VOID | ONIG_TYPE_POINTER => return Err(ONIGERR_PARSER_BUG),
                        _ => {}
                    }
                }

                n += 1;
            }

            if c == cterm {
                break;
            }
        }

        if c != cterm {
            return Err(ONIGERR_INVALID_CALLOUT_PATTERN);
        }

        *src = p;
        Ok(n)
    }

    /// `(*name[TAG]{a,b,..})`: `src` is after the `*`.
    pub(super) fn prs_callout_of_name(
        &mut self,
        cterm: u8,
        src: &mut usize,
    ) -> Result<NodeId, i32> {
        let cterm_code = u32::from(cterm);
        let mut p = *src;

        if self.pend(p) {
            return Err(ONIGERR_INVALID_CALLOUT_PATTERN);
        }

        let name_start = p;
        let name_end;
        let mut c;
        loop {
            if self.pend(p) {
                return Err(ONIGERR_END_PATTERN_IN_GROUP);
            }
            let end = p;
            c = self.fetch(&mut p);
            if c == cterm_code || c == u32::from(b'[') || c == u32::from(b'{') {
                name_end = end;
                break;
            }
        }

        if !self.is_allowed_callout_name(name_start, name_end) {
            return Err(ONIGERR_INVALID_CALLOUT_NAME);
        }

        let mut tag = None;
        if c == u32::from(b'[') {
            let (range, next) = self.callout_tag(&mut p)?;
            tag = Some(range);
            c = next;
        }

        let mut types: ArgTypes = [ONIG_TYPE_VOID; ONIG_CALLOUT_MAX_ARGS_NUM];
        let mut vals: ArgVals = Default::default();
        let has_args = c == u32::from(b'{');
        let mut arg_num = 0;
        let mut is_not_single = false;
        if has_args {
            if self.pend(p) {
                return Err(ONIGERR_END_PATTERN_IN_GROUP);
            }

            // read for single check only
            let save = p;
            self.prs_callout_args(b'}', &mut p, None, None)?;
            is_not_single = !self.peek_is(p, cterm);
            p = save;
        }

        let name_id = self.get_callout_name_id(is_not_single, name_start, name_end)?;
        let builtin = &BUILTINS[name_id];
        let max_arg_num = builtin.types.len();
        types[..max_arg_num].copy_from_slice(builtin.types);

        if has_args {
            arg_num = self.prs_callout_args(
                b'}',
                &mut p,
                Some(max_arg_num),
                Some((&mut types, &mut vals)),
            )?;
            if self.pend(p) {
                return Err(ONIGERR_END_PATTERN_IN_GROUP);
            }
            c = self.fetch(&mut p);
        }

        let opt_arg_num = usize::from(builtin.default.is_some());
        if arg_num > max_arg_num || arg_num < max_arg_num - opt_arg_num {
            return Err(ONIGERR_INVALID_CALLOUT_ARG);
        }

        if c != cterm_code {
            return Err(ONIGERR_INVALID_CALLOUT_PATTERN);
        }

        let num = self.reg_callout_list_entry();
        if let Some((start, end)) = tag {
            self.callout_tag_entry(start, end, num)?;
        }

        let name_id_num = name_id as i32 + 1;
        let node = self
            .env
            .node_new_callout(ONIG_CALLOUT_OF_NAME, num, name_id_num);

        if let Some(default) = builtin.default {
            if arg_num < max_arg_num {
                vals[max_arg_num - 1] = match default {
                    Default1::Char(c) => CalloutValue::Char(u32::from(c)),
                    Default1::Long(l) => CalloutValue::Long(l),
                };
            }
        }

        let e = &mut self.reg.extra.make().callouts[num as usize - 1];
        e.of = ONIG_CALLOUT_OF_NAME;
        e.in_ = builtin.in_;
        e.name_id = name_id_num;
        e.callout_type = ONIG_CALLOUT_TYPE_SINGLE;
        e.arg_num = max_arg_num;
        e.passed_num = arg_num;
        e.types = types;
        e.vals = vals;

        *src = p;
        Ok(node)
    }
}
