# Style guide

[Home](../README.md) > [Docs](README.md) > Style guide

Each rule has a number that does not change, so that a review or a comment can cite it. A new rule takes the next number, `STYLE-0010`.

## STYLE-0001: Names and order follow the C

A function that has a counterpart in the C has its name and its place in the file, so the two can be read side by side.
Code without a counterpart has a name of its own, and its comment says that C has nothing like it, or what C does instead.

## STYLE-0002: A quirk is kept, and explained

Where the C does something that looks like a mistake, the port does the same, and a comment says so. Without the comment somebody will repair it.

## STYLE-0003: `unsafe` has a `// SAFETY:` comment

`unsafe` is denied for the crate and allowed only in `exec::vm::run` and `simd`. Each block says what makes it sound, by naming the check that it rests on.
Clippy's `undocumented_unsafe_blocks` holds this. A third place needs a [decision record](adrs/README.md).

## STYLE-0004: An allowed lint has a reason

Lints for the whole crate are set in `Cargo.toml`, in groups with the reason above. One that is allowed for a single item has the reason beside it if it is not plain.

## STYLE-0005: A search does not abort for want of memory

What a search allocates is asked for with `try_reserve`, and a refusal becomes `ONIGERR_MEMORY` or a way that needs less. `tests/no_memory.rs` finds what was forgotten.

## STYLE-0006: No global state

What the C keeps in a global is a parameter or a field here.

## STYLE-0007: The expected answer comes from the C

A test of behaviour states what the C library answers, found by running it. A fault that a tool or a person finds becomes a test in `tests/`, or a case in `tools/cases/` if it needs the internals.

## STYLE-0008: A faster way says why nobody can tell

Code that takes another way than the C says why the answer, the backtracks counted and the stack used stay the same, and is listed in [PORTING.md](../PORTING.md#faster-than-c).
It gets a comparison that is seen to fail when the new way is broken on purpose.

## STYLE-0009: Plain comments and documents

Say what the code cannot: why, what it rests on, what goes wrong otherwise. Leave out what the next line says. Public items have documentation, with an `# Errors` section where they return a `Result`.
