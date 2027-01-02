//! The interface a Rust caller wants: a compiled [`Regex`] that any number of threads can search,
//! and a [`Scratch`] per searching thread. UTF-8 and Perl_NG, as jq compiles.

use alloc::vec::Vec;
use core::fmt;
use core::num::NonZeroU8;

use crate::compile;
use crate::enc::Encoding;
use crate::error::{
    format_error_message, onig_is_error_code_needs_param, write_error_display, ERROR_PAR_INLINE_LEN,
};
use crate::exec::{
    fill, onig_name_to_backref_number_beg, onig_search_inline, onig_search_with_param, MatchParam,
    Region, RegionRef,
};
use crate::syntax::ONIG_SYNTAX_PERL_NG;
use crate::types::*;

/// The version of the C library this is a port of, as `onig_version` reports it.
pub const ONIGURUMA_VERSION: &str = "6.9.8";

/// The span of a group as byte offsets into the subject; `None` for one that took no part.
pub type Span = Option<(usize, usize)>;

/// `par_len` value indicating 27 parameter bytes followed by `...`.
const PAR_TRUNCATED: u8 = (ERROR_PAR_INLINE_LEN as u8) + 2;

/// An Oniguruma error, from compiling a pattern or from a search that ran into a limit.
#[derive(Clone, PartialEq, Eq)]
pub struct Error {
    /// One of [`codes`](crate::codes), or the code of a `(*ERROR{-n})` in the pattern.
    pub code: i32,
    /// `1..=28` is an exact parameter length (`0..=27`); `PAR_TRUNCATED` (29) means 27 bytes
    /// followed by `...`. Stored as `NonZeroU8` so `Result<bool, Error>` keeps a niche.
    par_len: NonZeroU8,
    /// Leading bytes of the quoted name for parameterized errors; zero-padded beyond the length.
    par: [u8; ERROR_PAR_INLINE_LEN],
}

impl Error {
    #[cold]
    fn from_code(code: i32) -> Self {
        Self {
            code,
            par_len: NonZeroU8::MIN,
            par: [0; ERROR_PAR_INLINE_LEN],
        }
    }

    #[cold]
    fn from_code_and_par(code: i32, raw_par: &[u8]) -> Self {
        let mut par = [0; ERROR_PAR_INLINE_LEN];
        if !onig_is_error_code_needs_param(code) || raw_par.is_empty() {
            return Self {
                code,
                par_len: NonZeroU8::MIN,
                par,
            };
        }
        let len = raw_par.len().min(ERROR_PAR_INLINE_LEN);
        par[..len].copy_from_slice(&raw_par[..len]);
        let tag = if raw_par.len() > ERROR_PAR_INLINE_LEN {
            PAR_TRUNCATED
        } else {
            (len as u8) + 1
        };
        Self {
            code,
            par_len: NonZeroU8::new(tag).unwrap_or(NonZeroU8::MIN),
            par,
        }
    }

    fn par_bytes(&self) -> &[u8] {
        let len = if self.par_len.get() == PAR_TRUNCATED {
            ERROR_PAR_INLINE_LEN
        } else {
            usize::from(self.par_len.get() - 1)
        };
        &self.par[..len]
    }

    fn is_par_truncated(&self) -> bool {
        self.par_len.get() == PAR_TRUNCATED
    }

    /// The message `onig_error_code_to_str` writes, formatted on demand. It is bytes because a
    /// message that quotes a name can cut it inside a multibyte character; `Display` replaces what
    /// is not UTF-8. It is empty if there is no memory for it.
    pub fn message(&self) -> Vec<u8> {
        format_error_message(self.code, self.par_bytes(), self.is_par_truncated())
    }
}

