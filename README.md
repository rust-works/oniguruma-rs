# oniguruma-rs

A pure Rust port of the [Oniguruma](https://github.com/kkos/oniguruma) regex engine at commit `d2f1a14ced`, the one jq 1.7.1 bundles.
It is for programs that need the answers of that engine without building or linking C.

- Matches, captures, refusals, error messages and the backtracking limits are meant to be the C library's, its quirks included.
- Patterns are in the `Perl_NG` syntax and text is UTF-8, as in jq. The library's other syntaxes, encodings and APIs are not here.
- `no_std` (with `alloc`), no dependencies. Rust 1.89 or newer.

```toml
[dependencies]
oniguruma-rs = "0.1"
```

```rust
use oniguruma_rs::options::{ONIG_OPTION_CAPTURE_GROUP, ONIG_OPTION_IGNORECASE};
use oniguruma_rs::Regex;

let re = Regex::new(
    br"(?<year>\d{4})-(?<month>\d\d)|today",
    ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_IGNORECASE,
)?;
let spans = re.search(b"since 2023-07", 0)?.expect("a match");
assert_eq!(spans, [Some((6, 13)), Some((6, 10)), Some((11, 13))]);
```

If you do not need Oniguruma's behaviour, the [`regex`](https://crates.io/crates/regex) crate is a better choice: it searches in linear time.
This is a backtracking engine; read [Untrusted patterns](https://docs.rs/oniguruma-rs/latest/oniguruma_rs/#untrusted-patterns) before you give it patterns or text from strangers.

## How it is checked

The port and the C are run side by side on generated patterns and subjects, and have to agree on every byte code operation, error, message and span:
in CI by the scripts in `tools/`, and by a fuzzer (`fuzz/`) that calls both in one process.

There is `unsafe` code in two places, and the compiler refuses it everywhere else:

- The matcher reads its program, stack and captures without bounds checks. It relies on a check of the program that every compilation ends with, and runs under Miri in CI.
- The searches for where a match can start read a block of bytes at a time, with the vector instructions of x86-64 and AArch64.

The fuzzer runs both under AddressSanitizer.

## Development

[PORTING.md](PORTING.md) has the rules of the port. `reference/` holds the C sources, with one local patch; they are not part of the crate.

## Licence

BSD-2-Clause, as Oniguruma is, with its copyright notice: see [LICENSE](LICENSE).

The tables in `src/enc/tables` are derived from the Unicode Character Database, which is under the
Unicode License v3: see [LICENSE-UNICODE](LICENSE-UNICODE).
