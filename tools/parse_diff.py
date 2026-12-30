#!/usr/bin/env python3
"""Compares the port's parser or compiler with reference/src's on many patterns. Linux; needs gcc.

    tools/parse_diff.py [--compile] [--count N] [--seed S] [--show N]

Exits 1 on a difference. A pattern that crashes the C is counted and left out: there is no
answer to compare with.
"""
import argparse
import os
import subprocess
import sys

from gen_patterns import cases

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, 'target', 'reference')


def port(name):
    """The port's program: for the target of Cargo that `PORT_TARGET` names, if it does. The reference stays as it is."""
    return os.path.join(ROOT, 'target', os.environ.get('PORT_TARGET', ''), 'release', 'examples', name)


def build(name):
    subprocess.run([os.path.join(ROOT, 'tools', 'build_reference.sh')], check=True)
    subprocess.run(['gcc', '-std=gnu17', '-O1', '-g', '-Wall', '-Itools/c', '-Ireference/src',
                    'tools/c/%s.c' % name, os.path.join(OUT, 'libonig.a'), '-o',
                    os.path.join(OUT, name)], cwd=ROOT, check=True)
    # Overflow is a bug in the port even where the answer happens to agree.
    env = dict(os.environ, CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS='true',
               CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS='true')
    target = ['--target', os.environ['PORT_TARGET']] if os.environ.get('PORT_TARGET') else []
    subprocess.run(['cargo', 'build', '-q', '--release', '--example', name, *target], cwd=ROOT,
                   check=True, env=env)


def run(program, lines):
    """One output line per input line; a crashed line is reported as CRASH."""
    out = []
    while len(out) < len(lines):
        rest = lines[len(out):]
        p = subprocess.run([program], input=''.join(rest).encode(), capture_output=True)
        got = p.stdout.decode().split('\n')[:-1]
        out.extend(got[:len(rest)])
        if p.returncode != 0 and len(got) < len(rest):
            out.append('CRASH %d' % p.returncode)
        elif len(got) < len(rest):
            sys.exit('%s stopped early' % program)
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--count', type=int, default=200000)
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--show', type=int, default=15)
    ap.add_argument('--compile', action='store_true', help='compare what onig_compile makes')
    args = ap.parse_args()
    name = 'compile_dump' if args.compile else 'parse_dump'
    build(name)

    all_cases = list(cases(args.count, args.seed))
    lines = ['%s %d %d %s\n' % (e, o, d, p.hex() or '-') for e, o, d, p in all_cases]
    c = run(os.path.join(OUT, name), lines)
    rs = run(port(name), lines)

    crashes, diffs, trees, codes = [], [], 0, set()
    for case, a, b in zip(all_cases, c, rs):
        if a.startswith('CRASH'):
            crashes.append(case)
            continue
        if a.startswith('T'):
            trees += 1
        else:
            codes.add(int(a.split()[1]))
        if a != b:
            diffs.append((case, a, b))

    print('%d cases, %d accepted, %d distinct error codes, %d C crashes, %d differences'
          % (len(all_cases), trees, len(codes), len(crashes), len(diffs)))
    print('error codes:', sorted(codes))
    for case in crashes[:5]:
        print('C crashed:', case)
    # The shortest differences are the easiest to read.
    diffs.sort(key=lambda d: len(d[0][3]))
    for (enc, o, d, p), a, b in diffs[:args.show]:
        i = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
        print('--- %s options=%d depth=%d %r' % (enc, o, d, p[:200]))
        print('  C    ', a[:100], '...', a[max(0, i - 60):i + 140])
        print('  port ', b[:100], '...', b[max(0, i - 60):i + 140])
    sys.exit(1 if diffs else 0)


if __name__ == '__main__':
    main()
