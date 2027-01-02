//! The compiler: `regcomp.c`.
//!
//! [`onig_new`] parses a pattern, rewrites the tree (`passes`, `tune`), derives the search hints
//! (`optimize`) and writes the byte code (`codegen`) into a [`Regex`].
//!
//! `onig_capture_tree_traverse` (regtrav.c), `onig_detect_can_be_slow_pattern` and the rest of
//! the API that nothing in scope calls are left out.

mod codegen;
mod fuse;
mod one_pass;
mod ops;
mod optimize;
mod passes;
mod tune;

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::ops::{Deref, DerefMut};

use crate::enc::Encoding;
use crate::error::{onig_error_code_to_str, OnigErrorInfo};
use crate::parse::*;
use crate::syntax::*;
use crate::types::*;

pub(crate) use fuse::OTHER_ROOM;
pub(crate) use one_pass::{First, MOST_REPEATS, SHORT};
pub use one_pass::{Mode, OnePass};
pub use ops::*;
pub use optimize::Exact;

/// A compiled pattern: a [`Program`] that has passed `Program::verify`, and that nothing can
/// change since. The matcher does not check again what `verify` did, so there is no other way to
/// make one than `Regex::verified` and no way to a `&mut Program` in one.
#[derive(Debug, Clone)]
pub struct Regex(Program);

impl Deref for Regex {
    type Target = Program;

    #[inline(always)]
    fn deref(&self) -> &Program {
        &self.0
    }
}

impl Regex {
    /// What `ok` makes of it, so that it is moved only once: it is large.
    #[inline(always)]
    fn verified<R, E>(
        program: Program,
        ok: impl FnOnce(Self) -> R,
        err: impl FnOnce() -> E,
    ) -> Result<R, E> {
        if program.verify() {
            Ok(ok(Self(program)))
        } else {
            Err(err())
        }
    }
}

/// Whether a program is only a string, a single character at the end, or a bare buffer anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Literal {
    No,
    Anywhere,
    /// It ends with `\z`.
    AtEnd,
    /// It ends with `\Z`, and has no newline.
    AtLastLine,
    /// A single `takes_one` character followed by `\z`.
    CharAtEnd,
    /// A single `takes_one` character followed by `\Z`.
    CharAtLastLine,
    /// Only `\A` (or `^` under Perl_NG).
    BeginBuf,
    /// Only `\z`.
    EndBuf,
    /// Only `\Z` (or `$` under Perl_NG).
    SemiEndBuf,
}

/// `regex_t` (`struct re_pattern_buffer`) with `extp`, as the compiler builds it.
#[derive(Debug, Clone)]
pub struct Program {
    /// The byte code.
    pub ops: Vec<Op>,
    /// Capture groups, counted from 1.
    pub num_mem: i32,
    /// `OP_REPEAT` ids.
    pub num_repeat: i32,
    /// `OP_EMPTY_CHECK_START` ids.
    pub num_empty_check: i32,
    /// Number of subexp calls.
    pub num_call: i32,
    /// `(?@...)` groups.
    pub capture_history: MemStatusType,
    pub push_mem_start: MemStatusType,
    pub push_mem_end: MemStatusType,
    pub stack_pop_level: StackPopLevel,
    pub repeat_range: Vec<RepeatRange>,
    /// The sets for `Follow::then`.
    pub(crate) seconds: Vec<BitSet>,
    /// Whether the program is only the string `exact`, so that where that is, is the match.
    pub literal: Literal,
    /// Whether an attempt never has to go back, so that `exec::one_pass` can make it, once it is
    /// known.
    pub(crate) one_pass: one_pass::Found,
    /// Whether there is a condition without an else, for `can_lack`.
    pub(crate) lacks_else: bool,

    pub enc: Encoding,
    pub options: OnigOptionType,
    pub syntax: &'static OnigSyntaxType,
    pub case_fold_flag: OnigCaseFoldType,
    pub extra: Extra,

    // optimization info (string search, char map and anchors)
    pub optimize: OptimizeType,
    /// Subject length below which the search cannot match.
    pub threshold_len: i32,
    /// `ANCR_*` bits.
    pub anchor: u32,
    pub anc_dist_min: OnigLen,
    pub anc_dist_max: OnigLen,
    pub sub_anchor: u32,
    /// `exact..exact_end`; empty when there is none.
    pub exact: Exact,
    /// Offsets of the two bytes of `exact` that `find_exact` looks for.
    pub exact_pair: (u8, u8),
    /// The character map as a set, when `optimize` is `Map`.
    pub map_set: BitSet,
    /// Slim Teddy multi-literal SIMD prefilter when `optimize == Map`, `dist_min == 0`,
    /// `dist_max == 0`, and no callouts are present.
    pub(crate) teddy: Option<Box<crate::simd::Teddy>>,
    pub dist_min: OnigLen,
    pub dist_max: OnigLen,
}

/// What `onig_new` returns on failure: the code and the `OnigErrorInfo` it filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnigError {
    pub code: i32,
    pub info: OnigErrorInfo,
}

