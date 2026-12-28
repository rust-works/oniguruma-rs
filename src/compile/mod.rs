//! The compiler: `regcomp.c`.
//!
//! [`onig_new`] parses a pattern, rewrites the tree (`passes`, `tune`), derives the search hints
//! (`optimize`) and writes the byte code (`codegen`) into a [`Regex`].
//!
//! `onig_capture_tree_traverse` (regtrav.c), `onig_detect_can_be_slow_pattern` and the rest of
//! the API that nothing in scope calls are left out.

mod codegen;
mod ops;
mod optimize;
mod passes;
mod tune;

use alloc::vec::Vec;
use core::ops::Deref;

use crate::enc::Encoding;
use crate::error::{onig_error_code_to_str, OnigErrorInfo};
use crate::parse::*;
use crate::syntax::*;
use crate::types::*;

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
    fn verified(program: Program) -> Option<Regex> {
        program.verify().then_some(Regex(program))
    }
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
    /// The program is only the string `exact`, so that where the search finds it is the match.
    pub is_literal: bool,

    pub enc: Encoding,
    pub options: OnigOptionType,
    pub syntax: &'static OnigSyntaxType,
    pub case_fold_flag: OnigCaseFoldType,
    pub names: NameTable,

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
    pub dist_min: OnigLen,
    pub dist_max: OnigLen,

    /// `extp->callout_list`; callout number `n` is at `n - 1`.
    pub callouts: Vec<CalloutListEntry>,
    /// `extp->tag_table`.
    pub callout_tags: Vec<(Vec<u8>, i32)>,
}

/// What `onig_new` returns on failure: the code and the `OnigErrorInfo` it filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnigError {
    pub code: i32,
    pub info: OnigErrorInfo,
}

impl OnigError {
    /// `onig_error_code_to_str`: bytes, which may cut a UTF-8 character.
    pub fn message(&self) -> Vec<u8> {
        onig_error_code_to_str(self.code, Some(&self.info))
    }
}

/// The state of one compilation: what C keeps in `regex_t`, `ParseEnv` and the unset address
/// list.
pub(crate) struct Compiler<'a> {
    pub(crate) reg: &'a mut ParseReg,
    pub(crate) env: &'a mut ParseEnv,
    pub(crate) re: Program,
    /// `UnsetAddrList`: the index of an `OP_CALL` and the group it calls.
    pub(crate) unset_addr_list: Vec<(usize, NodeId)>,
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
    let mut reg =
        onig_reg_init(option, ONIGENC_CASE_FOLD_DEFAULT, enc, syntax).map_err(|code| {
            OnigError {
                code,
                info: OnigErrorInfo {
                    enc,
                    par: Vec::new(),
                },
            }
        })?;
    onig_compile(&mut reg, pattern, parse_depth_limit)
}

/// `onig_compile`, on a freshly initialized `reg`.
pub fn onig_compile(
    reg: &mut ParseReg,
    pattern: &[u8],
    parse_depth_limit: u32,
) -> Result<Regex, OnigError> {
    let enc = reg.enc;
    let mut env = ParseEnv::new(parse_depth_limit);
    let re = Program::empty(reg);
    let mut c = Compiler {
        reg,
        env: &mut env,
        re,
        unset_addr_list: Vec::new(),
    };

    let root = match c.parse_and_tune(pattern) {
        Ok(root) => root,
        Err(code) => {
            let info = env.error_info();
            return Err(OnigError { code, info });
        }
    };

    match c.compile(root) {
        Ok(()) => {
            let Compiler { reg, mut re, .. } = c;
            re.options = reg.options;
            re.case_fold_flag = reg.case_fold_flag;
            re.num_mem = reg.num_mem;
            re.names = core::mem::take(&mut reg.names);
            re.callouts = core::mem::take(&mut reg.callouts);
            re.callout_tags = core::mem::take(&mut reg.callout_tags);
            re.specialize();
            re.is_literal = re.only_literal();
            Regex::verified(re).ok_or_else(|| OnigError {
                code: ONIGERR_PARSER_BUG,
                info: OnigErrorInfo {
                    enc,
                    par: Vec::new(),
                },
            })
        }
        // C does not fill in the error string for these.
        Err(code) => Err(OnigError {
            code,
            info: OnigErrorInfo {
                enc,
                par: Vec::new(),
            },
        }),
    }
}

