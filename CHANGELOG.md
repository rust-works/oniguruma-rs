# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
A change to an answer that brings it closer to the C library's is a fix, not a breaking change.

## [Unreleased]

### Changed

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