impl OnigError {
    fn with_par(code: i32, enc: Encoding, par: &[u8]) -> Self {
        Self {
            code,
            info: OnigErrorInfo {
                enc,
                par: par.to_vec(),
            },
        }
    }

    /// `onig_error_code_to_str`: bytes, which may cut a UTF-8 character.
    pub fn message(&self) -> Vec<u8> {
        onig_error_code_to_str(self.code, Some(&self.info))
    }
}

/// The parse and tune state before a [`Program`] is allocated: what C keeps in `regex_t`
/// (parser fields) and `ParseEnv`.
pub(crate) struct Tuner<'a, 'p> {
    pub(crate) reg: &'a mut ParseReg,
    pub(crate) env: &'a mut ParseEnv<'p>,
}

/// The state of one compilation after `parse_and_tune` has succeeded.
pub(crate) struct Compiler<'a, 'p> {
    pub(crate) tuner: Tuner<'a, 'p>,
    pub(crate) re: &'a mut Program,
    /// `UnsetAddrList`: the index of an `OP_CALL` and the group it calls.
    pub(crate) unset_addr_list: Vec<(usize, NodeId)>,
    /// `fuse::HAS_*` bits recorded during codegen to skip unnecessary specialization passes.
    pub(crate) codegen_flags: u8,
}

impl<'a, 'p> Deref for Compiler<'a, 'p> {
    type Target = Tuner<'a, 'p>;

    #[inline(always)]
    fn deref(&self) -> &Tuner<'a, 'p> {
        &self.tuner
    }
}

impl<'a, 'p> DerefMut for Compiler<'a, 'p> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Tuner<'a, 'p> {
        &mut self.tuner
    }
}

/// `onig_new`: compiles `pattern`. A `parse_depth_limit` of 0 is the default
/// (`onig_set_parse_depth_limit`).
///
/// An error code can be 1: `(?<=a{0}b{0})` makes C return that.
pub fn onig_new(
    pattern: &[u8],
    option: OnigOptionType,
    enc: Encoding,
    syntax: &'static OnigSyntaxType,
    parse_depth_limit: u32,
) -> Result<Regex, OnigError> {
    onig_new_as(
        pattern,
        option,
        enc,
        syntax,
        parse_depth_limit,
        |re| re,
        OnigError::with_par,
    )
}

/// `onig_new`, for a caller that has it in something else. Passes the error parameter as a
/// borrowed slice so callers that format it directly avoid allocating an intermediate `Vec`.
#[inline(always)]
pub(crate) fn onig_new_as<R, E>(
    pattern: &[u8],
    option: OnigOptionType,
    enc: Encoding,
    syntax: &'static OnigSyntaxType,
    parse_depth_limit: u32,
    ok: impl FnOnce(Regex) -> R,
    err: impl FnOnce(i32, Encoding, &[u8]) -> E,
) -> Result<R, E> {
    match onig_reg_init(option, ONIGENC_CASE_FOLD_DEFAULT, enc, syntax) {
        Ok(mut reg) => onig_compile_as(&mut reg, pattern, parse_depth_limit, ok, err),
        Err(code) => Err(err(code, enc, &[])),
    }
}

/// `onig_compile`, on a freshly initialized `reg`.
pub fn onig_compile(
    reg: &mut ParseReg,
    pattern: &[u8],
    parse_depth_limit: u32,
) -> Result<Regex, OnigError> {
    onig_compile_as(
        reg,
        pattern,
        parse_depth_limit,
        |re| re,
        OnigError::with_par,
    )
}

#[inline(always)]
fn onig_compile_as<R, E>(
    reg: &mut ParseReg,
    pattern: &[u8],
    parse_depth_limit: u32,
    ok: impl FnOnce(Regex) -> R,
    err: impl FnOnce(i32, Encoding, &[u8]) -> E,
) -> Result<R, E> {
    let mut env = ParseEnv::new(pattern, parse_depth_limit);
    let root = match parse_and_tune_env(reg, &mut env) {
        Ok(root) => root,
        Err(code) => return Err(err(code, env.enc, env.error_par())),
    };
    let mut re = Program::empty(reg);
    if let Err(code) = compile_program(reg, &mut env, root, &mut re) {
        // C does not fill in the error string for these.
        return Err(err(code, reg.enc, &[]));
    }
    Regex::verified(re, ok, || err(ONIGERR_PARSER_BUG, reg.enc, &[]))
}

#[inline(never)]
fn parse_and_tune_env(reg: &mut ParseReg, env: &mut ParseEnv<'_>) -> Result<NodeId, i32> {
    let mut t = Tuner { reg, env };
    t.parse_and_tune()
}

