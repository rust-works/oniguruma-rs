# Testing

[Home](../../README.md) > [Docs](../README.md) > Testing

## Everywhere

```bash
cargo test                # includes 8,000 answers of the C library (tests/golden.txt)
cargo test --release
tools/check.sh            # what CI checks first: format, lints, tests, documentation
```

`cargo test` needs no C compiler. What it covers is in the summary of the `coverage` job in CI, which fails below a fixed share of lines.

## Which check for which change

| Change in                    | Run                                                                                     |
|------------------------------|-----------------------------------------------------------------------------------------|
| `src/parse/`                 | `tools/parse_diff.py`                                                                   |
| `src/compile/`               | `tools/parse_diff.py --compile`, `tools/search_diff.py`                                 |
| `src/exec/`                  | `tools/search_diff.py`, `tools/loops_diff.sh`, `tools/cases_diff.py`, Miri, the fuzzer  |
| `src/simd.rs`                | `tools/scan_diff.py` on x86-64 and ARM                                                  |
| What is pushed, stack limits | `tools/stack_diff.py`, `tests/no_memory.rs`                                             |
| Anything that costs time     | `tools/bench.py` before and after, on x86-64 and ARM                                    |

## Miri

```bash
MIRIFLAGS=-Zmiri-strict-provenance cargo +nightly miri test --test vm_ops
MIRIFLAGS="-Zmiri-strict-provenance -Zmiri-tree-borrows" cargo +nightly miri test --test vm_ops
MIRIFLAGS=-Zmiri-strict-provenance cargo +nightly miri test --test vm_ops --target i686-unknown-linux-gnu
MIRIFLAGS="-Zmiri-strict-provenance -Zmiri-address-reuse-cross-thread-rate=0" cargo +nightly miri test --lib compile::one_pass
```

The first runs on each push, the others once a week.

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
- `--state` with any of those: uses a fresh match parameter per start offset, pre-warms patterns, and checks that the port never
  leaks a kept stack where C left none. With `--full --state` (`force_full`), checks exact kept-stack `#cap,ptr_num` equality of
  `vm::run` and `Stack` against C (without ADR-0006 relaxation).
- `PORT_TARGET=i686-unknown-linux-musl` before any of those: the port with addresses of 32 bits, against the same C. An operation is 60
  bytes there and not 64, and only what is on 32 bits shows a step that counts on the latter. CI runs the case files and some of the
  generators so.
- `cargo +nightly fuzz run diff`: port and C in one process, on inputs that coverage of the port guides (`fuzz/src/lib.rs` has
  how bytes become patterns). `cargo +nightly fuzz run search` is the port alone under AddressSanitizer.
- `tools/bench.py`: the speed of both. A change to `src/exec/vm.rs` wants a run before and after.

What any of them finds becomes a test in `tests/`.

`tools/golden.py` writes `tests/golden.txt` again. Its answers come from the C and never from the port, so the file only changes if the cases do.

## What CI runs

| Workflow        | When                      | What                                                                                              |
|-----------------|---------------------------|---------------------------------------------------------------------------------------------------|
| `ci.yml`        | Each push and pull request | Tests on x86-64 and ARM, lints, Rust 1.89, `no_std`, coverage, Miri, comparisons with the C        |
| `ci.yml`        | Weekly                    | More comparisons with new random cases, the other ways to run Miri                                |
| `platforms.yml` | Each push and pull request | Tests on macOS and Windows                                                                        |
| `security.yml`  | Each push, and weekly     | Advisories, licences of dependencies, secrets in the history                                      |
| `links.yml`     | Changed documents, monthly | Links in the documents                                                                            |
| `release.yml`   | A tag `v*`                | [Publishing](release.md)                                                                          |

`main` takes changes only by pull request, with `x86_64`, `aarch64`, `coverage`, `miri`, `security` and both platforms passing.
The comparisons run in the `x86_64` job.
