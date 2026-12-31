# Contributing to oniguruma-rs

Thank you for your interest. This project has one unusual rule that decides most questions: **the port gives the C library's answer, also where that answer looks wrong.**
A change that improves on Oniguruma does not belong here. A change that makes the port agree with it, or makes it faster without changing an answer, does.

This project has a [Code of Conduct](CODE_OF_CONDUCT.md). By taking part you are expected to uphold it.

## Setting up

```bash
git clone https://github.com/rust-works/oniguruma-rs.git
cd oniguruma-rs
cargo test
```

Rust 1.89 or newer is enough for the crate and its tests. The comparisons with the C library also need Linux, gcc and Python 3; Miri and the fuzzer need a nightly toolchain.

## Making a change

1. Read [PORTING.md](PORTING.md), which says what a change must keep, and [docs/architecture.md](docs/architecture.md).
2. Find the C code that the change is about, in `reference/src`. The Rust functions have the names of the C ones.
3. Write a test that fails without the change. The expected answer comes from the C library, not from reasoning about what it should be.
4. Run `tools/check.sh`, and the comparisons that [docs/guides/testing.md](docs/guides/testing.md) names for the files you changed.
5. Add a line to `CHANGELOG.md` under `[Unreleased]` if a user could notice the change.
6. Open a pull request.

### Changes to the matcher

`src/exec/vm.rs` reads memory without bounds checks, and `Program::verify` in `src/compile/fuse.rs` is what makes that sound.
A change to either, or to `src/simd.rs`, needs Miri, the fuzzer, and a review by someone who did not write it. Say in the pull request what the unchecked access rests on.

### Changes for speed

Say what you measured, on which processor, with the numbers before and after, and name every case that got slower. See [docs/performance.md](docs/performance.md#measuring).
A gain in a rare case is not worth a loss in an ordinary one.

## Style

`cargo fmt` and `cargo clippy --all-targets -- -D warnings` have to pass. [docs/STYLE_GUIDE.md](docs/STYLE_GUIDE.md) has the rest, with numbers that a review can cite.

Commit messages say which part changes and what it now does: `exec: a finite distance that does not fit in 32 bits`. The body says why, if that is not plain.

## Reporting a difference from the C

The best report has the pattern, the text, the options, and what jq 1.7.1 or the C library answers. There is an [issue form](https://github.com/rust-works/oniguruma-rs/issues/new/choose) for it.
For anything that could be a security problem, see [SECURITY.md](SECURITY.md).

## Licence

By contributing you agree that your contribution is licensed under the [BSD-2-Clause licence](LICENSE), as the project is.