/// Everything after `parse_and_tune`, once the pattern is known valid.
#[inline(never)]
fn compile_program(
    reg: &mut ParseReg,
    env: &mut ParseEnv<'_>,
    root: NodeId,
    re: &mut Program,
) -> Result<(), i32> {
    re.num_call = env.num_call;
    let flags = {
        let mut c = Compiler {
            tuner: Tuner {
                reg: &mut *reg,
                env: &mut *env,
            },
            re: &mut *re,
            unset_addr_list: Vec::new(),
            codegen_flags: 0,
        };
        c.compile(root)?;
        c.codegen_flags
    };

    re.options = reg.options;
    re.case_fold_flag = reg.case_fold_flag;
    re.num_mem = reg.num_mem;
    re.extra = core::mem::take(&mut reg.extra);
    re.specialize(flags);
    re.ops.push(Op::Finish);
    re.literal = re.only_literal();
    Ok(())
}

/// `onig_number_of_captures`.
pub fn onig_number_of_captures(reg: &Regex) -> i32 {
    reg.num_mem
}

/// The options with which a match is not simply the first way through the program.
pub(crate) const NOT_FIRST_MATCH: OnigOptionType =
    ONIG_OPTION_FIND_LONGEST | ONIG_OPTION_FIND_NOT_EMPTY | ONIG_OPTION_MATCH_WHOLE_STRING;

impl Program {
    /// For `literal`.
    fn only_literal(&self) -> Literal {
        let (string, anchor, kind) = match self.code() {
            [Op::BeginBuf, Op::End] => {
                return if self.num_mem == 0
                    && self.anchor == ANCR_BEGIN_BUF
                    && self.sub_anchor == 0
                    && self.options
                        & (NOT_FIRST_MATCH | ONIG_OPTION_NOTBOL | ONIG_OPTION_NOT_BEGIN_STRING)
                        == 0
                {
                    Literal::BeginBuf
                } else {
                    Literal::No
                };
            }
            [Op::EndBuf, Op::End] => {
                return if self.num_mem == 0
                    && self.anchor == ANCR_END_BUF
                    && self.sub_anchor == 0
                    && self.options
                        & (NOT_FIRST_MATCH | ONIG_OPTION_NOTEOL | ONIG_OPTION_NOT_END_STRING)
                        == 0
                {
                    Literal::EndBuf
                } else {
                    Literal::No
                };
            }
            [Op::SemiEndBuf, Op::End] => {
                return if self.num_mem == 0
                    && self.anchor == ANCR_SEMI_END_BUF
                    && self.sub_anchor == 0
                    && self.options
                        & (NOT_FIRST_MATCH | ONIG_OPTION_NOTEOL | ONIG_OPTION_NOT_END_STRING)
                        == 0
                {
                    Literal::SemiEndBuf
                } else {
                    Literal::No
                };
            }
            [string, Op::End] => (string, 0, Literal::Anywhere),
            [string, Op::EndBuf, Op::End] => (string, ANCR_END_BUF, Literal::AtEnd),
            [string, Op::SemiEndBuf, Op::End] => (string, ANCR_SEMI_END_BUF, Literal::AtLastLine),
            _ => return Literal::No,
        };
        let n = match string {
            Op::Str1 { .. } => Some(1),
            Op::Str2 { .. } => Some(2),
            Op::Str { s, .. } => Some(s.len()),
            _ => None,
        };
        if let Some(n) = n {
            if kind == Literal::AtLastLine && self.exact.contains(&b'\n') {
                return Literal::No;
            }
            let is_all = self.optimize == OptimizeType::StrFast
                && self.exact.len() == n
                && self.dist_min == 0
                && self.dist_max == 0
                && self.anchor == anchor
                && (anchor == 0
                    || self.anc_dist_min as usize == n && self.anc_dist_max as usize == n)
                && self.sub_anchor == 0
                && self.options & NOT_FIRST_MATCH == 0
                && (anchor == 0
                    || self.options & (ONIG_OPTION_NOTEOL | ONIG_OPTION_NOT_END_STRING) == 0);
            if is_all {
                // the parser refuses it; C could find it before the last place for it
                debug_assert!(
                    !matches!(self.exact.first(), Some(0x80..=0xbf)) || self.enc != Encoding::Utf8
                );
                return kind;
            }
            return Literal::No;
        }
        if anchor != 0
            && fuse::takes_one(string)
            && self.num_mem == 0
            && self.anchor == anchor
            && self.sub_anchor == 0
            && self.options & (NOT_FIRST_MATCH | ONIG_OPTION_NOTEOL | ONIG_OPTION_NOT_END_STRING)
                == 0
        {
            return if anchor == ANCR_END_BUF {
                Literal::CharAtEnd
            } else {
                Literal::CharAtLastLine
            };
        }
        Literal::No
    }

