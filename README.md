# oniguruma-rs

A pure Rust port of [Oniguruma](https://github.com/kkos/oniguruma) at commit `d2f1a14ced`, the commit jq 1.7.1 bundles.
Only UTF-8 (and ASCII), the syntaxes jq needs, and the calls its adapter makes are in scope.

`reference/` holds the C sources being ported, with one local patch; they are not part of the crate.

BSD-2-Clause, as Oniguruma is; see [LICENSE](LICENSE).
