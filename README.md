# oniguruma-rs

[![CI](https://github.com/rust-works/oniguruma-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/rust-works/oniguruma-rs/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/oniguruma-rs.svg)](https://crates.io/crates/oniguruma-rs)
[![docs.rs](https://docs.rs/oniguruma-rs/badge.svg)](https://docs.rs/oniguruma-rs)

A pure Rust port of the [Oniguruma](https://github.com/kkos/oniguruma) regex engine at commit `d2f1a14ced`, the one jq 1.7.1 bundles.
It is for programs that need the answers of that engine without building or linking C.

- Matches, captures, refusals and error messages are meant to be the C library's, its quirks included. Retry and match-stack limits act as safety caps ([ADR-0006](docs/adrs/adr-0006.md)): where C aborts with a limit error, the port may finish and return the true match or mismatch.
- Patterns are in the `Perl_NG` syntax and text is UTF-8, as in jq. The library's other syntaxes, encodings and APIs are not here.
- `no_std` (with `alloc`), no dependencies. Rust 1.89 or newer.

If you do not need Oniguruma's behaviour, the [`regex`](https://crates.io/crates/regex) crate is a better choice: it searches in linear time.
This is a backtracking engine; read [Untrusted patterns](https://docs.rs/oniguruma-rs/latest/oniguruma_rs/#untrusted-patterns) before you give it patterns or text from strangers.

## Use

```toml
[dependencies]
oniguruma-rs = "0.1"
```

```rust
use oniguruma_rs::options::{ONIG_OPTION_CAPTURE_GROUP, ONIG_OPTION_IGNORECASE};
use oniguruma_rs::{Error, Regex};

fn main() -> Result<(), Error> {
    let re = Regex::new(
        br"(?<year>\d{4})-(?<month>\d\d)|today",
        ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_IGNORECASE,
    )?;
    let spans = re.search(b"since 2023-07", 0)?.expect("a match");
    assert_eq!(spans, [Some((6, 13)), Some((6, 10)), Some((11, 13))]);
    Ok(())
}
```

The [API documentation](https://docs.rs/oniguruma-rs) shows how to reuse a `Scratch` in a loop of searches and how to set limits.

## Speed

On average the port takes 0.36 (Ryzen 9 7950X) and 0.41 (Apple M4 Pro) of the C library's time for a search, and about 0.75 for compiling a pattern.
It is not faster in every case: a new pattern that is used for only a few short searches can take longer than in C.
[docs/performance.md](docs/performance.md) has the figures, what is still slower, and how to measure.

## How it is checked

- The port and the C are run side by side on generated patterns and subjects, and have to agree on every byte code operation, error, message and span: in CI by the scripts in `tools/`, and by a fuzzer (`fuzz/`) that calls both in one process.
- `cargo test` compares the port with 8,000 of the C library's answers, so that needs no C compiler.
- [docs/limitations.md](docs/limitations.md) lists where the port is known to differ.

There is `unsafe` code in two places, and the compiler refuses it everywhere else:

- The matcher reads its program, stack and captures without bounds checks. It relies on a check of the program that every compilation ends with, and runs under Miri in CI.
- The searches for where a match can start read a block of bytes at a time, with the vector instructions of x86-64 and AArch64.

The fuzzer runs both under AddressSanitizer.

## Documentation

- [Architecture](docs/architecture.md): how a pattern becomes a match, and why the unchecked code is sound
- [Limitations](docs/limitations.md) and [performance](docs/performance.md)
- [Decision records](docs/adrs/README.md)
- [Contributing](CONTRIBUTING.md), [porting rules](PORTING.md), [style guide](docs/STYLE_GUIDE.md), [security policy](SECURITY.md), [changelog](CHANGELOG.md)

`reference/` holds the C sources, with one local patch; they are not part of the crate.

## Licence

BSD-2-Clause, as Oniguruma is, with its copyright notice: see [LICENSE](LICENSE).

The tables in `src/enc/tables` are derived from the Unicode Character Database, which is under the
Unicode License v3: see [LICENSE-UNICODE](LICENSE-UNICODE).
