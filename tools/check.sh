#!/bin/sh
# What CI checks first: format, lints, tests, documentation. Run it before a commit.
set -eu
cd "$(dirname "$0")/.."
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
RUSTDOCFLAGS='-D warnings' cargo doc --no-deps