    #[inline(always)]
    fn empty(reg: &ParseReg) -> Self {
        Self {
            ops: Vec::new(),
            num_mem: 0,
            literal: Literal::No,
            one_pass: one_pass::Found::default(),
            lacks_else: false,
            num_repeat: 0,
            num_empty_check: 0,
            num_call: 0,
            capture_history: 0,
            push_mem_start: 0,
            push_mem_end: 0,
            stack_pop_level: StackPopLevel::Free,
            repeat_range: Vec::new(),
            seconds: Vec::new(),
            enc: reg.enc,
            options: reg.options,
            syntax: reg.syntax,
            case_fold_flag: reg.case_fold_flag,
            extra: Extra::default(),
            optimize: OptimizeType::None,
            threshold_len: 0,
            anchor: 0,
            anc_dist_min: 0,
            anc_dist_max: 0,
            sub_anchor: 0,
            exact: Exact::default(),
            exact_pair: (0, 0),
            map_set: BitSet::default(),
            teddy: None,
            dist_min: 0,
            dist_max: 0,
        }
    }

    /// `map` and `map_offset`: the character map, or the skip table of the quick search. The
    /// search only needs them for a string that cannot be searched for backward, so they are
    /// made when they are asked for.
    pub fn map(&self) -> ([u8; CHAR_MAP_SIZE], i32) {
        match self.optimize {
            OptimizeType::StrFast | OptimizeType::StrFastStepForward => {
                optimize::skip_table(self.enc, &self.exact)
            }
            _ => (
                core::array::from_fn(|c| u8::from(bitset_at(&self.map_set, c as u32))),
                0,
            ),
        }
    }

    /// The byte code.
    pub fn ops(&self) -> &[Op] {
        &self.ops
    }

    /// The byte code without the trailing [`Op::Finish`] sentinel.
    #[inline(always)]
    pub(crate) fn code(&self) -> &[Op] {
        match self.ops.split_last() {
            Some((Op::Finish, code)) => code,
            _ => &self.ops,
        }
    }

    /// The number of capture groups, counted from 1.
    pub fn num_mem(&self) -> i32 {
        self.num_mem
    }

    /// The ranges of the `OP_REPEAT` ids.
    pub fn repeat_range(&self) -> &[RepeatRange] {
        &self.repeat_range
    }

    /// `onig_number_of_captures`.
    pub fn number_of_captures(&self) -> i32 {
        self.num_mem
    }

    /// The named groups and their numbers, in `onig_foreach_name`'s order.
    pub fn names(&self) -> impl Iterator<Item = &NameEntry> {
        self.extra.names.iter()
    }
}

impl Tuner<'_, '_> {
    /// `parse_and_tune`.
    fn parse_and_tune(&mut self) -> Result<NodeId, i32> {
        let mut root = onig_parse_tree(self.reg, self.env)?;

        if self.env.flags & PE_FLAG_HAS_WHOLE_OPTIONS != 0 {
            self.check_whole_options_position(root)?;
        }

        // C always goes through the tree for it
        if self.env.tree.may_reduce {
            self.reduce_string_list(root)?;
        } else {
            debug_assert!(self.is_reduced(root));
        }

        // mixed use named group and no-named group
        if self.env.num_named > 0
            && self
                .env
                .syntax
                .is_behavior(ONIG_SYN_CAPTURE_ONLY_NAMED_GROUP)
            && self.reg.options & ONIG_OPTION_CAPTURE_GROUP == 0
        {
            if self.env.num_named != self.env.num_mem {
                root = self.disable_noname_group_capture(root)?;
            } else {
                self.numbered_ref_check(root)?;
            }
        }

        // which does nothing to a tree without one
        if self.env.backref_num != 0 {
            self.check_backrefs(root)?;
        }

        if self.env.num_call > 0 {
            self.tune_call(root, 0)?;
            self.tune_call2(root);
            self.recursive_call_check_trav(root, 0);
            self.infinite_recursive_call_check_trav(root)?;
            self.tune_called_state(root, 0);
        }

        self.tune_tree(root, 0)?;

        if self.env.backref_num != 0
            && self.env.flags & PE_FLAG_HAS_EMPTY_REPEAT != 0
            && self.set_empty_repeat_node_trav(root, None)
        {
            self.set_parent_node_trav(root, None);
            self.set_empty_status_check_trav(root);
        }

        Ok(root)
    }
}