/// `onig_number_of_captures`.
pub fn onig_number_of_captures(reg: &Regex) -> i32 {
    reg.num_mem
}

/// The options with which a match is not simply the first way through the program.
pub(crate) const NOT_FIRST_MATCH: OnigOptionType =
    ONIG_OPTION_FIND_LONGEST | ONIG_OPTION_FIND_NOT_EMPTY | ONIG_OPTION_MATCH_WHOLE_STRING;

impl Program {
    /// For `is_literal`.
    fn only_literal(&self) -> bool {
        let n = match &self.ops[..] {
            [Op::Str1 { .. }, Op::End] => 1,
            [Op::Str2 { .. }, Op::End] => 2,
            [Op::Str { s, .. }, Op::End] => s.len(),
            _ => return false,
        };
        self.optimize == OptimizeType::StrFast
            && self.exact.len() == n
            && self.dist_min == 0
            && self.dist_max == 0
            && self.anchor == 0
            && self.sub_anchor == 0
            && self.options & NOT_FIRST_MATCH == 0
    }

    fn empty(reg: &ParseReg) -> Program {
        Program {
            ops: Vec::new(),
            num_mem: 0,
            is_literal: false,
            num_repeat: 0,
            num_empty_check: 0,
            num_call: 0,
            capture_history: 0,
            push_mem_start: 0,
            push_mem_end: 0,
            stack_pop_level: StackPopLevel::Free,
            repeat_range: Vec::new(),
            enc: reg.enc,
            options: reg.options,
            syntax: reg.syntax,
            case_fold_flag: reg.case_fold_flag,
            names: NameTable::default(),
            optimize: OptimizeType::None,
            threshold_len: 0,
            anchor: 0,
            anc_dist_min: 0,
            anc_dist_max: 0,
            sub_anchor: 0,
            exact: Exact::default(),
            exact_pair: (0, 0),
            map_set: BitSet::default(),
            dist_min: 0,
            dist_max: 0,
            callouts: Vec::new(),
            callout_tags: Vec::new(),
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

    /// The number of capture groups, counted from 1.
    pub fn num_mem(&self) -> i32 {
        self.num_mem
    }

    /// The ranges of the `OP_REPEAT` ids.
    pub fn repeat_range(&self) -> &[RepeatRange] {
        &self.repeat_range
    }

    /// Turns the `Push` of each simple greedy loop into the operation that goes round it
    /// without dispatching. It changes no jump and no behaviour.
    fn specialize(&mut self) {
        let takes_one = |op: &Op| {
            matches!(
                op,
                Op::Str1 { .. }
                    | Op::CClass { .. }
                    | Op::CClassNot { .. }
                    | Op::CClassMix { .. }
                    | Op::Word
            )
        };
        for i in 0..self.ops.len() {
            if let Op::PushOrJumpExact1 { addr, c } = self.ops[i] {
                if let Some([Op::Str1 { c: d }, Op::Jump { addr: -2 }, ..]) = self.ops.get(i + 1..)
                {
                    if c == *d {
                        self.ops[i] = Op::PushOrJumpLoop { addr, c };
                    }
                }
                continue;
            }
            if let Op::MemEnd { num } = self.ops[i] {
                if let Some(Op::Jump { addr }) = self.ops.get(i + 1) {
                    if let Some(addr) = addr.checked_add(1) {
                        self.ops[i] = Op::MemEndJump { num, addr };
                    }
                }
                continue;
            }
            let Op::Push { addr } = self.ops[i] else {
                continue;
            };
            if !self.ops.get(i + 1).is_some_and(takes_one) {
                continue;
            }
            match self.ops.get(i + 2..) {
                Some([Op::Jump { addr: -2 }, ..]) => self.ops[i] = Op::PushLoop { addr },
                Some([Op::Pop, Op::Jump { addr: -3 }, ..]) => {
                    self.ops[i] = Op::PushPopLoop { addr };
                }
                _ => {}
            }
        }
    }

    /// What the matcher's unchecked accesses rest on: every operation it can go to from
    /// another is one of `ops` (the next one, the last being `End`; the one after that where
    /// an empty loop skips; the targets of jumps, calls and repeats), and every group number
    /// it indexes the captures with is at most `num_mem`.
    ///
    /// The numbers of repeats and callouts are checked too, though the matcher indexes with
    /// those as usual.
    fn verify(&self) -> bool {
        let len = self.ops.len();
        let inside = |i: usize, addr: i32| i.wrapping_add_signed(addr as isize) < len;
        let groups = self.num_mem;
        let group = |n: i32| 0 <= n && n <= groups;
        let repeat = |id: i32| usize::try_from(id).is_ok_and(|id| id < self.repeat_range.len());
        let callout = |num: i32| num >= 1 && num as usize <= self.callouts.len();
        groups >= 0
            && matches!(self.ops.last(), Some(Op::End))
            && self.repeat_range.iter().all(|r| r.pcode < len)
            && self.ops.iter().enumerate().all(|(i, op)| match *op {
                // and the operation that the loop reads is there
                Op::PushLoop { addr } | Op::PushPopLoop { addr } => inside(i, addr) && i + 1 < len,
                Op::Jump { addr }
                | Op::Push { addr }
                | Op::PushSuper { addr }
                | Op::PushOrJumpExact1 { addr, .. }
                | Op::PushOrJumpLoop { addr, .. }
                | Op::PushIfPeekNext { addr, .. }
                | Op::StepBackStart { addr, .. } => inside(i, addr),
                Op::Repeat { id, addr } | Op::RepeatNg { id, addr } => {
                    inside(i, addr) && repeat(id)
                }
                Op::RepeatInc { id } | Op::RepeatIncNg { id } => repeat(id),
                Op::CalloutName { num, .. } => callout(num),
                Op::Call { addr } => addr < len,
                Op::EmptyCheckEnd { .. }
                | Op::EmptyCheckEndMemst { .. }
                | Op::EmptyCheckEndMemstPush { .. } => i + 2 < len,
                Op::MemEndJump { num, addr } => group(num) && inside(i, addr),
                Op::MemStart { num }
                | Op::MemStartPush { num }
                | Op::MemEnd { num }
                | Op::MemEndPush { num }
                | Op::MemEndRec { num }
                | Op::MemEndPushRec { num } => group(num),
                Op::Backref1 => groups >= 1,
                Op::Backref2 => groups >= 2,
                Op::BackrefN { n } | Op::BackrefNIc { n } => group(n),
                Op::BackrefMulti { ref ns }
                | Op::BackrefMultiIc { ref ns }
                | Op::BackrefCheck { ref ns } => ns.iter().all(|&n| group(n)),
                _ => true,
            })
    }

    /// `onig_number_of_captures`.
    pub fn number_of_captures(&self) -> i32 {
        self.num_mem
    }

    /// The named groups and their numbers, in `onig_foreach_name`'s order.
    pub fn names(&self) -> impl Iterator<Item = &NameEntry> {
        self.names.iter()
    }
}

impl Compiler<'_> {
    /// `parse_and_tune`.
    fn parse_and_tune(&mut self, pattern: &[u8]) -> Result<NodeId, i32> {
        let mut root = onig_parse_tree(pattern, self.reg, self.env)?;

        if self.env.flags & PE_FLAG_HAS_WHOLE_OPTIONS != 0 {
            self.check_whole_options_position(root)?;
        }

        self.reduce_string_list(root)?;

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

        self.check_backrefs(root)?;

        if self.env.num_call > 0 {
            self.tune_call(root, 0)?;
            self.tune_call2(root);
            self.recursive_call_check_trav(root, 0);
            self.infinite_recursive_call_check_trav(root)?;
            self.tune_called_state(root, 0);
        }

        self.re.num_call = self.env.num_call;

        self.tune_tree(root, 0)?;

        if self.env.backref_num != 0 {
            self.set_parent_node_trav(root, None);
            self.set_empty_repeat_node_trav(root, None);
            self.set_empty_status_check_trav(root);
        }

        Ok(root)
    }

    /// The rest of `onig_compile`.
    fn compile(&mut self, root: NodeId) -> Result<(), i32> {
        self.re.capture_history = self.env.cap_history;
        self.re.push_mem_start = self.env.backtrack_mem | self.env.cap_history;

        let kept = self.env.backrefed_mem | self.env.cap_history;
        self.re.push_mem_end = if !self.reg.callouts.is_empty() {
            self.re.push_mem_start
        } else if self.re.push_mem_start & 1 != 0 {
            // MEM_STATUS_IS_ALL_ON
            kept
        } else {
            self.re.push_mem_start & kept
        };

        self.set_optimize_info_from_tree(root)?;

        self.re.ops.reserve(16);
        self.compile_tree(root)?;
        if self.env.keep_num > 0 {
            self.add_op(Op::UpdateVar {
                kind: UPDATE_VAR_KEEP_FROM_STACK_LAST,
                id: 0,
                clear: false,
            });
        }
        self.add_op(Op::End);

        if self.env.num_call > 0 {
            self.fix_unset_addr_list()?;
        }

        self.re.stack_pop_level = if self.re.push_mem_end != 0
            || !self.reg.callouts.is_empty()
            || self.env.num_call > 0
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
    use super::*;

    /// `verify` on `ops` followed by `End`, with two groups and one repeat.
    fn accepts(ops: &[Op]) -> bool {
        let reg = onig_reg_init(0, 0, Encoding::Utf8, &ONIG_SYNTAX_PERL_NG).unwrap();
        let mut p = Program::empty(&reg);
        p.ops = ops.to_vec();
        p.ops.push(Op::End);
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
                Op::PushLoop { addr },
                Op::PushPopLoop { addr },
                Op::PushOrJumpExact1 { addr, c: 0 },
                Op::PushOrJumpLoop { addr, c: 0 },
                Op::MemEndJump { num: 0, addr },
                Op::PushIfPeekNext { addr, c: 0 },
                Op::Repeat { id: 0, addr },
                Op::RepeatNg { id: 0, addr },
                Op::StepBackStart {
                    initial: 0,
                    remaining: 0,
                    addr,
                },
            ] {
                assert!(!accepts(core::slice::from_ref(&op)), "{op:?}");
            }
        }
        for addr in [2, usize::MAX] {
            assert!(!accepts(&[Op::Call { addr }]));
        }
        // skips the operation after it
        assert!(!accepts(&[Op::EmptyCheckEnd { mem: 0 }]));
        assert!(accepts(&[Op::EmptyCheckEnd { mem: 0 }, Op::Fail]));
        for num in [-1, 3] {
            assert!(!accepts(&[Op::MemStart { num }]));
            assert!(!accepts(&[Op::MemEndJump { num, addr: 1 }]));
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
    }

    #[test]
    fn verify_wants_an_end() {
        let reg = onig_reg_init(0, 0, Encoding::Utf8, &ONIG_SYNTAX_PERL_NG).unwrap();
        let mut p = Program::empty(&reg);
        assert!(!p.verify());
        p.ops.push(Op::Fail);
        assert!(!p.verify());
    }

    #[test]
    fn a_failed_compilation_leaves_nothing_for_the_next() {
        let mut reg = onig_reg_init(0, 0, Encoding::Utf8, &ONIG_SYNTAX_PERL_NG).unwrap();
        assert!(onig_compile(&mut reg, b"(*COUNT[t])(", 0).is_err());
        assert!(onig_compile(&mut reg, b"(*COUNT[t])", 0).is_ok());
    }
}
