# Fuzzing

[Home](../README.md) > Fuzzing

A workspace of its own, because `cargo-fuzz` needs a nightly toolchain and dependencies that the crate does not have.

| Target   | What it runs                                       | What it finds                                                          |
|----------|----------------------------------------------------|------------------------------------------------------------------------|
| `diff`   | The port and `reference/src` in one process        | Any difference in errors, spans, groups or limits                      |
| `search` | The port alone, with assertions and overflow checks | Panics, and memory errors in the unchecked code under AddressSanitizer |

```bash
cargo install cargo-fuzz        # once
cargo +nightly fuzz run diff
cargo +nightly fuzz run search
```

`src/lib.rs` says how the bytes of the fuzzer become patterns, texts, options and limits. `diff` needs a C compiler.

A useful run takes hours, so CI does not fuzz. Run both targets before a change to the matcher is merged.
An input that takes too long is reported as a timeout, not a difference: give it to the target again with `-timeout=0`, and it ends or shows one.
A real find becomes a test in `tests/`.
