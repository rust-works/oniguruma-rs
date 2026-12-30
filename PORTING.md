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
  the answer, and not the backtracks counted or the stack used, which the limits make visible. The function says so. "Faster than C"
  below lists them.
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
  keeps no `StackType` entries but counts how high C's stack gets and how many backtracks it makes. It gives an attempt up, and
  `match_at` makes it again, if a count could come near a limit or it meets something that it does not know. Its modes, `Mode`, are
  `NONE` (no failure can lead to a match, so there is nothing to go back to), `SOME`, `ALL` (goes back as C does, over fewer entries) and
  `KNOWN` (`ALL` after 50 returns in an attempt: what has failed at a place is remembered with what it cost, so that `(a+)+b`
  is linear; it still ends with the error of the retry limit where C does). An attempt that fails goes on with the next place
  itself (`More`) if one is likely to be near.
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

A search with a limit for all its retries (`retry_limit_in_search`) uses neither the light matcher nor the skipping. `tests/light.rs`
runs patterns both ways and compares.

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
  once a week it runs the comparisons with a new seed, and Miri with tree borrows and with 32-bit addresses. Run those
  two by hand before a push that changes the matcher.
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
- `tools/{ways,state,count,known,many,run,rounds,behind,edge,fold,call,near,wild,full,often,never,second,lazy,ends,hand,open_count,round}_diff.py`: the same, each aimed at one thing that a faster matcher can get
  wrong; the first lines of each say what. `tools/loops_diff.sh` runs them all. A new way through the matcher wants a generator that
  is seen to fail when the way is broken.
- `tools/cases_diff.py`: the cases of `tools/cases/`, which no generator makes or too seldom. Each is there for a guard whose loss
  nothing else noticed, or for a place that nothing else reached. A case that is found by hand goes there.
- `--primed` with any of those: each match parameter has the stack of a search before. A light matcher is tried in some places only then.
- `--state` with any of those: also what a search leaves in the match parameter for the next one, the size of the stack that is kept.
  A search that answers without an attempt where C makes one, or makes one where C does not, differs in nothing else.
- `PORT_TARGET=i686-unknown-linux-musl` before any of those: the port with addresses of 32 bits, against the same C. An operation is 60
  bytes there and not 64, and only what is on 32 bits shows a step that counts on the latter. CI runs the case files and some of the
  generators so.
- `cargo +nightly fuzz run diff`: port and C in one process, on inputs that coverage of the port guides (`fuzz/src/lib.rs` has
  how bytes become patterns). `cargo +nightly fuzz run search` is the port alone under AddressSanitizer.
- `tools/bench.py`: the speed of both. A change to `src/exec/vm.rs` wants a run before and after.

What any of them finds becomes a test in `tests/`.

## Memory

Nothing that a search allocates may abort: it asks with `try_reserve`, and returns `ONIGERR_MEMORY` where C needs memory for the
same (callout data, region, groups and stack). The lists of the light matcher are its own, so without memory for one it leaves the
attempt to `match_at`, which needs less. `tests/no_memory.rs` refuses each allocation of its searches in turn. Compiling aborts, where C returns
`ONIGERR_MEMORY`.

## Stack

Parsing and compiling recurse with the nesting of the pattern. `tests/stack_depth.rs` holds that a parse depth limit of 1024 fits a
2 MiB thread in debug builds too, where every temporary has its own place in the frame: keep what does not recurse
in functions of its own (`#[inline(never)]`), out of the frames of those that do.
