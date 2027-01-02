//! The parser: `regparse.c` and `regparse.h`.
//!
//! The compiler calls [`onig_reg_init`] for a [`ParseReg`] (the part of `regex_t` the parser
//! reads and writes), then [`onig_parse_tree`] with a [`ParseEnv`], which owns the [`Tree`].

mod absent;
mod build;
mod callout;
mod cclass;
mod names;
mod node;
#[allow(clippy::module_inception)]
mod parse;
mod prs_bag;
mod prs_cc;
mod token;

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::ops::{Deref, Index, IndexMut};

use crate::bytes::Groups;
use crate::enc::Encoding;
use crate::error::OnigErrorInfo;
use crate::syntax::*;
use crate::types::*;

pub use callout::{CalloutListEntry, CalloutValue, CALLOUT_TAG_LIST_FLAG_TAG_EXIST};
pub use cclass::{onig_is_code_in_cc, onig_is_code_in_cc_len};
pub use names::{NameEntry, NameTable};
pub use node::*;

pub const PE_FLAG_HAS_CALL_ZERO: u32 = 1 << 0;
pub const PE_FLAG_HAS_WHOLE_OPTIONS: u32 = 1 << 1;
pub const PE_FLAG_HAS_ABSENT_STOPPER: u32 = 1 << 2;
pub const PE_FLAG_HAS_EMPTY_REPEAT: u32 = 1 << 3;

/// `MaxCaptureNum`.
const MAX_CAPTURE_NUM: i32 = 32767;

/// The members of `regex_t` that the parser uses.
#[derive(Debug, Clone)]
pub struct ParseReg {
    pub enc: Encoding,
    pub syntax: &'static OnigSyntaxType,
    pub options: OnigOptionType,
    pub case_fold_flag: OnigCaseFoldType,
    pub num_mem: i32,
    pub extra: Extra,
}

/// What only few patterns have. Of the others it is one word, which costs less to make, to move
/// and to free.
#[derive(Debug, Clone, Default)]
pub struct Extra(Option<Box<Extras>>);

#[derive(Debug, Clone)]
pub struct Extras {
    pub names: NameTable,
    /// `extp->callout_list`; callout number `n` is at `n - 1`.
    pub callouts: Vec<CalloutListEntry>,
    /// `extp->tag_table`: tag name and callout number.
    pub callout_tags: Vec<(Vec<u8>, i32)>,
}

impl Extras {
    const fn new() -> Self {
        Self {
            names: NameTable::new(),
            callouts: Vec::new(),
            callout_tags: Vec::new(),
        }
    }
}

impl Deref for Extra {
    type Target = Extras;

    #[inline]
    fn deref(&self) -> &Extras {
        static NONE: Extras = Extras::new();
        self.0.as_deref().unwrap_or(&NONE)
    }
}

impl Extra {
    /// Each search asks for it: nothing of the empty one is read.
    #[inline]
    pub(crate) fn has_callouts(&self) -> bool {
        self.0.as_ref().is_some_and(|x| !x.callouts.is_empty())
    }

    /// To change it.
    pub(crate) fn make(&mut self) -> &mut Extras {
        self.0.get_or_insert_with(|| Box::new(Extras::new()))
    }
}

impl ParseReg {
    /// `onig_noname_group_capture_is_active`.
    pub fn onig_noname_group_capture_is_active(&self) -> bool {
        if self.options & ONIG_OPTION_DONT_CAPTURE_GROUP != 0 {
            return false;
        }
        !(self.extra.names.onig_number_of_names() > 0
            && self.syntax.is_behavior(ONIG_SYN_CAPTURE_ONLY_NAMED_GROUP)
            && self.options & ONIG_OPTION_CAPTURE_GROUP == 0)
    }
}

