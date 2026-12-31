# Oniguruma, as jq 1.7.1 bundles it

These are the C sources of [Oniguruma](https://github.com/kkos/oniguruma) at commit
`d2f1a14ced5d5d461acac0da0d477ab240a7ab5f` (2023-07-11, the merge of upstream PR #287).
That is the commit jq 1.7.1's `modules/oniguruma` submodule pins: 18 commits before the 6.9.9 release, with Unicode 15.0 tables, and `onig_version()` still says 6.9.8.
[ADR-0001](../docs/adrs/adr-0001.md) says why this commit and no later one.
Nothing here is part of the crate. The port is compared with it, by the scripts in [tools/](../tools/) and by the fuzzer.

- **Licence:** BSD-2-Clause, in [COPYING](COPYING).
- **Subset:** only what UTF-8 and the Perl_NG syntax need: the parser, compiler, matcher, error text, syntax tables, the UTF-8 and ASCII encodings, and the Unicode data that `unicode.c` includes.
  The other encodings, the POSIX and GNU APIs, the build system and the test suite are left out.
  `config.h` is in [tools/c/](../tools/c/); `config.h.win32` and `config.h.win64` are upstream's, for Windows.
- **Local changes:** one performance change, which changes no answer: [patches/0001-keep-the-match-stack-between-searches.patch](patches/0001-keep-the-match-stack-between-searches.patch) keeps a search's match stack for the next search with the same match parameter, instead of an `malloc`, a copy and a `free` per search. [succinctly](https://github.com/rust-works/succinctly), where this copy comes from, made it. The port does the same.
  `src/regexec.c` is upstream's `0f58bcf0d3fcd3642a5c9d79436fa75df33641175941f890495afce62782901a` with that patch applied.
  `SHA256SUMS` lists every file as it is here; `shasum -a 256 -c SHA256SUMS` in this directory checks them.
- **Upstream** ended on 2025-04-24 (the repository is archived). No advisory feed will report a fix, so this copy is ours to keep.
  A change to it is a change to what the port has to answer.
- **Build:** `tools/build_reference.sh`, with `-std=gnu17`. These sources do not compile as C23, which GCC 15 uses by default.

To take another version, which needs a new decision record first:

```bash
gh api repos/kkos/oniguruma/tarball/<commit> > onig.tgz && tar xzf onig.tgz
# copy the files listed in SHA256SUMS from <dir>/src (and COPYING), re-apply patches/*.patch
# (`patch -p1 < patches/<name>.patch`), then:
shasum -a 256 COPYING src/* > SHA256SUMS
```
