# Performance

[Home](../README.md) > Performance

Measured on 31 December 2026 at commit `ae7a448`, against the C library at `d2f1a14ced` with the patch in `reference/patches/`, built with `-O3`.
Each figure is the mean over 16 random layouts of the code, because the layout alone can move a case by several percent.
A case counts as slower only if it is so beyond the noise of the measurement.

Time of the port / time of the C, lower is better:

| What is timed             | Cases | Average, Ryzen 9 7950X | Slower than C | Average, Apple M4 Pro | Slower than C |
|---------------------------|------:|-----------------------:|--------------:|----------------------:|--------------:|
| Later searches            |   297 |                   0.36 |             0 |                  0.41 |             0 |
| First search              |   297 |                   0.36 |             2 |                  0.41 |             0 |
| Compile only              |   343 |                   0.75 |            37 |                  0.77 |            98 |
| Compile, then 1 search    |   343 |                   0.72 |            10 |                  0.75 |            63 |
| Compile, then 2 searches  |   343 |                   0.84 |           103 |                  0.84 |           136 |
| Compile, then 5 searches  |   343 |                   0.80 |            81 |                  0.80 |           119 |
| Compile, then 31 searches |   343 |                   0.62 |            25 |                  0.64 |            60 |

## What is still slower than C

- A new pattern that is used for only a few short searches: up to 1.8 times
- Recursion, such as `\((?:[^()]|\g<0>)*\)`: up to 1.2 times in the test set, about 2 times for long recursion
- Heavy backtracking that the fast matcher cannot take, and low retry limits: 1.3 to 2.8 times, rarely more
- Refusing an invalid pattern: up to 1.9 times

Some patterns also need more memory than in C: `(x)*` on 4 MB of text takes 584 MB, where C takes 256 MB.

[Issue #5](https://github.com/rust-works/oniguruma-rs/issues/5) has the cases and the order in which to work on them.

## Measuring

```bash
tools/bench.py                    # some thirty workloads against the C; Linux, needs gcc
tools/bench.py --only captures    # one of them
```

It takes the best of several runs of each and fails if the two find different things.
It uses one layout of the code, so a difference of a few percent means nothing. Count instructions as well (`tools/profile.sh`), and measure on x86-64 and ARM.
