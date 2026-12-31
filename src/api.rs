//! The interface a Rust caller wants: a compiled [`Regex`] that any number of threads can search,
//! and a [`Scratch`] per searching thread. UTF-8 and Perl_NG, as jq compiles.

use alloc::vec::Vec;
use core::fmt;

use crate::compile;
use crate::enc::Encoding;
use crate::error::{onig_error_code_to_format, onig_error_code_to_str};
use crate::exec::{onig_name_to_backref_number, onig_search_with_param, MatchParam, Region};
use crate::syntax::ONIG_SYNTAX_PERL_NG;
use crate::types::*;

/// The version of the C library this is a port of, as `onig_version` reports it.
pub const ONIGURUMA_VERSION: &str = "6.9.8";

/// The span of a group as byte offsets into the subject; `None` for one that took no part.
pub type Span = Option<(usize, usize)>;

/// An Oniguruma error, from compiling a pattern or from a search that ran into a limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// One of [`codes`](crate::codes), or the code of a `(*ERROR{-n})` in the pattern.
    pub code: i32,
    /// The message `onig_error_code_to_str` writes. It is bytes because a message that quotes a
    /// name can cut it inside a multibyte character; `Display` replaces what is not UTF-8. It is
    /// empty if there was no memory for it, and `Display` then writes what the code stands for. In the
    /// seven messages of the compiler that quote a name (-215 to -220 and -223), there is a `%n` in its
    /// place then.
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
        if self.message.is_empty() {
            return f.write_str(onig_error_code_to_format(self.code));
        }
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
    /// Compiles `pattern` with the [`options`](crate::options) `options`, 0 for none, as
    /// `onig_new` does, and with the C library's default parse depth limit of 4096.
    ///
    /// # Errors
    ///
    /// What the C library refuses, with its code and message.
    pub fn new(pattern: &[u8], options: OnigOptionType) -> Result<Self, Error> {
        Self::with_parse_depth_limit(pattern, options, DEFAULT_PARSE_DEPTH_LIMIT)
    }

    /// [`new`](Self::new) with the limit on nesting that is `onig_set_parse_depth_limit` in C;
    /// 0 is the default. A group takes two levels and a quantifier one. A pattern past the limit
    /// is refused with [`ONIGERR_PARSE_DEPTH_LIMIT_OVER`](crate::codes::ONIGERR_PARSE_DEPTH_LIMIT_OVER);
    /// how much stack a limit needs is told in the [crate documentation](crate#untrusted-patterns).
    ///
    /// # Errors
    ///
    /// As [`new`](Self::new).
    pub fn with_parse_depth_limit(
        pattern: &[u8],
        options: OnigOptionType,
        parse_depth_limit: u32,
    ) -> Result<Self, Error> {
        compile::onig_new_as(
            pattern,
            options,
            Encoding::Utf8,
            &ONIG_SYNTAX_PERL_NG,
            parse_depth_limit,
            |re| Self { re },
            |e| Error {
                code: e.code,
                message: e.message(),
            },
        )
    }

    /// The number of capture groups, not counting the whole match.
    pub fn captures_len(&self) -> usize {
        self.re.num_mem.max(0) as usize
    }

    /// Each group name with the numbers of its groups, in `onig_foreach_name`'s order.
    pub fn names(&self) -> impl Iterator<Item = (&[u8], &[i32])> {
        self.re.names().map(|e| (&e.name[..], &e.back_refs[..]))
    }

    /// The group `name` stands for after the match `scratch` holds, as a back reference reads it
    /// (`onig_name_to_backref_number`).
    ///
    /// # Errors
    ///
    /// [`ONIGERR_UNDEFINED_NAME_REFERENCE`](crate::codes::ONIGERR_UNDEFINED_NAME_REFERENCE) for a name
    /// that the pattern does not have.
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
    /// the whole match and of each group, or `None` when nothing matches or `start` is past the end.
    /// `\K` can move the start of the whole match, and look-behind sees what is before `start`.
    ///
    /// # Text that is not valid UTF-8
    ///
    /// The end of a span can be past the end of `subject` when `subject` ends inside a character.
    /// The C library reports the same: it takes the length of a character from its first byte.
    /// Nothing outside `subject` is read, but `&subject[start..end]` would panic. So check the
    /// text with [`str::from_utf8`](core::str::from_utf8) first, or take the match with
    /// `subject.get(start..end)`:
    ///
    /// ```
    /// use oniguruma_rs::{options::ONIG_OPTION_NONE, Regex};
    ///
    /// let subject = b"\xe3\x81"; // the first two bytes of a character of three
    /// let spans = Regex::new(br"\w", ONIG_OPTION_NONE)?.search(subject, 0)?.expect("a match");
    /// assert_eq!(spans, [Some((0, 3))]);
    /// assert_eq!(subject.get(0..3), None);
    /// # Ok::<(), oniguruma_rs::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// A limit that was reached (see [`Scratch`]), a `(*ERROR)` in the pattern, or no memory
    /// ([`ONIGERR_MEMORY`](crate::codes::ONIGERR_MEMORY)).
    pub fn search(&self, subject: &[u8], start: usize) -> Result<Option<Vec<Span>>, Error> {
        let mut scratch = Scratch::new();
        if !self.search_in(&mut scratch, subject, start)? {
            return Ok(None);
        }
        let mut spans = Vec::new();
        if spans.try_reserve_exact(scratch.len()).is_err() {
            return Err(Error::from_code(ONIGERR_MEMORY));
        }
        spans.extend((0..scratch.len()).map(|i| scratch.span(i)));
        Ok(Some(spans))
    }

    /// [`search`](Self::search) into `scratch`, which a loop of searches reuses: `true` when it
    /// matched, and the spans are then `scratch`'s.
    ///
    /// # Errors
    ///
    /// As [`search`](Self::search).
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
    ///
    /// # Errors
    ///
    /// As [`search`](Self::search).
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

    /// The compiled pattern, for the comparison tools.
    #[doc(hidden)]
    pub fn compiled(&self) -> &compile::Regex {
        &self.re
    }
}

/// The spans, limits and match stack of a search, kept for the next one. It can serve any number
/// of patterns in turn.
///
/// The match stack that a search has grown is kept, and is not limited again until it
/// has to grow further. So whether a search runs into [the stack
/// limit](Self::set_match_stack_limit) can depend on the searches before it.
#[derive(Debug, Clone, Default)]
pub struct Scratch {
    region: Region,
    param: MatchParam,
}

impl Scratch {
    /// An empty one, with the default limits.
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

    /// Whether there has been no search yet.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Span `i` of the last match: entry 0 is the whole match, and a group that took no part (or
    /// a number past the last) is `None`.
    ///
    /// The end can be past the end of the subject when that ends inside a character: see
    /// [`Regex::search`].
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
