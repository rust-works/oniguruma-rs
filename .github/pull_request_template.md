## What changes, and why

<!-- Link the issue with "Fixes #N" if there is one. -->

## How the C does it

<!-- The function in reference/src, if this is about behaviour. "Not applicable" otherwise. -->

## Checks

- [ ] `tools/check.sh` passes
- [ ] A test fails without this change, and its expected answer comes from the C library
- [ ] The comparisons that docs/guides/testing.md names for these files show no difference
- [ ] `CHANGELOG.md` has a line, if a user could notice

**If it touches `src/exec/vm.rs`, `src/simd.rs` or `Program::verify`:**

- [ ] Miri passes, and the fuzzer has run for: <!-- how long -->
- [ ] The unchecked access rests on: <!-- which check -->

**If it is about speed:** the numbers before and after, the processor, and what got slower.
