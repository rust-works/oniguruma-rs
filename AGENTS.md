# AGENTS.md

Guidance for AI coding agents working in this repository. People will find [CONTRIBUTING.md](CONTRIBUTING.md) more useful.

## The project

A pure Rust port of Oniguruma `d2f1a14ced`, `no_std` with `alloc`, without dependencies. The goal is the C library's behaviour, its bugs included.

- `src/parse/`, `src/compile/`, `src/exec/`, `src/enc/`: the port, with the names of the C functions
- `src/api.rs`: the public API
- `reference/`: the C sources with one patch. Never edit them to make a comparison pass
- `tools/`: comparisons with the C, benchmarks and generators
- `fuzz/`: the fuzzer, a workspace of its own

Read first: [PORTING.md](PORTING.md) for what a change must keep, [docs/architecture.md](docs/architecture.md) for how it works, [docs/guides/testing.md](docs/guides/testing.md) for which check goes with which change.

## Rules

- **Do not guess what the C does.** Read `reference/src`, or run it with the scripts in `tools/`.
- **Do not change an expected answer to make a test pass.** The answers in `tests/golden.txt` come from the C.
- `unsafe` is allowed in `exec::vm::run` and `simd` only. A change there, or to `Program::verify`, needs Miri and an independent review.
- A change for speed needs figures from before and after, and a list of what got slower.
- No AI attribution in commits or pull requests.
- Do not publish, tag or release. A maintainer does that; see [docs/guides/release.md](docs/guides/release.md).

## Before you commit

```bash
tools/check.sh
```

and the comparisons for the files you changed.

If you work in a git worktree, use explicit paths for it in every command, and check with `git -C <worktree> status` that your edits are where you think they are.
