//! The matcher: `regexec.c`.
//!
//! [`onig_search_with_param`] searches a compiled [`Regex`], with what C keeps in an
//! `OnigMatchParam` (limits, callout data, and the match stack of
//! `reference/patches/0001`) in a [`MatchParam`] that is reused from search to search.
//!
//! Left out, as nothing in the API scope reaches them: regsets, `onig_scan`, the POSIX region
//! (`ONIG_OPTION_POSIX_REGION` is refused, as by a C library built without the POSIX API), capture
//! history (Perl_NG has no `(?@`), user callouts (the ones of contents have no function, so they
//! do nothing) and the global setters of the default limits, which are fields of [`MatchParam`].

mod callout;
mod one_pass;
mod search;
mod stack;
mod vm;

use alloc::vec::Vec;

pub use search::onig_search_with_param;

use crate::compile::Regex;
use crate::types::*;
use callout::CalloutData;
use stack::Stack;

/// `x.fill(v)`, without a call where there are few: there mostly are.
#[inline(always)]
fn fill<T: Copy>(x: &mut [T], v: T) {
    match x {
        [] => {}
        [a] => *a = v,
        [a, b] => (*a, *b) = (v, v),
        [a, b, c] => (*a, *b, *c) = (v, v, v),
        [a, b, c, d] => (*a, *b, *c, *d) = (v, v, v, v),
        _ => x.fill(v),
    }
}

/// `OnigRegion`: the spans of the last match. An entry that took no part is
/// `ONIG_REGION_NOTPOS`.
#[derive(Debug, Clone, Default)]
pub struct Region {
    pub beg: Vec<isize>,
    pub end: Vec<isize>,
}

impl Region {
    pub fn new() -> Self {
        Self::default()
    }

    /// `num_regs`.
    pub fn num_regs(&self) -> usize {
        self.beg.len()
    }

    /// `onig_region_resize_clear`.
    #[inline]
    pub(crate) fn resize_clear(&mut self, n: usize) {
        if self.beg.len() != n || self.end.len() != n {
            self.beg.resize(n, 0);
            self.end.resize(n, 0);
        }
        self.clear();
    }

    /// `onig_region_clear`.
    #[inline]
    pub(crate) fn clear(&mut self) {
        const NONE: isize = ONIG_REGION_NOTPOS as isize;
        fill(&mut self.beg, NONE);
        fill(&mut self.end, NONE);
    }
}

/// `OnigMatchParam`, with the buffers a match works in.
#[derive(Debug, Clone)]
pub struct MatchParam {
    /// In stack entries; 0 is unlimited.
    pub match_stack_limit: u32,
    /// Backtracks in one match attempt. As in C, 0 allows none.
    pub retry_limit_in_match: u64,
    /// Backtracks in one search; 0 is unlimited.
    pub retry_limit_in_search: u64,
    pub(crate) callout_data: Vec<CalloutData>,
    pub(crate) stack: Stack,
    /// `mem_start_stk` and `mem_end_stk`.
    pub(crate) mem: Vec<[usize; 2]>,
    /// For `one_pass`.
    pub(crate) light: one_pass::Work,
}

impl Default for MatchParam {
    fn default() -> Self {
        Self {
            match_stack_limit: DEFAULT_MATCH_STACK_LIMIT_SIZE,
            retry_limit_in_match: DEFAULT_RETRY_LIMIT_IN_MATCH,
            retry_limit_in_search: DEFAULT_RETRY_LIMIT_IN_SEARCH,
            callout_data: Vec::new(),
            stack: Stack::default(),
            mem: Vec::new(),
            light: one_pass::Work::default(),
        }
    }
}

impl MatchParam {
    pub fn new() -> Self {
        Self::default()
    }

    /// `adjust_match_param`: the callout data starts each search empty.
    pub(crate) fn adjust(&mut self, reg: &Regex) {
        if !self.callout_data.is_empty() || !reg.callouts.is_empty() {
            self.callout_data.clear();
            self.callout_data
                .resize(reg.callouts.len(), CalloutData::default());
        }
    }
}

/// `onig_name_to_backref_number`: the group a back reference to `name` means after the match in
/// `region`.
pub fn onig_name_to_backref_number(
    reg: &Regex,
    name: &[u8],
    region: Option<&Region>,
) -> Result<i32, i32> {
    let nums = reg.names.onig_name_to_group_numbers(name)?;
    match nums {
        [] => Err(ONIGERR_PARSER_BUG),
        [n] => Ok(*n),
        [.., last] => {
            if let Some(region) = region {
                for &n in nums.iter().rev() {
                    if region
                        .beg
                        .get(n as usize)
                        .is_some_and(|&b| b != ONIG_REGION_NOTPOS as isize)
                    {
                        return Ok(n);
                    }
                }
            }
            Ok(*last)
        }
    }
}
