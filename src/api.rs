//! The interface a Rust caller wants: a compiled [`Regex`] that any number of threads can search,
//! and a [`Scratch`] per searching thread. UTF-8 and Perl_NG, as jq compiles; the parts under
//! [`crate::compile`] and [`crate::exec`] take other encodings.

use alloc::vec::Vec;
use core::fmt;

use crate::compile;
use crate::enc::Encoding;
use crate::error::onig_error_code_to_str;
use crate::exec::{onig_name_to_backref_number, onig_search_with_param, MatchParam, Region};
use crate::syntax::ONIG_SYNTAX_PERL_NG;
use crate::types::*;

/// The version of the C library this is a port of, as `onig_version` reports it.
pub const ONIGURUMA_VERSION: &str = "6.9.8";

/// The span of a group as byte offsets into the subject; `None` for one that took no part.
pub type Span = Option<(usize, usize)>;

/// An Oniguruma error: its code and the message `onig_error_code_to_str` writes, as bytes. A
/// message that quotes a name can cut it inside a multibyte character.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: i32,
    pub message: Vec<u8>,
}

impl Error {
    fn from_code(code: i32) -> Self {
        Self {
            code,
            message: onig_error_code_to_str(code, None),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for chunk in self.message.utf8_chunks() {
            f.write_str(chunk.valid())?;
            if !chunk.invalid().is_empty() {
                f.write_str("\u{fffd}")?;
            }
        }
        Ok(())
    }
}

impl core::error::Error for Error {}

/// A compiled pattern. Searching does not change it, so it is `Send` and `Sync`.
#[derive(Debug, Clone)]
pub struct Regex {
    re: compile::Regex,
}

impl Regex {
    /// `onig_new` with `ONIG_OPTION_*` bits and the C library's default parse depth limit.
    pub fn new(pattern: &[u8], options: OnigOptionType) -> Result<Self, Error> {
        Self::with_parse_depth_limit(pattern, options, DEFAULT_PARSE_DEPTH_LIMIT)
    }

    /// [`new`](Self::new) with `onig_set_parse_depth_limit`; 0 is the default.
    pub fn with_parse_depth_limit(
        pattern: &[u8],
        options: OnigOptionType,
        parse_depth_limit: u32,
    ) -> Result<Self, Error> {
        compile::onig_new(
            pattern,
            options,
            Encoding::Utf8,
            &ONIG_SYNTAX_PERL_NG,
            parse_depth_limit,
        )
        .map(|re| Self { re })
        .map_err(|e| Error {
            code: e.code,
            message: e.message(),
        })
    }

    /// The number of capture groups, not counting the whole match.
    pub fn captures_len(&self) -> usize {
        self.re.num_mem.max(0) as usize
    }

    /// Each group name with the numbers of its groups, in `onig_foreach_name`'s order.
    pub fn names(&self) -> impl Iterator<Item = (&[u8], &[i32])> {
        self.re
            .names()
            .map(|e| (e.name.as_slice(), e.back_refs.as_slice()))
    }

    /// The group `name` stands for after the match `scratch` holds, as a back reference reads it
    /// (`onig_name_to_backref_number`).
    pub fn name_to_backref_number(
        &self,
        name: &[u8],
        scratch: Option<&Scratch>,
    ) -> Result<usize, Error> {
        onig_name_to_backref_number(&self.re, name, scratch.map(|s| &s.region))
            .map(|n| n as usize)
            .map_err(Error::from_code)
    }

    /// Searches forward from byte `start`, which may be inside a character. Returns the spans of
    /// the whole match and of each group, or `None` when nothing matches.
    pub fn search(&self, subject: &[u8], start: usize) -> Result<Option<Vec<Span>>, Error> {
        let mut scratch = Scratch::new();
        if !self.search_in(&mut scratch, subject, start)? {
            return Ok(None);
        }
        Ok(Some((0..scratch.len()).map(|i| scratch.span(i)).collect()))
    }

    /// [`search`](Self::search) into `scratch`, which a loop of searches reuses: `true` when it
    /// matched, and the spans are then `scratch`'s.
    pub fn search_in(
        &self,
        scratch: &mut Scratch,
        subject: &[u8],
        start: usize,
    ) -> Result<bool, Error> {
        onig_search_with_param(
            &self.re,
            subject,
            start,
            subject.len(),
            Some(&mut scratch.region),
            ONIG_OPTION_NONE,
            &mut scratch.param,
        )
        .map(|at| at.is_some())
        .map_err(Error::from_code)
    }

    /// Whether a search from byte `start` finds a match, with no region: the C library then
    /// records no spans. `scratch` keeps those of its last [`search_in`](Self::search_in).
    pub fn matches_in(
        &self,
        scratch: &mut Scratch,
        subject: &[u8],
        start: usize,
    ) -> Result<bool, Error> {
        onig_search_with_param(
            &self.re,
            subject,
            start,
            subject.len(),
            None,
            ONIG_OPTION_NONE,
            &mut scratch.param,
        )
        .map(|at| at.is_some())
        .map_err(Error::from_code)
    }

    /// The compiled pattern, for [`onig_search_with_param`].
    pub fn compiled(&self) -> &compile::Regex {
        &self.re
    }
}

/// The region, limits and match stack of a search, kept for the next one.
#[derive(Debug, Clone, Default)]
pub struct Scratch {
    region: Region,
    param: MatchParam,
}

impl Scratch {
    pub fn new() -> Self {
        Self::default()
    }

    /// The match-stack limit of each search, in stack entries; 0, the default, is unlimited.
    pub fn set_match_stack_limit(&mut self, entries: u32) {
        self.param.match_stack_limit = entries;
    }

    /// The backtracks one match attempt may make; the default is 10,000,000. As in C, 0 allows
    /// none.
    pub fn set_retry_limit_in_match(&mut self, retries: u64) {
        self.param.retry_limit_in_match = retries;
    }

    /// The backtracks one search may make; 0, the default, is unlimited.
    pub fn set_retry_limit_in_search(&mut self, retries: u64) {
        self.param.retry_limit_in_search = retries;
    }

    /// The number of spans of the last [`Regex::search_in`]: the whole match and each group.
    pub fn len(&self) -> usize {
        self.region.num_regs()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Span `i` of the last match: entry 0 is the whole match, and a group that took no part (or
    /// a number past the last) is `None`.
    pub fn span(&self, i: usize) -> Span {
        let b = *self.region.beg.get(i)?;
        let e = *self.region.end.get(i)?;
        Some((usize::try_from(b).ok()?, usize::try_from(e).ok()?))
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Regex>();
    assert_send_sync::<Scratch>();
    assert_send_sync::<Error>();
};
