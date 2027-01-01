# Limitations

[Home](../README.md) > Limitations

The port is meant to give the C library's answers, its bugs included. This page lists where it does not, and what it leaves out.
A difference that is not listed here is a bug: please [report it](https://github.com/rust-works/oniguruma-rs/issues/new/choose).

## Differences from the C library

| What                                   | In C                                       | In the port                                      |
|----------------------------------------|--------------------------------------------|--------------------------------------------------|
| No memory while a pattern is compiled  | returns `ONIGERR_MEMORY`                   | aborts the process, as is usual in Rust          |
| Input on which the C reads past a buffer or otherwise has undefined behaviour | anything can happen | the result that the C gives if zeros follow the text, without the invalid read |
| Retry and match-stack limits           | counts C's own backtracks and stack entries | acts as a safety cap: the port may finish and return the true match or mismatch where C aborts with a limit error (see [ADR-0006](adrs/adr-0006.md)) |

A search that runs out of memory returns `ONIGERR_MEMORY`, as in C.

## What is not here

- Syntaxes other than `Perl_NG`
- Encodings other than UTF-8 in the public API
- The POSIX and GNU interfaces, `onig_match`, `onig_scan` and regex sets; the public API searches forward only
- Callouts written in Rust. The built-in ones that a pattern can name, such as `(*MAX{2})`, work
- Later versions of Oniguruma. The answers are those of commit `d2f1a14ced`, which has the tables of Unicode 15.0

## What the two have in common

These surprise people, but they are the C library's behaviour:

- **Time.** The matcher backtracks, so a search can take time exponential in the text. An attempt at one position ends with an error after 10,000,000 backtracks by default. There is no limit on a whole search unless one is set.
- **Stack.** Parsing and compiling recurse with the nesting of the pattern. The default parse depth limit of 4096 needs more than a 2 MiB thread; 1024 fits.
- **Malformed UTF-8.** The end of a span can lie past the end of the text if the text ends inside a character. Take a match with `subject.get(start..end)`.
- **The stack limit** can depend on the searches before, if they used the same `Scratch`.

The [crate documentation](https://docs.rs/oniguruma-rs/latest/oniguruma_rs/#untrusted-patterns) says what to do about the first two.
