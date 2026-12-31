# Security policy

## Reporting a vulnerability

Please report it privately, through **Security → Report a vulnerability** on the [repository's page](https://github.com/rust-works/oniguruma-rs/security), and not in a public issue.
Say which pattern, text, options and limits show it, and on which platform.

## What counts

- Memory unsafety of any kind: a read or write out of bounds, a data race, undefined behaviour
- A panic, an abort or an endless search that the documented limits should have prevented
- An answer that differs from the C library's where a program may rely on it to refuse something

## What is known

This is a backtracking engine, with the C library's behaviour:

- A search can take time exponential in the text. Set limits on a `Scratch` for patterns that you do not trust.
- Deeply nested patterns need stack to compile, and running out of it aborts the process. Compile such patterns with a parse depth limit and on a thread with stack to spare.
- Running out of memory while a pattern is compiled aborts the process.

[Untrusted patterns](https://docs.rs/oniguruma-rs/latest/oniguruma_rs/#untrusted-patterns) in the crate documentation has the details.

## Supported versions

Fixes go into the latest release.
Upstream Oniguruma ended in April 2025, so no advisory from there will name a fault that this port shares with it. Reports about the C code are welcome here too.
