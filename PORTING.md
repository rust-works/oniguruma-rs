# Porting rules

The goal is the behaviour of `reference/` (Oniguruma `d2f1a14ced` plus `reference/patches/`), in Rust that is safe but for the matcher's loop.
Answers, refusals, error messages and the order errors are found in must be the C library's.
Translate; do not redesign. Keep quirks and upstream bugs, and keep function names so the two can be read side by side.

## Scope

- Encodings: UTF-8 and ASCII. Syntaxes: Perl_NG (and whatever it needs to be built from).
- API: what `succinctly`'s adapter calls (`src/jq/onig_ffi.rs` in `rust-works/succinctly`): compile with options and syntax,
  number of captures, names in the C library's iteration order, forward search with a region, start and match parameter,
  match-stack and retry limits, parse-depth limit, error messages as bytes (which may cut a UTF-8 character).
- Capture history, callouts, gimmicks and the like: port whatever Perl_NG patterns can reach, so their errors match. Leave out API surface nobody calls.

## Code

- `no_std` with `alloc`. No dependencies. `#![deny(unsafe_code)]`, with three exceptions. Two are in `exec::vm::run`: the matcher reads its
  program, stack and captures without bounds checks (the argument is on the function;
  `Program::verify` is what it rests on, and only a program that passed it becomes a `Regex`;
  `tests/vm_ops.rs` runs under Miri, with strict provenance), and one assembler directive
  aligns it. The third is `src/simd.rs`: loads of whole blocks and calls of functions for processor features, behind a safe function
  that Miri and other targets run a byte at a time.
- Rust 1.89.
- Positions are byte offsets (`usize`), never pointers. Subjects and patterns are `&[u8]`.
- No global mutable state: what C keeps in globals becomes a parameter or a field.
- Unicode tables are generated from `reference/src` by a script in `tools/`, and the output is committed.
- Where C's algorithm is only a slower way to the same answer, it may be another one, if nothing that can be observed changes: not
  the answer, and not the backtracks counted or the stack used, which the limits make visible. The function says so. So far:
  `find_exact` and the `is_literal` shortcut in `src/exec/search.rs`, the ASCII case of `WordBoundary`, and the runs of
  `src/exec/rounds.rs`, where one entry of the stack stands for many of C.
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

- Commit straight to `main` and push after each piece that compiles. CI (`.github/workflows/ci.yml`) then runs the tests on
  x86_64 and aarch64, clippy, rustfmt, the MSRV, a `no_std` target, Miri and the comparisons below with fixed seeds;
  once a week it runs the comparisons with a new seed.
- The public API is what `src/lib.rs` documents. The other modules are `#[doc(hidden)]`: public for the tools, and free to change.
- No AI attribution in commit messages.
- Keep files under about 3,000 lines.

## Comparing with the C

On Linux, with gcc:

- `tools/parse_diff.py`: the parse tree or the error; with `--compile`, the byte code and the search hints.
- `tools/search_diff.py`: the result and spans from every start; with `--shared`, one match parameter for all the cases.
- `tools/scan_diff.py` and `tools/stack_diff.py`: the same for what looks at many bytes at a time, and for stack limits around the
  sizes at which the stack grows. Run them after a change to `src/simd.rs`, to a loop or to what is pushed.
- `tools/option_diff.py`: the same with every option, given to the compilation, to the search and to both.
- `tools/nested_diff.py`: the same for all small patterns of a loop in a group in a loop; `--count` takes some of them.
- `tools/{ways,state,count,known,many,run,rounds,behind,edge}_diff.py`: the same, each aimed at one thing that a faster matcher can get
  wrong; the first lines of each say what. `tools/loops_diff.sh` runs them all. A new way through the matcher wants a generator that
  is seen to fail when the way is broken.
- `cargo +nightly fuzz run diff`: port and C in one process, on inputs that coverage of the port guides (`fuzz/src/lib.rs` has
  how bytes become patterns). `cargo +nightly fuzz run search` is the port alone under AddressSanitizer.
- `tools/bench.py`: the speed of both. A change to `src/exec/vm.rs` wants a run before and after.

What any of them finds becomes a test in `tests/`.

## Stack

Parsing and compiling recurse with the nesting of the pattern. `tests/stack_depth.rs` holds that a parse depth limit of 1024 fits a
2 MiB thread in debug builds too, where every temporary has its own place in the frame: keep what does not recurse
in functions of its own (`#[inline(never)]`), out of the frames of those that do.