impl Compiler<'_, '_> {
    /// The rest of `onig_compile`.
    fn compile(&mut self, root: NodeId) -> Result<(), i32> {
        self.re.capture_history = self.tuner.env.cap_history;
        self.re.push_mem_start = self.tuner.env.backtrack_mem | self.tuner.env.cap_history;

        let kept = self.tuner.env.backrefed_mem | self.tuner.env.cap_history;
        self.re.push_mem_end = if !self.tuner.reg.extra.callouts.is_empty() {
            self.re.push_mem_start
        } else if self.re.push_mem_start & 1 != 0 {
            // MEM_STATUS_IS_ALL_ON
            kept
        } else {
            self.re.push_mem_start & kept
        };

        self.set_optimize_info_from_tree(root)?;

        // Pre-size from the tuned tree so most patterns emit bytecode without reallocating.
        let room = self.tuner.env.tree.nodes.len()
            + self.tuner.env.num_mem.max(0) as usize
            + (self.tuner.env.tree.extra_ops as usize).min(256)
            + 2;
        self.re.ops = Vec::with_capacity(room);
        self.compile_tree(root)?;
        if self.tuner.env.keep_num > 0 {
            self.add_op(|| Op::UpdateVar {
                kind: UPDATE_VAR_KEEP_FROM_STACK_LAST,
                id: 0,
                clear: false,
            });
        }
        self.add_op(|| Op::End);

        if self.tuner.env.num_call > 0 {
            self.fix_unset_addr_list()?;
        }

        self.re.stack_pop_level = if self.re.push_mem_end != 0
            || !self.tuner.reg.extra.callouts.is_empty()
            || self.tuner.env.num_call > 0
        {
            StackPopLevel::All
        } else if self.re.push_mem_start != 0 {
            StackPopLevel::MemStart
        } else {
            StackPopLevel::Free
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alloc::boxed::Box;

    use super::*;

    /// `verify` on `ops` followed by `End` and the trailing `Finish` sentinel, with two groups
    /// and one repeat.
    fn accepts(ops: &[Op]) -> bool {
        let reg = onig_reg_init(0, 0, Encoding::Utf8, &ONIG_SYNTAX_PERL_NG).unwrap();
        let mut p = Program::empty(&reg);
        p.ops = ops.to_vec();
        p.ops.push(Op::End);
        p.ops.push(Op::Finish);
        p.num_mem = 2;
        p.repeat_range.push(RepeatRange::default());
        p.verify()
    }

    #[test]
    fn verify_refuses_what_the_matcher_would_not_check() {
        assert!(accepts(&[]));
        assert!(accepts(&[Op::Jump { addr: 1 }]));
        for addr in [2, -1, i32::MIN, i32::MAX] {
            for op in [
                Op::Jump { addr },
                Op::Push { addr },
                Op::PushSuper { addr },
                Op::PushLoop {
                    addr,
                    follow: Follow::default(),
                },
                Op::PushPopLoop { addr },
                Op::PushOrJumpExact1 { addr, c: 0 },
                Op::PushOrJumpLoop {
                    addr,
                    c: 0,
                    follow: Follow::default(),
                },
                Op::PushSet {
                    addr,
                    first: Follow::default(),
                    other: None,
                },
                Op::PushMem {
                    addr,
                    num: 0,
                    first: Follow::default(),
                    other: None,
                },
                Op::PushStr1 {
                    addr,
                    c: 0,
                    next: Next::default(),
                },
                Op::PushIfPeekNext { addr, c: 0 },
                Op::PushIfPeekNextLoop {
                    addr,
                    c: 0,
                    disjoint: false,
                },
                Op::PushIfPeekNextLoop {
                    addr,
                    c: 0,
                    disjoint: true,
                },
                Op::Repeat { id: 0, addr },
                Op::RepeatNg { id: 0, addr },
                Op::RepeatOneNg {
                    id: 0,
                    addr,
                    lower: 0,
                    upper: 1,
                    follow: Follow::default(),
                },
                Op::StepBackStart {
                    initial: 0,
                    remaining: 0,
                    addr,
                },
            ] {
                assert!(!accepts(core::slice::from_ref(&op)), "{op:?}");
            }
        }
        for next in [Next(0).0 + 2 * Next::STEP, -Next::STEP, 1, i32::MAX].map(Next) {
            for op in [
                Op::Str1 { c: 0, next },
                Op::Word { next },
                Op::MemEnd { num: 0, next },
                Op::PushStr1 {
                    addr: 1,
                    c: 0,
                    next,
                },
            ] {
                assert!(!accepts(core::slice::from_ref(&op)), "{op:?}");
            }
        }
        // invalid bounds on fused bounded repeat ops
        for (lower, upper) in [(0, 0), (2, 1)] {
            for op in [
                Op::RepeatOne {
                    id: 0,
                    addr: 1,
                    lower,
                    upper,
                    follow: Follow::default(),
                },
                Op::RepeatOneNg {
                    id: 0,
                    addr: 1,
                    lower,
                    upper,
                    follow: Follow::default(),
                },
            ] {
                assert!(!accepts(&[op, Op::AnyChar]), "{lower}..={upper}");
            }
        }
        // where it goes on, by which way it does, and the groups that it sets
        let lazy = |addr, next: i32, after: i32, mem_end, mem_start| Op::PushLazy {
            addr,
            next: Next(next * Next::STEP),
            lazy: Box::new(Lazy {
                first: Follow {
                    mem_end,
                    ..Follow::default()
                },
                is_exact: false,
                takes: [0; BITSET_REAL_SIZE],
                stop: [0; BITSET_REAL_SIZE],
                after: Next(after * Next::STEP),
                mem_start,
                if_below: None,
            }),
        };
        assert!(accepts(&[lazy(1, 1, 0, 2, 2)]));
        for op in [
            lazy(2, 1, 0, 0, 0),
            lazy(-1, 1, 0, 0, 0),
            lazy(1, 2, 0, 0, 0),
            lazy(1, -1, 0, 0, 0),
            lazy(1, 1, 2, 0, 0),
            lazy(1, 1, -1, 0, 0),
            lazy(1, 1, 0, 3, 0),
            lazy(1, 1, 0, -1, 0),
            lazy(1, 1, 0, 0, 3),
            lazy(1, 1, 0, 0, -1),
        ] {
            assert!(!accepts(core::slice::from_ref(&op)), "{op:?}");
        }
        // a branch, the number of the last one, and whether that is right
        for (branch, last, right) in [(0, 1, true), (1, 1, false), (0, 2, false)] {
            let table = AltTable {
                by_byte: [last; CHAR_MAP_SIZE],
                branches: [branch, 1].map(|b| Next(b * Next::STEP)).to_vec().into(),
            };
            let table = table.into();
            assert_eq!(accepts(&[Op::PushTable { addr: 1, table }]), right);
        }
        for addr in [2, usize::MAX] {
            assert!(!accepts(&[Op::Call { addr }]));
        }
        // skips the operation after it
        assert!(!accepts(&[Op::EmptyCheckEnd { mem: 0 }]));
        assert!(accepts(&[Op::EmptyCheckEnd { mem: 0 }, Op::Fail]));
        for num in [-1, 3] {
            assert!(!accepts(&[Op::MemStart { num }]));
            let next = Next::default();
            assert!(!accepts(&[Op::MemEnd { num, next }]));
            assert!(!accepts(&[Op::MemEndPush { num, next }]));
            assert!(!accepts(&[Op::MemEndPushRec { num }]));
            assert!(!accepts(&[Op::BackrefN { n: num }]));
            assert!(!accepts(&[Op::BackrefCheck {
                ns: [1, num].into()
            }]));
        }
        assert!(accepts(&[Op::RepeatInc { id: 0 }]));
        for id in [-1, 1] {
            assert!(!accepts(&[Op::RepeatInc { id }]));
        }
        assert!(!accepts(&[Op::CalloutName { num: 1, id: 1 }]));
        assert!(!accepts(&[Op::Finish]));
    }

    /// Each entry of the table on its own, at the least number that is wrong and around it.
    #[test]
    fn verify_refuses_a_table_with_one_wrong_entry() {
        let one_by_one = |table: &AltTable| {
            let is_branch = |&j: &u8| usize::from(j) < table.branches.len();
            table.by_byte.iter().all(is_branch)
        };
        let step = if cfg!(miri) { 51 } else { 1 };
        for n in [0usize, 1, 2, 3, 16, 100, 250, 254, 255, 256, 257] {
            // all of them go to what follows, or, but for the last, to where they are
            let mut branches = alloc::vec![Next(0); n];
            if let Some(last) = branches.last_mut() {
                *last = Next(Next::STEP);
            }
            let others = [0, n.saturating_sub(1)].map(|j| j.min(255) as u8);
            for at in (0..CHAR_MAP_SIZE).step_by(step) {
                for j in [n.wrapping_sub(1), n, n + 1, 255] {
                    let Ok(j) = u8::try_from(j) else { continue };
                    for other in others {
                        let mut table = AltTable {
                            by_byte: [other; CHAR_MAP_SIZE],
                            branches: branches.clone().into(),
                        };
                        table.by_byte[at] = j;
                        let right = one_by_one(&table);
                        assert_eq!(right, usize::from(j) < n);
                        assert_eq!(fuse::all_below(&table.by_byte, n), right);
                        let table = table.into();
                        let is_accepted = accepts(&[Op::PushTable { addr: 1, table }]);
                        assert_eq!(is_accepted, right, "{n} branches, {j} at {at}");
                    }
                }
            }
        }
    }

    /// The only way to a `Regex` is by what `verify` says.
    #[test]
    fn verified_refuses_what_verify_refuses() {
        let reg = onig_reg_init(0, 0, Encoding::Utf8, &ONIG_SYNTAX_PERL_NG).unwrap();
        for (op, is_right) in [(Op::Jump { addr: 1 }, true), (Op::Jump { addr: 2 }, false)] {
            let mut p = Program::empty(&reg);
            p.ops = [op, Op::End, Op::Finish].to_vec();
            let is_made = Regex::verified(p, |_| (), || ()).is_ok();
            assert_eq!(is_made, is_right);
        }
    }

    /// The name of an operation, without what it holds.
    fn name(op: &Op) -> alloc::string::String {
        let all = alloc::format!("{op:?}");
        all.chars().take_while(|c| c.is_alphanumeric()).collect()
    }

    /// No text that an operation takes starts with a byte that is not in its set, and of the ASCII
    /// characters it has no others.
    #[test]
    fn first_bytes_has_all_that_an_operation_can_take() {
        const PATTERNS: [&str; 18] = [
            "a",
            "ab",
            "abcdef",
            "é",
            "éa",
            "[a-c]",
            "[a-cé]",
            "[a-cé-あ]",
            "[éあ]",
            "[^a-c]",
            "[^é]",
            "[^a-cé]",
            "[^a-cé-あ]",
            "\\w",
            "\\W",
            "[\\W]",
            "[^\\W]",
            "[^\\Wé]",
        ];
        // that of a class with such characters says nothing about their bytes
        let mb = crate::enc::unicode::Ranges::from(&[1, 0xe9, 0xe9][..]);
        for bs in [[0; BITSET_REAL_SIZE], [!0; BITSET_REAL_SIZE]] {
            let next = Next::default();
            let mix = Op::CClassMix {
                bs,
                next,
                mb: mb.clone(),
            };
            let not = Op::CClassMixNot { bs, mb: mb.clone() };
            for (op, ascii) in [(mix, bs[0]), (not, !bs[0])] {
                let want = [ascii, ascii, ascii, ascii, !0, !0, !0, !0];
                assert_eq!(fuse::first_bytes(&op), Some(want), "{op:?}");
            }
        }

        let mut seen = alloc::collections::BTreeSet::new();
        for enc in [Encoding::Utf8, Encoding::Ascii] {
            for (pattern, options) in PATTERNS
                .into_iter()
                .flat_map(|p| [(p, 0), (p, ONIG_OPTION_WORD_IS_ASCII)])
            {
                let syntax = &ONIG_SYNTAX_PERL_NG;
                let Ok(re) = onig_new(pattern.as_bytes(), options, enc, syntax, 0) else {
                    panic!("{pattern}");
                };
                let Some(set) = fuse::first_bytes(&re.ops[0]) else {
                    // which can take any that is no such character
                    assert!(matches!(re.ops[0], Op::CClassMbNot { .. }), "{pattern}");
                    continue;
                };
                seen.insert(name(&re.ops[0]));
                let mut ascii = [0; BITSET_REAL_SIZE];
                let mut look = |text: &[u8]| {
                    let mut mp = crate::exec::MatchParam::default();
                    let end = text.len();
                    let r =
                        crate::exec::onig_search_with_param(&re, text, 0, end, None, 0, &mut mp);
                    if r == Ok(Some(0)) {
                        let c = u32::from(text[0]);
                        assert!(bitset_at(&set, c), "{pattern} {enc:?} {text:x?}");
                        bitset_set_bit(&mut ascii, c);
                    }
                };
                for c in (0..0x3100).chain([0xffff, 0x10000, 0x10ffff]) {
                    for more in ["", "a", "b", "bcdef"] {
                        if let Some(c) = char::from_u32(c) {
                            look(alloc::format!("{c}{more}").as_bytes());
                        }
                    }
                }
                for c in 0x80..=0xff {
                    look(&[c]);
                }
                assert_eq!(set[..4], ascii[..4], "{pattern} {enc:?}");
            }
        }
        assert_eq!(
            seen.into_iter().collect::<Vec<_>>(),
            [
                "CClass",
                "CClassMb",
                "CClassMix",
                "CClassMixNot",
                "CClassNot",
                "NoWord",
                "NoWordAscii",
                "Str",
                "Str1",
                "Str2",
                "Word",
                "WordAscii"
            ]
        );
    }

    #[test]
    fn verify_wants_an_end() {
        let reg = onig_reg_init(0, 0, Encoding::Utf8, &ONIG_SYNTAX_PERL_NG).unwrap();
        let mut p = Program::empty(&reg);
        assert!(!p.verify());
        p.ops.push(Op::Fail);
        assert!(!p.verify());
        p.ops = [Op::End].to_vec();
        assert!(!p.verify());
        p.ops = [Op::Finish].to_vec();
        assert!(!p.verify());
        p.ops = [Op::Fail, Op::Finish].to_vec();
        assert!(!p.verify());
        p.ops = [Op::End, Op::Finish].to_vec();
        assert!(p.verify());
    }

    /// Whether the parser says that there may be strings to join in `pattern`, and whether there
    /// are none. `None` if it refuses the pattern.
    fn joins(pattern: &[u8], option: OnigOptionType, enc: Encoding) -> Option<(bool, bool)> {
        let mut reg = onig_reg_init(option, ONIGENC_CASE_FOLD_DEFAULT, enc, &ONIG_SYNTAX_PERL_NG)
            .expect("the options are valid");
        let mut env = ParseEnv::new(pattern, 0);
        let root = onig_parse_tree(&mut reg, &mut env).ok()?;
        let may_reduce = env.tree.may_reduce;
        let mut t = Tuner {
            reg: &mut reg,
            env: &mut env,
        };
        Some((may_reduce, t.is_reduced(root)))
    }

    #[test]
    fn the_parser_knows_where_strings_meet() {
        for p in [
            r"a(?:b)",
            r"(?:a)b",
            r"(?:a)(?:b)",
            r"a(?:)",
            r"a(?:)b",
            r"a\Qb\E",
            r"\Qa\Eb",
            r"a\Q\Eb",
            r"a\x{62}",
            r"\x62\x63",
            r"a{1}b",
            r"ab{1}c",
            r"a(?:b.)",
            r"x(?:.a)b",
            r"a(?:bc*)",
            r"(a(?:b))",
            r"(?i:a(?:b))",
            r"(?i)a(?:b)",
            r"(x)?(?(1)a(?:b)|c)",
            r"(x)?(?(1)c|a(?:b))",
            r"(?~a(?:b))",
            r"(?=a(?:b))",
            r"(?:a(?:b))*",
            r".|a(?:b)",
        ] {
            assert_eq!(
                joins(p.as_bytes(), 0, Encoding::Utf8),
                Some((true, false)),
                "{p}"
            );
        }

        // all of up to three of these after each other, alone and below something
        #[rustfmt::skip]
        const PARTS: [&[u8]; 48] = [
            b"a", b"bc", b"s", "\u{e9}".as_bytes(), b"\\.", b" ", b"#x\n", b"(?#c)",
            b"\\Qd\\E", b"\\Q\\E", b"\\x62", b"\\x{62}", b"\\x{3042}", b"\\xe3\\x81\\x82", b"\\xff",
            b"\\x{d800}", b"(?:)", b"(?:a)", b"(?:bc)", b"(?:a.)", b"(?:.a)", b"(?:ab*)", b"(?:a|b)",
            b"()", b"(a)", b"(?i)", b"(?i:s)", b"(?-i:s)", b"(?x)", b"(?>a)", b"(?=a)", b"(?~a)",
            b"(?~)", b"(?~|a|b)", b"(?(?=a)b|c)", b"(?(?=a)b)", b"*", b"?", b"+?", b"*+", b"{1}",
            b"{2}", b"{0}", b"{,1}", b"|", b".", b"[s]", b"\\R",
        ];
        let n = if cfg!(miri) { 5 } else { PARTS.len() };
        let part = |i: usize| PARTS[i % n * PARTS.len() / n];
        let (mut with, mut without) = (0, 0);
        for i in 0..n * n * n {
            let parts = [part(i), part(i / n), part(i / n / n)].concat();
            for (before, after) in [("", ""), ("(", ")*x"), ("(?(?=q)", "|y)")] {
                let p = [before.as_bytes(), &parts, after.as_bytes()].concat();
                for option in [0, ONIG_OPTION_IGNORECASE, ONIG_OPTION_EXTEND] {
                    for enc in [Encoding::Utf8, Encoding::Ascii] {
                        let Some((may_reduce, is_reduced)) = joins(&p, option, enc) else {
                            continue;
                        };
                        assert!(may_reduce || is_reduced, "{:?}", p.escape_ascii());
                        *if is_reduced { &mut without } else { &mut with } += 1;
                    }
                }
            }
        }
        assert!(with > 0 && without > 0);
    }

    #[test]
    fn a_failed_compilation_leaves_nothing_for_the_next() {
        let mut reg = onig_reg_init(0, 0, Encoding::Utf8, &ONIG_SYNTAX_PERL_NG).unwrap();
        assert!(onig_compile(&mut reg, b"(*COUNT[t])(", 0).is_err());
        assert!(onig_compile(&mut reg, b"(*COUNT[t])", 0).is_ok());
    }

    #[test]
    fn push_lazy_does_not_waste_seconds_when_not_needed() {
        // `[a-z]*?1`: body cannot take `'1'`, so second-byte set is unnecessary and
        // `Program::seconds` stays empty.
        let re = onig_new(b"[a-z]*?12", 0, Encoding::Utf8, &ONIG_SYNTAX_PERL_NG, 0).unwrap();
        assert!(re.seconds.is_empty(), "seconds: {:?}", re.seconds);
        // `.*?ab`: body CAN take `'a'`, so second-byte set IS needed.
        let re2 = onig_new(b".*?ab", 0, Encoding::Utf8, &ONIG_SYNTAX_PERL_NG, 0).unwrap();
        assert_eq!(re2.seconds.len(), 1);
    }

    #[test]
    fn alt_branches_inline_and_heap_both_verify() {
        // 5 branches -> Inline
        let re_small = onig_new(b"a|b|c|d|e", 0, Encoding::Utf8, &ONIG_SYNTAX_PERL_NG, 0).unwrap();
        assert!(matches!(
            re_small.ops.first(),
            Some(Op::PushTable { table, .. }) if matches!(table.branches, AltBranches::Inline { len: 5, .. })
        ));
        // 15 branches -> Heap
        let re_big = onig_new(
            b"a|b|c|d|e|f|g|h|i|j|k|l|m|n|o",
            0,
            Encoding::Utf8,
            &ONIG_SYNTAX_PERL_NG,
            0,
        )
        .unwrap();
        assert!(matches!(
            re_big.ops.first(),
            Some(Op::PushTable { table, .. }) if matches!(table.branches, AltBranches::Heap(_)) && table.branches.len() == 15
        ));
    }
}