#[allow(clippy::missing_fields_in_debug)]
impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Error")
            .field("code", &self.code)
            .field("message", &format_args!("{self}"))
            .finish()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_error_display(self.code, self.par_bytes(), self.is_par_truncated(), f)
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
            |code, _enc, par| Error::from_code_and_par(code, par),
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
        onig_name_to_backref_number_beg(&self.re, name, scratch.map(Scratch::beg_slice))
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
        let n = self.re.num_mem as usize + 1;
        if n <= INLINE_REGS {
            if let ScratchRegion::Inline { len, beg, end } = &mut scratch.region {
                let res = scratch.param.adjust(&self.re).and_then(|()| {
                    *len = n;
                    const NONE: isize = ONIG_REGION_NOTPOS as isize;
                    if n == 1 {
                        beg[0] = NONE;
                        end[0] = NONE;
                    } else {
                        fill(&mut beg[..n], NONE);
                        fill(&mut end[..n], NONE);
                    }
                    let mut region = RegionRef {
                        beg: &mut beg[..n],
                        end: &mut end[..n],
                    };
                    onig_search_inline(&self.re, subject, start, &mut region, &mut scratch.param)
                });
                return res.map(|at| at.is_some()).map_err(Error::from_code);
            }
        }
        self.search_in_heap(scratch, subject, start)
    }

    #[cold]
    #[inline(never)]
    fn search_in_heap(
        &self,
        scratch: &mut Scratch,
        subject: &[u8],
        start: usize,
    ) -> Result<bool, Error> {
        let region = scratch.region.as_heap_mut();
        onig_search_with_param(
            &self.re,
            subject,
            start,
            subject.len(),
            Some(region),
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

/// Number of capture spans (whole match + up to 7 groups) stored inline in [`Scratch`] without
/// heap allocation. Matches `DEFER_CLEAR_MIN_GROUPS` so larger patterns spill to `Region` and use
/// deferred clearing.
const INLINE_REGS: usize = 8;

#[derive(Debug, Clone)]
enum ScratchRegion {
    Inline {
        len: usize,
        beg: [isize; INLINE_REGS],
        end: [isize; INLINE_REGS],
    },
    Heap(Region),
}

impl Default for ScratchRegion {
    fn default() -> Self {
        Self::Inline {
            len: 0,
            beg: [0; INLINE_REGS],
            end: [0; INLINE_REGS],
        }
    }
}

impl ScratchRegion {
    fn as_heap_mut(&mut self) -> &mut Region {
        if let Self::Inline { .. } = self {
            *self = Self::Heap(Region::new());
        }
        match self {
            Self::Heap(r) => r,
            Self::Inline { .. } => unreachable!(),
        }
    }

    #[inline(always)]
    fn beg_slice(&self) -> &[isize] {
        match self {
            Self::Inline { len, beg, .. } => &beg[..*len],
            Self::Heap(r) => &r.beg,
        }
    }

    #[inline(always)]
    fn num_regs(&self) -> usize {
        match self {
            Self::Inline { len, .. } => *len,
            Self::Heap(r) => r.num_regs(),
        }
    }

    #[inline(always)]
    fn span(&self, i: usize) -> Span {
        let (b, e) = match self {
            Self::Inline { len, beg, end } => {
                if i >= *len {
                    return None;
                }
                (beg[i], end[i])
            }
            Self::Heap(r) => (*r.beg.get(i)?, *r.end.get(i)?),
        };
        Some((usize::try_from(b).ok()?, usize::try_from(e).ok()?))
    }
}

/// The spans, limits and match stack of a search, kept for the next one. It can serve any number
/// of patterns in turn.
///
/// The [retry](Self::set_retry_limit_in_match) and [stack](Self::set_match_stack_limit) limits act
/// as safety caps: patterns that finish linearly or with less backtracking than C may succeed
/// where C would hit a limit, and the stack limit may be no stricter than the stack kept from a
/// previous search.
#[derive(Debug, Clone, Default)]
pub struct Scratch {
    region: ScratchRegion,
    param: MatchParam,
}

impl Scratch {
    /// An empty one, with the default limits.
    pub fn new() -> Self {
        Self::default()
    }

    fn beg_slice(&self) -> &[isize] {
        self.region.beg_slice()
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

    /// Forces searches on this `Scratch` to use the general matcher (`match_at`), bypassing
    /// `one_pass` and first-byte skipping. For differential tests.
    #[doc(hidden)]
    pub fn force_full(&mut self) {
        self.param.force_full();
    }

    /// The number of spans of the last [`Regex::search_in`]: the whole match and each group.
    #[inline(always)]
    pub fn len(&self) -> usize {
        self.region.num_regs()
    }

    /// Whether there has been no search yet.
    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Span `i` of the last match: entry 0 is the whole match, and a group that took no part (or
    /// a number past the last) is `None`.
    ///
    /// The end can be past the end of the subject when that ends inside a character: see
    /// [`Regex::search`].
    #[inline(always)]
    pub fn span(&self, i: usize) -> Span {
        self.region.span(i)
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Regex>();
    assert_send_sync::<Scratch>();
    assert_send_sync::<Error>();
    assert!(core::mem::size_of::<Error>() == 32);
    assert!(core::mem::size_of::<Result<bool, Error>>() == 32);
};
