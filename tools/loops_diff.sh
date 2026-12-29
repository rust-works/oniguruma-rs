#!/bin/sh
# Runs the comparisons with C that are each aimed at one thing.
# usage: tools/loops_diff.sh [count] [seed]
set -eu
cd "$(dirname "$0")/.."
count=${1:-20000}
seed=${2:-1}
for name in ways state count known many run rounds behind edge fold near wild full; do
    echo "== $name"
    python3 "tools/${name}_diff.py" --count "$count" --seed "$seed"
    python3 "tools/${name}_diff.py" --count "$((count / 4))" --seed "$seed" --shared
done
# and what a search leaves for the next one
for name in near wild full; do
    echo "== $name, state"
    python3 "tools/${name}_diff.py" --count "$count" --seed "$seed" --state
done
