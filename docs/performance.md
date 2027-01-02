# Performance

[Home](../README.md) > Performance

Measured on 2 January 2027 at commit `98bf69a`, against the C library at `d2f1a14ced` with the patch in `reference/patches/`, built with `-O3`.
Later commits that change the matcher were not timed here.
Each figure is the mean over 16 random layouts of the code, because the layout alone can move a case by several percent.
A case counts as slower only if it is so beyond the noise of the measurement.

Time of the port / time of the C, lower is better:

| What is timed             | Cases | Average, Ryzen 9 7950X | Slower than C | Average, Apple M4 Pro | Slower than C |
|---------------------------|------:|-----------------------:|--------------:|----------------------:|--------------:|
| Later searches            |   294 |                   0.36 |             2 |                  0.42 |             5 |
| First search              |   294 |                   0.36 |             2 |                  0.42 |             3 |
| Compile only              |   343 |                   0.59 |            28 |                  0.58 |            54 |
| Compile, then 1 search    |   343 |                   0.59 |             7 |                  0.59 |            28 |
| Compile, then 2 searches  |   343 |                   0.63 |            22 |                  0.62 |            51 |
| Compile, then 5 searches  |   343 |                   0.68 |            80 |                  0.66 |            96 |
| Compile, then 31 searches |   343 |                   0.52 |            19 |                  0.54 |            46 |

The set of searches has 297 cases. In three of them, such as `(a+)+b` on a long run of `a`, the C stops at a retry limit and the port answers, so they are left out.
The search figures of the 7950X were noisier than the others: a difference of a few percent in one case there says little.

## What is still slower than C

- A new pattern that is used for only a few short searches: up to 1.5 times, most often around five searches
- Some searches: up to 1.05 times on the 7950X (`(x(a)+b??){2}$`), up to 1.12 times on the M4 Pro (`$`, `^(id|name|url|tags)$`, `^` and `\G\w`)

These were not timed again on 2 January and are from older code:

- Long recursion: about 2 times
- Heavy backtracking that the fast matcher cannot take, and low retry limits: 1.3 to 2.8 times, rarely more

Some patterns also need more memory than in C: `(x)*` on 4 MB of text takes 584 MB, where C takes 256 MB.

[Issue #5](https://github.com/rust-works/oniguruma-rs/issues/5) has the cases and the order in which to work on them.

## Measuring

```bash
tools/bench.py                    # some thirty workloads against the C; Linux, needs gcc
tools/bench.py --only captures    # one of them
```

It takes the best of several runs of each and fails if the two find different things.
It uses one layout of the code, so a difference of a few percent means nothing. Count instructions as well (`tools/profile.sh`), and measure on x86-64 and ARM.
