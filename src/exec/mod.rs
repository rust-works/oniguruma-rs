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

pub(crate) use search::onig_search_inline;
pub use search::onig_search_with_param;

use crate::compile::Regex;
use crate::types::*;
use callout::CalloutData;
use stack::Stack;

/// `x.fill(v)`, without a call where there are few: there mostly are.
#[inline(always)]
pub(crate) fn fill<T: Copy>(x: &mut [T], v: T) {
    match x {
        [] => {}
        [a] => *a = v,
        [a, b] => (*a, *b) = (v, v),
        [a, b, c] => (*a, *b, *c) = (v, v, v),
        [a, b, c, d] => (*a, *b, *c, *d) = (v, v, v, v),
        _ => fill_more(x, v),
    }
}

/// `fill` where there are more, out of the way of the others.
#[inline(never)]
fn fill_more<T: Copy>(x: &mut [T], v: T) {
    match x.len() {
        4..=8 => fill_ends::<T, 4>(x, v),
        9..=16 => fill_ends::<T, 8>(x, v),
        // which is a call that takes some time to begin
        _ => x.fill(v),
    }
}

/// The first `N` and the last `N`, which are all where there are no more than twice as many.
#[inline(always)]
fn fill_ends<T: Copy, const N: usize>(x: &mut [T], v: T) {
    if let Some(a) = x.first_chunk_mut::<N>() {
        *a = [v; N];
    }
    if let Some(b) = x.last_chunk_mut::<N>() {
        *b = [v; N];
    }
}

/// Makes `list` as long as `n` if it is shorter. False if there is no memory for that, and then it is as
/// it was.
#[cold]
#[inline(never)]
fn lengthen<T: Clone + Default>(list: &mut Vec<T>, n: usize) -> bool {
    let more = n.saturating_sub(list.len());
    if list.try_reserve(more).is_err() {
        return false;
    }
    if more != 0 {
        list.resize(n, T::default());
    }
    true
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
    ///
    /// Without memory C leaves `num_regs` entries that are not there, or are those of before. Here
    /// there are none then.
    #[inline]
    pub(crate) fn resize_clear(&mut self, n: usize) -> Result<(), i32> {
        self.ensure_len(n)?;
        self.clear();
        Ok(())
    }

    /// Ensures `beg` and `end` have length `n` without clearing entries (used when `one_pass` with
    /// `all_groups_set()` will overwrite every slot on match or clear on every other exit).
    #[inline]
    pub(crate) fn ensure_len(&mut self, n: usize) -> Result<(), i32> {
        if self.beg.len() != n || self.end.len() != n {
            self.resize(n)?;
        }
        Ok(())
    }

    fn resize(&mut self, n: usize) -> Result<(), i32> {
        self.beg.clear();
        self.end.clear();
        if lengthen(&mut self.beg, n) && lengthen(&mut self.end, n) {
            return Ok(());
        }
        self.beg.clear();
        Err(ONIGERR_MEMORY)
    }

    /// `onig_region_clear`.
    #[inline]
    pub(crate) fn clear(&mut self) {
        const NONE: isize = ONIG_REGION_NOTPOS as isize;
        fill(&mut self.beg, NONE);
        fill(&mut self.end, NONE);
    }
}

/// Mutable view into a region's `beg` and `end` span slices, allowing [`Scratch`](crate::Scratch)
/// to store small capture span arrays inline without heap allocation while [`Region`] keeps its
/// `Vec<isize>` fields unchanged.
pub(crate) struct RegionRef<'a> {
    pub(crate) beg: &'a mut [isize],
    pub(crate) end: &'a mut [isize],
}

impl<'a> RegionRef<'a> {
    #[inline(always)]
    pub(crate) fn from_region(r: &'a mut Region) -> Self {
        Self {
            beg: &mut r.beg,
            end: &mut r.end,
        }
    }

    #[inline(always)]
    pub(crate) fn reborrow(&mut self) -> RegionRef<'_> {
        RegionRef {
            beg: &mut *self.beg,
            end: &mut *self.end,
        }
    }

    #[inline]
    pub(crate) fn clear(&mut self) {
        const NONE: isize = ONIG_REGION_NOTPOS as isize;
        fill(self.beg, NONE);
        fill(self.end, NONE);
    }
}

/// Inline group-capture buffer capacity in [`MatchParam`] (whole match + up to 7 groups).
pub(crate) const INLINE_MEM: usize = 8;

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
    /// Inline `mem_start_stk` and `mem_end_stk` for patterns with fewer than `INLINE_MEM` entries.
    pub(crate) inline_mem: [[usize; 2]; INLINE_MEM],
    /// Heap `mem_start_stk` and `mem_end_stk` when `num_mem + 1 > INLINE_MEM`.
    pub(crate) mem: Vec<[usize; 2]>,
    /// For `one_pass`.
    pub(crate) light: one_pass::Work,
    /// For `search`: whether to try first where a search starts.
    pub(crate) guess: Guess,
}

