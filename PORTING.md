# Porting rules

The goal is the behaviour of `reference/` (Oniguruma `d2f1a14ced` plus `reference/patches/`), in safe Rust.
Answers, refusals, error messages and the order errors are found in must be the C library's.
Translate; do not redesign. Keep quirks and upstream bugs, and keep function names so the two can be read side by side.

## Scope

- Encodings: UTF-8 and ASCII. Syntaxes: Perl_NG (and whatever it needs to be built from).
- API: what `succinctly`'s adapter calls (`src/jq/onig_ffi.rs` in `rust-works/succinctly`): compile with options and syntax,
  number of captures, names in the C library's iteration order, forward search with a region, start and match parameter,
  match-stack and retry limits, parse-depth limit, error messages as bytes (which may cut a UTF-8 character).
- Capture history, callouts, gimmicks and the like: port whatever Perl_NG patterns can reach, so their errors match. Leave out API surface nobody calls.

## Code

- `no_std` with `alloc`. No dependencies. `#![deny(unsafe_code)]`, with two exceptions, both in `exec::vm::run`: the matcher reads its
  program, stack and captures without bounds checks (the argument is on the function;
  `Regex::verify` is what it rests on; `tests/vm_ops.rs` runs under Miri), and one assembler
  directive aligns it.
- Rust 1.89.
- Positions are byte offsets (`usize`), never pointers. Subjects and patterns are `&[u8]`.
- No global mutable state: what C keeps in globals becomes a parameter or a field.
- Unicode tables are generated from `reference/src` by a script in `tools/`, and the output is committed.
- C that can read past a buffer or relies on undefined behaviour: keep the observable result, and say so in a comment.

## Modules

| Rust                       | C                                             |
|----------------------------|-----------------------------------------------|
| `src/enc/`                 | `regenc.[ch]`, `utf8.c`, `ascii.c`, `unicode.c`, `unicode_*` |
| `src/error.rs`             | `regerror.c`, the codes in `oniguruma.h`      |
| `src/syntax.rs`, `types.rs`| `regsyntax.c`, `oniguruma.h`, `regint.h`      |
| `src/parse/`               | `regparse.[ch]`                               |
| `src/compile/`             | `regcomp.c`, `regtrav.c`                      |
| `src/exec/`                | `regexec.c`                                   |

## Working

- Commit straight to `main` and push after each piece that compiles. There is no CI.
- No AI attribution in commit messages.
- Keep files under about 3,000 lines.
