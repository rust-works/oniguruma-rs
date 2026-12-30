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
from search_diff import OUT, ROOT


def number_wrap():
    """The light matcher numbers the searches that remember what has failed (Mode::KNOWN) in 16 bits. Those of the last case
    get the numbers of the first ones again, with the same pattern and a text that matches. If what the first have left were
    still there, it would not match.

    The first case makes 45 such searches, each one between it and the last 15. With 4,367 to 4,369 of those a matcher that
    does not clear the table gives a wrong answer. If it changes which searches remember, take the clearing out of
    `Known::start` and see that this fails: with another count it tests nothing."""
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
            c = results(os.path.join(OUT, 'search_dump'), lines, args)
            rs = results(port('search_dump'), lines, args)
            diffs = [x for x in zip(lines, c, rs) if x[1] != x[2]]
            bad += len(diffs)
            refused = sum(a == 'E' for a in c)
            print('%s%s: %d cases, %d refused by onig_new, %d differences'
                  % (name, ''.join(', ' + a for a in args), len(lines), refused, len(diffs)))
            for line, a, b in diffs[:5]:
                pattern, subject = (bytes.fromhex(x) if x != '-' else b'' for x in line.split()[7:9])
                print('--- %s %r %r\n  C    %s\n  port %s' % (' '.join(line.split()[:7]), pattern, subject[:80], a[:300], b[:300]))
    sys.exit(1 if bad else 0)


if __name__ == '__main__':
    main()