/// What is likely to be of use in a search, from the searches before: to try first where it starts,
/// and the light matcher. The answers do not depend on it, only how soon they are found.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Guess {
    /// How often in a row it was not there; above `MOST` also the searches it was not tried in.
    wrong: u8,
    /// For each search that the light matcher has left where it started `LEFT`, less one for each
    /// search since. From `MANY` on also how many of the next searches are not for it,
    left: u8,
    /// of the `Regex` of this address.
    of: usize,
}

impl Guess {
    /// After so many it is not tried,
    const MOST: u8 = 2;
    /// but once in about so many searches.
    const AGAIN: u8 = 32;

    #[inline(always)]
    pub(crate) fn is_good(&mut self) -> bool {
        if self.wrong < Self::MOST {
            return true;
        }
        self.wrong += 1;
        if self.wrong > Self::AGAIN {
            self.wrong = Self::MOST - 1;
        }
        false
    }

    /// Whether the light matcher is to try. It is not where it has mostly left all to the general
    /// one, which then does it all again.
    #[inline(always)]
    pub(crate) fn is_light(&mut self, reg: &Regex) -> bool {
        self.left == 0 || self.is_light_again(reg)
    }

    /// Disables the light matcher and first-byte skipping on this `MatchParam` (for tests).
    #[inline(always)]
    pub(crate) fn disable_light(&mut self) {
        self.left = u8::MAX;
    }

    /// Whether the light matcher has been explicitly disabled.
    #[inline(always)]
    pub(crate) fn is_disabled(self) -> bool {
        self.left == u8::MAX
    }

    const LEFT: u8 = 3;
    const MANY: u8 = 5;

    #[cold]
    #[inline(never)]
    fn is_light_again(&mut self, reg: &Regex) -> bool {
        if self.left == u8::MAX {
            return false;
        }
        if self.of != core::ptr::from_ref(reg).addr() {
            self.left = 0;
            return true;
        }
        self.left -= 1;
        self.left < Self::MANY
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn light_left_it(&mut self, reg: &Regex) {
        let of = core::ptr::from_ref(reg).addr();
        if self.of != of {
            (self.of, self.left) = (of, 0);
        }
        self.left += Self::LEFT;
        if self.left >= Self::MANY {
            self.left = Self::MANY + Self::AGAIN;
        }
    }

    #[inline(always)]
    pub(crate) fn was(&mut self, right: bool) {
        self.wrong = if right { 0 } else { self.wrong + 1 };
    }
}

impl Default for MatchParam {
    fn default() -> Self {
        Self {
            match_stack_limit: DEFAULT_MATCH_STACK_LIMIT_SIZE,
            retry_limit_in_match: DEFAULT_RETRY_LIMIT_IN_MATCH,
            retry_limit_in_search: DEFAULT_RETRY_LIMIT_IN_SEARCH,
            callout_data: Vec::new(),
            stack: Stack::default(),
            inline_mem: [[0; 2]; INLINE_MEM],
            mem: Vec::new(),
            light: one_pass::Work::default(),
            guess: Guess::default(),
        }
    }
}

impl MatchParam {
    pub fn new() -> Self {
        Self::default()
    }

    /// `kept_stack_n` and `kept_ptr_num`, if there is a kept stack. For the tools: the limit for
    /// the stack counts from there in the next search.
    #[doc(hidden)]
    pub fn kept(&self) -> Option<(usize, usize)> {
        self.stack.kept()
    }

    /// Forces searches on this parameter to use the general matcher (`match_at`), C's exact start
    /// search (`map_search`, bypassing Slim Teddy), and C's exact kept-stack rules, bypassing
    /// `one_pass` and first-byte skipping. For differential tests.
    #[doc(hidden)]
    pub fn force_full(&mut self) {
        self.guess.disable_light();
    }

    /// `adjust_match_param`: the callout data starts each search empty.
    pub(crate) fn adjust(&mut self, reg: &Regex) -> Result<(), i32> {
        if !self.callout_data.is_empty() || reg.extra.has_callouts() {
            let n = reg.extra.callouts.len();
            self.callout_data.clear();
            if !lengthen(&mut self.callout_data, n) {
                return Err(ONIGERR_MEMORY);
            }
        }
        Ok(())
    }
}

/// `onig_name_to_backref_number`: the group a back reference to `name` means after the match in
/// `region`.
pub fn onig_name_to_backref_number(
    reg: &Regex,
    name: &[u8],
    region: Option<&Region>,
) -> Result<i32, i32> {
    onig_name_to_backref_number_beg(reg, name, region.map(|r| r.beg.as_slice()))
}

pub(crate) fn onig_name_to_backref_number_beg(
    reg: &Regex,
    name: &[u8],
    beg: Option<&[isize]>,
) -> Result<i32, i32> {
    let nums = reg.extra.names.onig_name_to_group_numbers(name)?;
    match nums {
        [] => Err(ONIGERR_PARSER_BUG),
        [n] => Ok(*n),
        [.., last] => {
            if let Some(beg) = beg {
                for &n in nums.iter().rev() {
                    if beg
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
