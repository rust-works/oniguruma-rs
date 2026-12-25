#!/bin/sh
# Builds reference/src into a static library, target/reference/libonig.a, for the tools that
# compare the port with the C. Needs gcc; run on Linux.
set -eu
cd "$(dirname "$0")/.."
out=target/reference
mkdir -p "$out"
for f in ascii regcomp regenc regerror regexec regparse regsyntax regtrav regversion st utf8 \
    unicode unicode_fold1_key unicode_fold2_key unicode_fold3_key unicode_unfold_key; do
    gcc -std=gnu17 -O1 -g -w -Itools/c -Ireference/src -c "reference/src/$f.c" -o "$out/$f.o"
done
rm -f "$out/libonig.a"
ar rcs "$out/libonig.a" "$out"/*.o
