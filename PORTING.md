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
- Where C's algorithm is only a slower way to the same answer, it may be another one, if nothing that can be observed changes:
  matches, captures, refusals and non-limit errors must match C exactly. Retry and match-stack limits act as safety caps at least
  as generous as C (see [ADR-0006](docs/adrs/adr-0006.md)). "Faster than C" below lists them.
- C that can read past a buffer or relies on undefined behaviour: keep the observable result, and say so in a comment.

## Faster than C

What is done in another way than in C, and where it is argued that nobody can tell:

- **Looking for a start** (`src/exec/search.rs`, `src/simd.rs`): strings, bytes of a set and pairs of bytes are looked for a block at
  a time. A pattern that is only a string, or an operation for one character, has no attempt made at all. Where something is needed that
  is not in the text, the search ends before anything is set up. C goes from character to character, and in malformed text the places it
  tries depend on where it began. So where C would look for its string or byte first, places are only passed over if all before them is
  ASCII.
- **Skipping attempts** (`compile::one_pass::First`): what the first two bytes of a match can be is worked out once, and attempts at other
  places are not made. C makes them, but they take a bounded number of backtracks and entries, which the limits have to have room for.
- **The light matcher** (`src/exec/one_pass.rs`, analysis in `src/compile/one_pass.rs`): most programs are run by a second matcher that
  keeps fewer entries than C's `StackType` stack and enforces retry and stack limits directly as safety caps (see
  [ADR-0006](docs/adrs/adr-0006.md)). It hands off to `match_at` only if it meets an unsupported operation or an unmemoizable pattern
  that backtracks heavily. Its modes, `Mode`, are `NONE` (no failure can lead to a match, so there is nothing to go back to), `SOME`,
  `ALL` (goes back as C does, over fewer entries, growing dynamically) and `KNOWN` (`ALL` after 64 returns in an attempt: an exact
  1-bit-per-`(op, pos)` bitset remembers failed suffix states so memoizable patterns, including tails past leading atomic groups,
  lookarounds, `\K`, and straight-line prefix backreferences, finish in linear time instead of hitting C's retry limit). An attempt
  that fails goes on with the next place itself (`More`) if one is likely to be near.
- **What the searches before were like** (`Guess` in `src/exec/mod.rs`): whether to try first where a search starts, and whether the light
  matcher is of use, is taken from what became of it in the last searches with the same `Scratch`. Only the time depends on it.
- **Near an anchor** (`lacks_exact` in `src/exec/search.rs`): what the optimization looks for is first looked for in the few bytes that the
  anchor leaves, before the anchor is applied as in C.
- **Fused operations** (`src/compile/fuse.rs`): a loop over one character is one step, a branch that the next byte rules out is not
  pushed, a lazy loop over one character passes over the places where what comes after it cannot go on, though over no more of
  them than there are backtracks left, and an alternation of many branches goes to the first that can match. A fused operation
  stays where the first of those it stands for is, the others stay behind it, and `tools/compile_dump.rs` prints them as C's.
  `Program::verify` checks each kind.
- **Runs on the stack** (`STK_ALT_RUN` in `src/exec/stack.rs`): one entry for all that a loop over one character pushes. `Now::extra` is by
  how much C's stack is higher, and it grows when C's would.
- **`ONIG_OPTION_FIND_LONGEST`** ends once a match is as long as any can be (`Program::most_bytes`).
- **ASCII first**: in classes, `\w`, `\b` and `\X`, tables are only looked at for other characters.

Searches with `retry_limit_in_search != 0` also use the light matcher and first-byte skipping, tracking accumulated backtracks across
attempts. `tests/light.rs` runs patterns against `match_at` (`Scratch::force_full`) and verifies exact parity for every non-limit
result and against unlimited `match_at` whenever the light matcher succeeds where C hits a limit.

## Working

- CI (`.github/workflows/ci.yml`) runs the tests on x86_64 and aarch64, clippy, rustfmt, the MSRV, a `no_std` target, Miri and the
  comparisons with fixed seeds; once a week it runs the comparisons with a new seed, and the slower runs of Miri. Run those by
  hand before a push that changes the matcher. [docs/guides/testing.md](docs/guides/testing.md) says how.
- [docs/architecture.md](docs/architecture.md) has the modules and what they are in the C.
- No AI attribution in commit messages.
- Keep files under about 3,000 lines.

## Memory

Nothing that a search allocates may abort: it asks with `try_reserve`, and returns `ONIGERR_MEMORY` where C needs memory for the
same (callout data, region, groups and stack). The lists of the light matcher are its own, so without memory for one it leaves the
attempt to `match_at`, which needs less. `tests/no_memory.rs` refuses each allocation of its searches in turn. Compiling aborts, where C returns
`ONIGERR_MEMORY`.

## Stack

Parsing and compiling recurse with the nesting of the pattern. `tests/stack_depth.rs` holds that a parse depth limit of 1024 fits a
2 MiB thread in debug builds too, where every temporary has its own place in the frame: keep what does not recurse
in functions of its own (`#[inline(never)]`), out of the frames of those that do.
