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

use crate::enc::Encoding;
use crate::error::{onig_error_code_to_str, OnigErrorInfo};
use crate::parse::*;
use crate::syntax::*;
use crate::types::*;

pub use ops::*;

/// `regex_t` (`struct re_pattern_buffer`) with `extp`.
#[derive(Debug, Clone)]
pub struct Regex {
    /// The byte code. Private to the crate, as `num_mem` and `repeat_range` are: the matcher
    /// does not check what it takes from them, having had [`Regex::verify`] do so once.
    pub(crate) ops: Vec<Op>,
    /// Capture groups, counted from 1.
    pub(crate) num_mem: i32,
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
    pub(crate) repeat_range: Vec<RepeatRange>,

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
    pub exact: Vec<u8>,
    /// The BMH skip table, or the character map.
    pub map: [u8; CHAR_MAP_SIZE],
    pub map_offset: i32,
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
    pub(crate) re: Regex,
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
    let re = Regex::empty(reg);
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
            if !re.verify() {
                return Err(OnigError {
                    code: ONIGERR_PARSER_BUG,
                    info: OnigErrorInfo {
                        enc,
                        par: Vec::new(),
                    },
                });
            }
            Ok(re)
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

impl Regex {
    fn empty(reg: &ParseReg) -> Regex {
        Regex {
            ops: Vec::new(),
            num_mem: 0,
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
            exact: Vec::new(),
            map: [0; CHAR_MAP_SIZE],
            map_offset: 0,
            dist_min: 0,
            dist_max: 0,
            callouts: Vec::new(),
            callout_tags: Vec::new(),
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

    /// Puts the operations that the matcher has a shorter way with in place of the general
    /// ones. It changes no jump and no behaviour.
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
        for op in &mut self.ops {
            if let Op::Str { mb_len, ref s, .. } = *op {
                match **s {
                    [c] => *op = Op::Str1 { c },
                    // two bytes are one or two characters
                    [c, d] => {
                        *op = Op::Str2 {
                            c,
                            d,
                            mb_len: mb_len as u8,
                        }
                    }
                    _ => {}
                }
            }
        }
        for i in 0..self.ops.len() {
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
    fn verify(&self) -> bool {
        let len = self.ops.len();
        let inside = |i: usize, addr: i32| i.wrapping_add_signed(addr as isize) < len;
        let groups = self.num_mem;
        let group = |n: i32| 0 <= n && n <= groups;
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
                | Op::PushIfPeekNext { addr, .. }
                | Op::Repeat { addr, .. }
                | Op::RepeatNg { addr, .. }
                | Op::StepBackStart { addr, .. } => inside(i, addr),
                Op::Call { addr } => addr < len,
                Op::EmptyCheckEnd { .. }
                | Op::EmptyCheckEndMemst { .. }
                | Op::EmptyCheckEndMemstPush { .. } => i + 2 < len,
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
