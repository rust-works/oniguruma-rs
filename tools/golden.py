#!/usr/bin/env python3
"""Writes tests/golden.txt: what reference/src answers to some thousand patterns. `cargo test` compares
the port with it where there is no C compiler. Linux; needs gcc.

    tools/golden.py            writes the file
    tools/golden.py --check    fails if the file is not what this writes
"""
import argparse
import os
import random
import subprocess
import sys

import gen_patterns
import search_diff

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, 'target', 'reference')
FILE = os.path.join(ROOT, 'tests', 'golden.txt')
COUNT, SEED = 6000, 20261231
HEAD = '''# What the C library answers, written by tools/golden.py; read by tests/golden.rs.
# <compile options> <parse depth limit> <pattern> <subject> <answer>, as told in tools/c/golden_dump.c
'''


def cases():
    """Every pattern that was thought of by hand, with a subject, and random ones."""
    r = random.Random(SEED)
    seen = set()

    def new(case):
        fits = len(case[2]) <= 400 and len(case[3]) <= 40
        if not fits or case in seen:
            return False
        seen.add(case)
        return True

    for option in (256, 0, 257):
        for pat in list(gen_patterns.hand()) + gen_patterns.EDGES + gen_patterns.COMPILE + search_diff.AIMED:
            case = (option, 0, pat, search_diff.subject(r, pat))
            if new(case):
                yield case
    n = 0
    for enc, option, depth, pat in gen_patterns.cases(10 * COUNT, SEED):
        case = (option, depth, pat, search_diff.subject(r, pat))
        if enc == 'utf8' and n < COUNT // 2 and r.random() < 0.2 and new(case):
            n += 1
            yield case
    n = 0
    for c in search_diff.cases(COUNT, SEED):
        case = (c[1], 0, c[7], c[8])
        if c[0] == 'utf8' and n < COUNT // 2 and new(case):
            n += 1
            yield case


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    subprocess.run([os.path.join(ROOT, 'tools', 'build_reference.sh')], check=True)
    exe = os.path.join(OUT, 'golden_dump')
    subprocess.run(['gcc', '-std=gnu17', '-O1', '-g', '-Wall', '-Itools/c', '-Ireference/src',
                    'tools/c/golden_dump.c', os.path.join(OUT, 'libonig.a'), '-o', exe], cwd=ROOT, check=True)
    lines = ['%d %d %s %s\n' % (o, d, p.hex() or '-', s.hex() or '-') for o, d, p, s in cases()]
    answers = search_diff.run(exe, lines, 60)
    # a case that crashes or hangs the C has no answer to compare with
    text = HEAD + ''.join('%s %s\n' % (line[:-1], a) for line, a in zip(lines, answers)
                          if not a.startswith('CRASH'))
    print('%d cases, %d refused by the C, %d left out as they crash it, %d bytes' % (
        len(lines), sum(a.startswith('E') for a in answers),
        sum(a.startswith('CRASH') for a in answers), len(text)))
    if args.check:
        with open(FILE) as f:
            sys.exit(0 if f.read() == text else 'tests/golden.txt is not what tools/golden.py writes')
    with open(FILE, 'w') as f:
        f.write(text)


if __name__ == '__main__':
    main()
