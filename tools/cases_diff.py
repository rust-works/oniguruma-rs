#!/usr/bin/env python3
"""Compares the port with reference/src on cases that are written down: those of tools/cases/, which a generator does not make or
too seldom, and one after so many searches that a number of 16 bits starts again. Linux; needs gcc.

    tools/cases_diff.py [file ...]

Each line of a file is one for search_dump: encoding, compile and search options, the limits for the retries of a match and of a
search and for the stack, mode, and the pattern and the subject in hexadecimal. The cases of a file are run in one process, and
in their order, as some need what the ones before have left; and once with a new match parameter for each start, as a stack that
is too small shows only where none before has left a larger one. Exits 1 on a difference.
"""
import glob
import os
import subprocess
import sys

from parse_diff import build, port
from search_diff import OUT, ROOT, compare_results


def number_wrap():
    """Exercises repeated `Mode::KNOWN` searches on a shared `MatchParam` to ensure stale failed
    states from earlier searches never leak into a later search of the same pattern."""
    def case(pattern, subject):
        return 'utf8 256 0 100000 0 0 0 %s %s\n' % (pattern.encode().hex(), subject.encode().hex())

    long = '(?:(?:a|b|ab)*x|(?:a|ab|b)*c)[^!]'
    return ([case(long, 'ab' * 9 + 'ac!')] + [case('(?:a|b|ab)*c[^!]', 'ab' * 5 + 'c!')] * 4368
            + [case(long, 'ab' * 9 + 'acz')])


def results(program, lines, args):
    p = subprocess.run([program, *args], input=''.join(lines).encode(), capture_output=True, timeout=600)
    out = p.stdout.decode().splitlines()
    if p.returncode or len(out) != len(lines):
        sys.exit('%s %s: status %d after %d of %d cases\n%s'
                 % (program, ' '.join(args), p.returncode, len(out), len(lines), p.stderr.decode()[-2000:]))
    return out


def main():
    files = sys.argv[1:] or sorted(glob.glob(os.path.join(ROOT, 'tools', 'cases', '*.txt')))
    if not files:
        sys.exit('no cases')
    build('search_dump')
    c_exe = os.path.join(OUT, 'search_dump')
    sets = []
    for name in files:
        with open(name) as f:
            lines = [x for x in f if x.strip() and not x.startswith('#')]
        sets.append((os.path.basename(name), lines, ([], ['state'], ['shared'], ['shared', 'state'])))
    if not sys.argv[1:]:
        sets.append(('a number that starts again', number_wrap(), (['shared'],)))

    bad = 0
    for name, lines, ways in sets:
        for args in ways:
            c = results(c_exe, lines, args)
            rs = results(port('search_dump'), lines, args)
            _crashes, raw_diffs, verified, capped = compare_results(lines, c, rs, args, c_exe)
            diffs = [(lines[i], a, b) for i, a, b in raw_diffs]
            bad += len(diffs)
            refused = sum(a == 'E' for a in c)
            print('%s%s: %d cases, %d refused by onig_new, %d differences (%d relaxed verified, %d capped)'
                  % (name, ''.join(', ' + a for a in args), len(lines), refused, len(diffs), verified, capped))
            for line, a, b in diffs[:5]:
                pattern, subject = (bytes.fromhex(x) if x != '-' else b'' for x in line.split()[7:9])
                print('--- %s %r %r\n  C    %s\n  port %s' % (' '.join(line.split()[:7]), pattern, subject[:80], a[:300], b[:300]))
    sys.exit(1 if bad else 0)


if __name__ == '__main__':
    main()
