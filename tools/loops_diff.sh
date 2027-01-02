#!/bin/sh
# Runs the comparisons with C that are each aimed at one thing.
# usage: tools/loops_diff.sh [count] [seed]
set -eu
cd "$(dirname "$0")/.."
count=${1:-20000}
seed=${2:-1}
for name in ways state count known many run rounds behind edge fold call near wild full often never second lazy ends hand \
    open_count round; do
    echo "== $name"
    python3 "tools/${name}_diff.py" --count "$count" --seed "$seed"
    python3 "tools/${name}_diff.py" --count "$((count / 4))" --seed "$seed" --shared
done
# a search after another, which goes other ways
for name in fold call near wild; do
    echo "== $name, primed"
    python3 "tools/${name}_diff.py" --count "$count" --seed "$seed" --primed
done
# and what a search leaves for the next one
for name in near wild full lazy hand round; do
    echo "== $name, state"
    python3 "tools/${name}_diff.py" --count "$count" --seed "$seed" --state
done
# exact kept-stack parity of the full VM against C
echo "== full, full + state"
python3 tools/full_diff.py --count "$((count / 2))" --seed "$seed" --full --state
echo "== full, full + shared + state"
python3 tools/full_diff.py --count "$((count / 4))" --seed "$seed" --full --shared --state
