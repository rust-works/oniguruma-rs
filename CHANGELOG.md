# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
A change to an answer that brings it closer to the C library's is a fix, not a breaking change.

## [Unreleased]

### Changed

- **Breaking (`0.2.0`):** `Error::message` is now a method (`Error::message(&self) -> Vec<u8>`) that formats the Oniguruma error message on demand, rather than a public `Vec<u8>` field.
- Retry and match-stack limits (`Scratch::set_retry_limit_in_match`, `Scratch::set_retry_limit_in_search`, `Scratch::set_match_stack_limit`) act as safety caps rather than reproducing the C library's exact backtrack and stack-entry counts: searches may finish and return the true match or mismatch where C aborts with a limit error (ADR-0006).
- Multi-literal alternations use a SIMD prefilter (Slim Teddy on x86-64 SSSE3/AVX2 and aarch64 NEON), and x86-64 with AVX-512 VBMI accelerates character-class and UTF-8 scanning.
- Memoized backtracking (`Mode::KNOWN`) now handles `ONIG_OPTION_FIND_LONGEST`, forward choice-point DAGs, and unbounded `RepeatOne` loops, while many-group captures (`num_mem >= 8`) and backref loops stay in the fast matcher.
- Loops such as `.*x` are up to 10 times faster in text with a few malformed bytes, and `\W+` of ASCII up to 7 times in text that is not ASCII.
- A pattern whose first search in a short text was not cheap gets the faster matcher for the second one.

## [0.1.0] - 2027-01-01

The first release.

### Added

- **A pure Rust port of Oniguruma** at commit `d2f1a14ced`, the one jq 1.7.1 bundles, for UTF-8 text and patterns in the `Perl_NG` syntax. It is `no_std` with `alloc`, has no dependencies and needs Rust 1.89.
- **`Regex`**: compiling with Oniguruma's options and a parse depth limit, searching forward from any byte, the number of groups and their names.
- **`Scratch`**: the spans, limits and match stack of a search, kept for the next one, with limits on the match stack and on backtracks in an attempt or a search.
- **`Error`** with the C library's codes and messages.

### Known differences from the C library

- Running out of memory while a pattern is compiled aborts the process. See [docs/limitations.md](https://github.com/rust-works/oniguruma-rs/blob/v0.1.0/docs/limitations.md).

[Unreleased]: https://github.com/rust-works/oniguruma-rs/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/rust-works/oniguruma-rs/releases/tag/v0.1.0