/// The part of `onig_reg_init` (regcomp.c) that sets up what the parser reads.
pub fn onig_reg_init(
    mut option: OnigOptionType,
    mut case_fold_flag: OnigCaseFoldType,
    enc: Encoding,
    syntax: &'static OnigSyntaxType,
) -> Result<ParseReg, i32> {
    let both = ONIG_OPTION_DONT_CAPTURE_GROUP | ONIG_OPTION_CAPTURE_GROUP;
    if option & both == both {
        return Err(ONIGERR_INVALID_COMBINATION_OF_OPTIONS);
    }

    if option & ONIG_OPTION_NEGATE_SINGLELINE != 0 {
        option |= syntax.options;
        option &= !ONIG_OPTION_SINGLELINE;
    } else {
        option |= syntax.options;
    }

    if option & ONIG_OPTION_IGNORECASE_IS_ASCII != 0 {
        case_fold_flag &=
            !(INTERNAL_ONIGENC_CASE_FOLD_MULTI_CHAR | ONIGENC_CASE_FOLD_TURKISH_AZERI);
        case_fold_flag |= ONIGENC_CASE_FOLD_ASCII_ONLY;
    }

    Ok(ParseReg {
        enc,
        syntax,
        options: option,
        case_fold_flag,
        num_mem: 0,
        extra: Extra::default(),
    })
}

/// `SCANENV_MEMENV_SIZE`: number of capture group entries kept inline before spilling to heap.
const SCANENV_MEMENV_SIZE: usize = 8;

/// `MemEnv`.
#[derive(Debug, Clone, Copy, Default)]
pub struct MemEnv {
    pub mem_node: Option<NodeId>,
    pub empty_repeat_node: Option<NodeId>,
}

/// C's `mem_env_static[8]` + `mem_env_dynamic`: zero heap allocation for up to 7 capture groups.
#[derive(Debug, Clone)]
pub struct MemEnvs {
    len: usize,
    inline: [MemEnv; SCANENV_MEMENV_SIZE],
    overflow: Vec<MemEnv>,
}

