# Architecture

[Home](../README.md) > Architecture

```text
pattern ──▶ parse ──▶ tree ──▶ compile ──▶ program ──▶ verify ──▶ Regex
                                                                    │
subject ──▶ where can a match start? ──▶ light matcher ──▶ general matcher ──▶ spans
            (exec::search, simd)         (exec::one_pass)  (exec::vm)
```

The stages and the names of the functions follow the C, so the two can be read side by side.

| Rust                         | C                                                            | What it does                                                       |
|------------------------------|--------------------------------------------------------------|--------------------------------------------------------------------|
| `src/api.rs`                 | -                                                            | The public API: `Regex`, `Scratch`, `Error`                        |
| `src/parse/`                 | `regparse.[ch]`                                              | Pattern to tree, and most of the errors                            |
| `src/compile/`               | `regcomp.c`, `regtrav.c`                                     | Tree to program: checks, optimization, byte code                   |
| `src/exec/`                  | `regexec.c`                                                  | Search and match                                                   |
| `src/enc/`                   | `regenc.[ch]`, `utf8.c`, `ascii.c`, `unicode.c`, `unicode_*` | Encodings, case folding, character properties                      |
| `src/error.rs`               | `regerror.c`, the codes in `oniguruma.h`                     | Error codes and messages                                           |
| `src/syntax.rs`, `types.rs`  | `regsyntax.c`, `oniguruma.h`, `regint.h`                     | The syntax and shared types                                        |
| `src/simd.rs`, `bytes.rs`    | -                                                            | Looking at blocks of bytes; short lists that need no allocation    |

Only what `src/lib.rs` documents is public API. The other modules are `#[doc(hidden)]`: public for the tools in `tools/`, and free to change.

## Two matchers

The general matcher (`match_at` in `src/exec/vm.rs`) is C's: it interprets the program and keeps a stack of what it can go back to.
Most programs are run by a second, lighter one (`src/exec/one_pass.rs`), which keeps fewer entries, grows dynamically, and switches
to exact `(op, pos)` suffix memoization (`Mode::KNOWN`) after heavy backtracking so memoizable patterns finish in linear time.
Retry and stack limits act as safety caps at least as generous as C ([ADR-0006](adrs/adr-0006.md)); every non-limit match, capture,
refusal, and error matches C exactly.

[PORTING.md](../PORTING.md#faster-than-c) lists every place where the port takes another way than the C.

## Why the unchecked code is sound

`unsafe` is refused by the compiler except in two places.

**The matcher** reads its program, stack and captures without bounds checks. That rests on three things:

1. `Program::verify` (`src/compile/fuse.rs`) runs at the end of every compilation. It checks every jump, call and repeat target, every group number, and that no operation falls off the end. Only a program that has passed becomes a `Regex`, and nothing public can change one afterwards.
2. The stack always has an entry at the bottom that no operation can remove, and each push checks for room first.
3. The buffer of the stack never shrinks during a search.

The comment on `exec::vm::run` has the full argument. Miri runs `tests/vm_ops.rs`, whose patterns are chosen to reach the operations of the matcher, and the fuzzer runs under AddressSanitizer.

**The vector code** (`src/simd.rs`) loads whole blocks from slices of exactly that length, and calls functions for processor features only after it has found that the processor has them. Elsewhere, and under Miri, it works a byte at a time.

## Memory and stack

Nothing that a search allocates may abort: it asks first, and returns `ONIGERR_MEMORY` where C does. `tests/no_memory.rs` refuses each allocation of its searches in turn.
Compiling does not do this; see [limitations](limitations.md).

Parsing and compiling recurse with the nesting of the pattern. `tests/stack_depth.rs` holds that a parse depth limit of 1024 fits a 2 MiB thread, also in debug builds.
