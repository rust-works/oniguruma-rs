//! A pure Rust port of [Oniguruma](https://github.com/kkos/oniguruma), at the commit that jq 1.7.1
//! bundles, for programs that need the answers of that engine without C.
//!
//! Matches, captures, refusals and error messages are meant to be those of the C library, its
//! quirks included; retry and match-stack limits act as safety caps (so the port may finish a
//! search where C stops at a limit). Patterns are in the `Perl_NG` syntax and text is UTF-8, as
//! in jq; the library's other syntaxes and encodings are not here.
//!
//! ```
//! use oniguruma_rs::options::{ONIG_OPTION_CAPTURE_GROUP, ONIG_OPTION_IGNORECASE};
//! use oniguruma_rs::Regex;
//!
//! let re = Regex::new(
//!     br"(?<year>\d{4})-(?<month>\d\d)|today",
//!     ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_IGNORECASE,
//! )?;
//! let spans = re.search(b"since 2023-07", 0)?.expect("a match");
//! assert_eq!(spans, [Some((6, 13)), Some((6, 10)), Some((11, 13))]);
//!
//! // A group that took no part in the match has no span.
//! let spans = re.search(b"Today", 0)?.expect("a match");
//! assert_eq!(spans, [Some((0, 5)), None, None]);
//! # Ok::<(), oniguruma_rs::Error>(())
//! ```
//!
//! A loop of searches should keep a [`Scratch`], which holds the match stack and the spans, and
//! the limits of a search:
//!
//! ```
//! use oniguruma_rs::{options::ONIG_OPTION_NONE, Regex, Scratch};
//!
//! let re = Regex::new(br"\w+", ONIG_OPTION_NONE)?;
//! let mut scratch = Scratch::new();
//! let (subject, mut at, mut words) = (b"one two three", 0, 0);
//! while re.search_in(&mut scratch, subject, at)? {
//!     let (_, end) = scratch.span(0).expect("the whole match");
//!     words += 1;
//!     at = end; // `\w+` is never empty; after an empty match, step over a character
//! }
//! assert_eq!(words, 3);
//! # Ok::<(), oniguruma_rs::Error>(())
//! ```
//!
//! # Untrusted patterns
//!
//! This is a backtracking engine: a search can take time exponential in the subject. By default
//! an attempt at one position gives up with an error after 10,000,000 backtracks, but there is no
//! limit on a whole search; see [`Scratch`] for both and for the limit on the match stack, which is
//! on the heap.
//!
//! The parser and compiler recurse, as C's do, on the thread's stack, and overflowing that
//! aborts the process. A parse depth limit of 1024 (see [`Regex::with_parse_depth_limit`]) fits a
//! 2 MiB thread, with or without optimization, for the shapes of nesting in `tests/stack_depth.rs`; the
//! default of 4096 is C's and wants four times that. The limit does not bound chains of
//! groups that call each other (`(?<a>\g<b>)(?<b>\g<c>)...`), which recurse once per link. Compile
//! patterns you do not trust on a thread with stack to spare, and limit their length.
//!
//! A search that runs out of memory ends with the error
//! [`ONIGERR_MEMORY`](codes::ONIGERR_MEMORY), as in C. Compiling a pattern does not: it aborts, as is
//! usual in Rust.
//!
//! # Stability
//!
//! The modules that are not documented here are the port itself. They are public only for the
//! tools that compare it with the C, and can change in any release.
#![no_std]
#![deny(unsafe_code)]
#![warn(missing_docs)]
extern crate alloc;

/// So that `cargo test` runs the example in the README.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

mod api;
mod bytes;
#[doc(hidden)]
#[allow(missing_docs)]
pub mod compile;
#[doc(hidden)]
#[allow(missing_docs)]
pub mod enc;
#[allow(missing_docs)]
#[doc(hidden)]
pub mod error;
#[doc(hidden)]
#[allow(missing_docs)]
pub mod exec;
pub mod options;
#[doc(hidden)]
#[allow(missing_docs)]
pub mod parse;
mod simd;
#[doc(hidden)]
#[allow(missing_docs)]
pub mod syntax;
#[doc(hidden)]
#[allow(missing_docs)]
pub mod types;

pub use api::{Error, Regex, Scratch, Span, ONIGURUMA_VERSION};
#[doc(inline)]
pub use error::codes;
