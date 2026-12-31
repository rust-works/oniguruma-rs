# Release

[Home](../../README.md) > [Docs](../README.md) > Release

Maintainers only. A version on crates.io cannot be deleted, only yanked.

## What the workflow does

A tag `vX.Y.Z` starts `.github/workflows/release.yml`. It stops at the first thing that fails:

1. checks that the tag, the version in `Cargo.toml` and a section of `CHANGELOG.md` agree
2. runs the tests, and builds the crate from its own package
3. publishes the crate to crates.io
4. creates the GitHub release with the text of that section

It needs the repository secret `CARGO_REGISTRY_TOKEN`, a crates.io token that may publish this crate.

## Steps

1. CI is green on `main`, and so was the last weekly run (**Actions → CI → Run workflow** starts one).
2. Since the last release that changed the matcher, both [fuzz targets](../../fuzz/README.md) have run for some hours without a find.
3. `tools/bench.py` on x86-64 and ARM shows nothing slower than in the last release that is not explained in the changelog.
4. If the release changes figures or limits, [performance](../performance.md) and [limitations](../limitations.md) say so.
5. Set `version` in `Cargo.toml`, move `[Unreleased]` in `CHANGELOG.md` to `[X.Y.Z] - YYYY-MM-DD`, and merge that by pull request as `release: X.Y.Z`.
6. `cargo publish --dry-run`
7. Tag the commit on `main` and push the tag:

   ```bash
   git tag vX.Y.Z && git push origin vX.Y.Z
   ```

8. Check the page on crates.io and the documentation on docs.rs.

## Versions

[Semantic Versioning](https://semver.org/). Before 1.0 a breaking change raises the middle number.
A changed answer that agrees with the C library is a fix. Modules that are not documented are not part of the API.

## If something is wrong

`cargo yank --version X.Y.Z` keeps new projects from choosing the version; those that use it go on. Then release a fix.