impl MemEnvs {
    const fn new() -> Self {
        Self {
            len: 0,
            inline: [MemEnv {
                mem_node: None,
                empty_repeat_node: None,
            }; SCANENV_MEMENV_SIZE],
            overflow: Vec::new(),
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn get(&self, i: usize) -> Option<&MemEnv> {
        if i >= self.len {
            None
        } else if i < SCANENV_MEMENV_SIZE {
            Some(&self.inline[i])
        } else {
            self.overflow.get(i - SCANENV_MEMENV_SIZE)
        }
    }

    #[inline]
    pub fn get_mut(&mut self, i: usize) -> Option<&mut MemEnv> {
        if i >= self.len {
            None
        } else if i < SCANENV_MEMENV_SIZE {
            Some(&mut self.inline[i])
        } else {
            self.overflow.get_mut(i - SCANENV_MEMENV_SIZE)
        }
    }

    #[inline]
    fn push(&mut self, val: MemEnv) {
        if self.len < SCANENV_MEMENV_SIZE {
            self.inline[self.len] = val;
        } else {
            if self.overflow.is_empty() {
                self.overflow.reserve(16);
            }
            self.overflow.push(val);
        }
        self.len += 1;
    }
}

impl Index<usize> for MemEnvs {
    type Output = MemEnv;

    #[inline]
    fn index(&self, i: usize) -> &MemEnv {
        self.get(i).expect("mem_env index out of bounds")
    }
}

impl IndexMut<usize> for MemEnvs {
    #[inline]
    fn index_mut(&mut self, i: usize) -> &mut MemEnv {
        self.get_mut(i).expect("mem_env index out of bounds")
    }
}

/// `ParseEnv`. It owns the tree made from the pattern.
#[derive(Debug, Clone)]
pub struct ParseEnv<'p> {
    pub options: OnigOptionType,
    pub case_fold_flag: OnigCaseFoldType,
    pub enc: Encoding,
    pub syntax: &'static OnigSyntaxType,
    pub cap_history: MemStatusType,
    /// Set by the compiler.
    pub backtrack_mem: MemStatusType,
    /// Set by the compiler.
    pub backrefed_mem: MemStatusType,
    pub pattern: &'p [u8],
    /// The range of the pattern that the error message quotes.
    pub error: Option<(usize, usize)>,
    pub num_call: i32,
    pub num_mem: i32,
    pub num_named: i32,
    /// Indexed by group number; 0 is the whole pattern. Empty until there is a group.
    pub mem_env: MemEnvs,
    pub backref_num: i32,
    pub keep_num: i32,
    pub id_num: i32,
    pub parse_depth: u32,
    /// `ParseDepthLimit`, a global in C.
    pub parse_depth_limit: u32,
    /// `PE_FLAG_*` bits.
    pub flags: u32,
    pub tree: Tree,
}

impl<'p> ParseEnv<'p> {
    /// A limit of 0 means the default, as with `onig_set_parse_depth_limit`.
    pub fn new(pattern: &'p [u8], parse_depth_limit: u32) -> Self {
        ParseEnv {
            options: ONIG_OPTION_NONE,
            case_fold_flag: ONIGENC_CASE_FOLD_DEFAULT,
            enc: Encoding::Utf8,
            syntax: &ONIG_SYNTAX_PERL_NG,
            cap_history: 0,
            backtrack_mem: 0,
            backrefed_mem: 0,
            pattern,
            error: None,
            num_call: 0,
            num_mem: 0,
            num_named: 0,
            mem_env: MemEnvs::new(),
            backref_num: 0,
            keep_num: 0,
            id_num: 0,
            parse_depth: 0,
            parse_depth_limit: if parse_depth_limit == 0 {
                DEFAULT_PARSE_DEPTH_LIMIT
            } else {
                parse_depth_limit
            },
            flags: 0,
            // Allocated lazily on first node so early parse errors do 0 node allocations.
            tree: Tree::default(),
        }
    }

    /// Borrowed error parameter slice from the pattern.
    pub fn error_par(&self) -> &'p [u8] {
        self.error
            .and_then(|(s, e)| self.pattern.get(s..e))
            .unwrap_or_default()
    }

    /// The `OnigErrorInfo` that `onig_new` fills in.
    pub fn error_info(&self) -> OnigErrorInfo {
        OnigErrorInfo {
            enc: self.enc,
            par: self.error_par().to_vec(),
        }
    }

    /// `ID_ENTRY`.
    pub(crate) fn id_entry(&mut self) -> i32 {
        let id = self.id_num;
        self.id_num += 1;
        id
    }

    fn scan_env_add_mem_entry(&mut self) -> Result<i32, i32> {
        if self.num_mem + 1 > MAX_CAPTURE_NUM {
            return Err(ONIGERR_TOO_MANY_CAPTURES);
        }
        if self.mem_env.is_empty() {
            self.mem_env.push(MemEnv::default());
        }
        self.mem_env.push(MemEnv::default());
        self.num_mem += 1;
        Ok(self.num_mem)
    }

    fn scan_env_set_mem_node(&mut self, num: i32, node: NodeId) -> Result<(), i32> {
        if self.num_mem < num {
            return Err(ONIGERR_PARSER_BUG);
        }
        if self.mem_env.is_empty() {
            self.mem_env.push(MemEnv::default());
        }
        self.mem_env[num as usize].mem_node = Some(node);
        Ok(())
    }
}

