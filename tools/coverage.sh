#!/bin/sh
# Lines of src/ that the patterns of the compile comparison do not reach.
# usage: tools/coverage.sh [count] [seed]. Needs cargo-llvm-cov.
set -eu
cd "$(dirname "$0")/.."
mkdir -p target/cov
(cd tools && python3 -c "
from gen_patterns import cases
for e, o, d, p in cases(${1:-150000}, ${2:-9}):
    print(e, o, d, p.hex() or '-')
") > target/cov/cases.txt
cargo llvm-cov clean -q
cargo llvm-cov run -q --release --example compile_dump < target/cov/cases.txt > /dev/null 2>&1
cargo llvm-cov report --release --show-missing-lines 2>/dev/null