/// `OPTON_IS_ASCII_MODE_CTYPE`.
pub(crate) fn opton_is_ascii_mode_ctype(ctype: i32, options: OnigOptionType) -> bool {
    let on = |o: OnigOptionType| options & o != 0;
    ctype >= 0 && {
        let ctype = ctype as OnigCtype;
        (ctype < ONIGENC_CTYPE_ASCII && on(ONIG_OPTION_POSIX_IS_ASCII))
            || (ctype == ONIGENC_CTYPE_WORD
                && on(ONIG_OPTION_WORD_IS_ASCII | ONIG_OPTION_POSIX_IS_ASCII))
            || (ctype == ONIGENC_CTYPE_DIGIT
                && on(ONIG_OPTION_DIGIT_IS_ASCII | ONIG_OPTION_POSIX_IS_ASCII))
            || (ctype == ONIGENC_CTYPE_SPACE
                && on(ONIG_OPTION_SPACE_IS_ASCII | ONIG_OPTION_POSIX_IS_ASCII))
    }
}

/// One run of `onig_parse_tree`: the pattern, `ParseEnv` and `regex_t`.
struct Parser<'a, 'p> {
    s: &'a [u8],
    env: &'a mut ParseEnv<'p>,
    reg: &'a mut ParseReg,
}

impl Parser<'_, '_> {
    /// `onig_scan_env_set_error_string`.
    fn set_error_string(&mut self, arg: usize, arg_end: usize) {
        self.env.error = Some((arg, arg_end));
    }

    fn name_add(&mut self, name: usize, name_end: usize, backref: i32) -> Result<(), i32> {
        if name_end <= name {
            return Err(ONIGERR_EMPTY_GROUP_NAME);
        }
        let multiplex = self
            .env
            .syntax
            .is_behavior(ONIG_SYN_ALLOW_MULTIPLEX_DEFINITION_NAME);
        let e = self.reg.extra.make().names.entry(&self.s[name..name_end]);
        if !e.back_refs.is_empty() && !multiplex {
            self.set_error_string(name, name_end);
            return Err(ONIGERR_MULTIPLEX_DEFINED_NAME);
        }
        e.back_refs.push(backref);
        Ok(())
    }

    /// The groups called `s[name..name_end]`; never empty.
    fn name_to_group_numbers(&mut self, name: usize, name_end: usize) -> Result<Groups, i32> {
        let key = self.s.get(name..name_end).unwrap_or_default();
        match self.reg.extra.names.name_find(key) {
            Some(e) if !e.back_refs.is_empty() => Ok(e.back_refs.clone()),
            Some(_) => Err(ONIGERR_UNDEFINED_NAME_REFERENCE),
            None => {
                self.set_error_string(name, name_end);
                Err(ONIGERR_UNDEFINED_NAME_REFERENCE)
            }
        }
    }
}

/// `onig_parse_tree`: parses the pattern of `env`, which is a new one, into `env.tree` and
/// returns the root.
///
/// On an error, `env.error_info()` has the part of the pattern that the message quotes.
pub fn onig_parse_tree(reg: &mut ParseReg, env: &mut ParseEnv<'_>) -> Result<NodeId, i32> {
    reg.num_mem = 0;
    reg.extra = Extra::default();

    let pattern = env.pattern;
    env.options = reg.options;
    env.case_fold_flag = reg.case_fold_flag;
    env.enc = reg.enc;
    env.syntax = reg.syntax;
    let base = pattern.len().clamp(8, 64);
    env.tree.init_cap = if reg.options & ONIG_OPTION_IGNORECASE != 0 {
        (base * 2) as u8
    } else {
        base as u8
    };

    if !env.enc.is_valid_mbc_string(pattern, 0, pattern.len()) {
        return Err(ONIGERR_INVALID_WIDE_CHAR_VALUE);
    }

    let mut parser = Parser {
        s: pattern,
        env,
        reg,
    };
    let mut root = parser.prs_regexp()?;

    if parser.env.flags & PE_FLAG_HAS_CALL_ZERO != 0 {
        root = parser.make_call_zero_body(root)?;
    }

    parser.reg.num_mem = parser.env.num_mem;

    if !parser.reg.extra.callouts.is_empty() {
        parser.setup_ext_callout_list_values()?;
    }

    Ok(root)
}
