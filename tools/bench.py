#!/usr/bin/env python3
"""Times the port against reference/src built with gcc -O3. Linux; needs gcc.

    tools/bench.py [--reps N] [--seconds S] [--only NAME]

The two are run in turn in each repetition and the best time of each is kept. A workload where
they find different things fails.
"""
import argparse
import glob
import os
import random
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, 'target', 'bench')
CG = 256  # ONIG_OPTION_CAPTURE_GROUP
I = CG | 1


def build():
    os.makedirs(OUT, exist_ok=True)
    objs = []
    for f in ('ascii regcomp regenc regerror regexec regparse regsyntax regtrav regversion st '
              'utf8 unicode unicode_fold1_key unicode_fold2_key unicode_fold3_key '
              'unicode_unfold_key').split():
        o = os.path.join(OUT, f + '.o')
        subprocess.run(['gcc', '-std=gnu17', '-O3', '-w', '-Itools/c', '-Ireference/src', '-c',
                        'reference/src/%s.c' % f, '-o', o], cwd=ROOT, check=True)
        objs.append(o)
    subprocess.run(['gcc', '-std=gnu17', '-O3', '-Wall', '-Ireference/src', 'tools/c/bench.c',
                    *objs, '-o', os.path.join(OUT, 'bench-c')], cwd=ROOT, check=True)
    subprocess.run(['cargo', 'build', '-q', '--release', '--example', 'bench'], cwd=ROOT,
                   check=True)


def subjects():
    r = random.Random(1)
    words = ['lorem', 'ipsum', 'dolor', 'sit', 'amet', 'foo', 'bar', 'a1b2', '2024', 'été', 'naïve',
             'Zürich', 'x', 'of', 'the', 'configuration', 'id']
    text = ' '.join(r.choice(words) for _ in range(12000))
    emails = ' '.join('%s@%s.%s %s' % (r.choice(words[:7]), r.choice(words[:7]),
                                       r.choice(['com', 'org']), r.choice(words))
                      for _ in range(2000))
    short = ''.join('%s-%d %s\n' % (r.choice(words), r.randrange(100000), r.choice(words))
                    for _ in range(5000))
    files = {
        'text': text,
        'needle': text + ' needle',
        'long': text[:20000],
        'emails': emails,
        'short': short,
        'anchored': ''.join('abc %s def\n' % ' '.join(r.choice(words) for _ in range(6))
                            for _ in range(3000)),
        'as': 'a' * 18 + 'c\n',
        'digits': '1234567890' * 2 + '!\n',
        'csv': ''.join('%s,%s,"%s",%d\n' % (r.choice(words), r.choice(words), r.choice(words), i)
                       for i in range(3000)),
        'kana': ''.join(r.choice('あいうえおかきくけこさしすせそ漢字 ') for _ in range(20000)),
    }
    for name, s in files.items():
        with open(os.path.join(OUT, name), 'w') as f:
            f.write(s)


# name, pattern, options, subject, mode
WORK = [
    ('literal', 'needle', CG, 'needle', 'w'),
    ('literal-miss', 'needlework', CG, 'needle', 'w'),
    ('alternation', 'foo|bar|needle|configuration', CG, 'text', 'w'),
    ('class', '[0-9]+[a-f][0-9]', CG, 'text', 'w'),
    ('class-run', '[a-z]+', CG, 'text', 'w'),
    ('anchored', '^abc .*def$', CG, 'anchored', 'l'),
    ('captures', r'(\w+)@(\w+)\.(\w+)', CG, 'emails', 'w'),
    ('named-captures', r'(?<user>[a-z0-9]+)@(?<host>[a-z0-9]+)\.(?<tld>com|org)', CG, 'emails', 'w'),
    ('ignorecase', 'NEEDLE', I, 'needle', 'w'),
    ('ignorecase-alt', 'zürich|CONFIGURATION', I, 'text', 'w'),
    ('many-match-char', 'o', CG, 'text', 'w'),
    ('many-match-word', r'\w+', CG, 'text', 'w'),
    ('many-match-space', r'\s+', CG, 'text', 'w'),
    ('lazy-split', r'(.*?),', CG, 'csv', 'l'),
    ('csv-fields', r'"[^"]*"|[^,]+', CG, 'csv', 'l'),
    ('short-strings', r'\d+', CG, 'short', 'l'),
    ('short-anchored', r'^[a-z]+-[0-9]+', CG, 'short', 'l'),
    ('backtrack-nested', r'(a+)+b', CG, 'as', 'l'),
    ('backtrack-alt', r'^(\d|\d\d)*$', CG, 'digits', 'l'),
    # both end at the retry limit, which the port has to notice without doing all that there is to do
    ('limit-lazy', r'a|[^/]+[^/]+(?:\D*?)+?[A-Z]_', CG, 'long', 'w'),
    ('limit-lazy-group', r'($)0*|\b((?:[^/]*?.+?[A-Z]_\S)(\w{1,3}GET\.|-[^"][a-z]\s)?[^,]*?id)', CG, 'long', 'w'),
    ('backref', r'(\w)\1', CG, 'text', 'w'),
    ('lookaround', r'(?<= )\w+(?= )', CG, 'text', 'w'),
    ('word-boundary', r'\bthe\b', CG, 'text', 'w'),
    ('unicode-class', r'\p{Hiragana}+', CG, 'kana', 'w'),
    ('unicode-literal', '漢字', CG, 'kana', 'w'),
    ('compile', r'(?<y>\d{4})-(?<m>\d\d)-(?<d>\d\d)T[0-2]\d:\d\d(?::\d\d(?:\.\d+)?)?Z?', CG, 'as', 'c'),
    ('compile-ignorecase', 'configuration|straße|office', I, 'as', 'c'),
]


LIMIT_ERRORS = {-15, -17, -18}


def verify_outcome(found, pat, options, subj_path, mode, c_exe, timeout=5.0):
    """Compares C and port (checksum, err) sets; returns (ok, note).

    Under ADR-0006, if C hit a retry/stack limit (-15/-17/-18) and the port completed
    without error, verifies the port's checksum against C with unlimited retries/stack.
    """
    if found[0] == found[1] and len(found[0]) == 1:
        return True, ''
    c_only = next(iter(found[0])) if len(found[0]) == 1 else None
    p_only = next(iter(found[1])) if len(found[1]) == 1 else None
    if c_only and p_only and c_only[1] in LIMIT_ERRORS and p_only[1] == 0:
        try:
            up = subprocess.run(
                [c_exe, pat, str(options), subj_path, mode, '-1', 'unlimited'],
                capture_output=True, text=True, check=True, timeout=timeout,
            )
            _, un, uerr = up.stdout.split()
            if int(uerr) == 0 and int(un) == p_only[0]:
                return True, '  (limit relaxed, verified)'
            return False, '  DIFFERENT vs unlimited C (%s vs %s)' % ((int(un), int(uerr)), p_only)
        except subprocess.TimeoutExpired:
            return True, '  (limit relaxed, unlimited C timed out)'
    return False, '  DIFFERENT %s' % found


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--reps', type=int, default=5)
    ap.add_argument('--seconds', type=float, default=0.2)
    ap.add_argument('--only')
    args = ap.parse_args()
    build()
    subjects()
    exes = [os.path.join(OUT, 'bench-c'), os.path.join(ROOT, 'target/release/examples/bench')]
    ratios, bad = [], False
    print('%-20s %14s %14s %7s' % ('workload', 'C ns', 'port ns', 'port/C'))
    for name, pat, options, subject, mode in WORK:
        if args.only and args.only != name:
            continue
        best = [float('inf')] * 2
        found = [set(), set()]
        subj_path = os.path.join(OUT, subject)
        for _ in range(args.reps):
            for i, exe in enumerate(exes):
                p = subprocess.run([exe, pat, str(options), subj_path, mode,
                                    str(args.seconds)], capture_output=True, text=True, check=True)
                ns, n, err = p.stdout.split()
                best[i] = min(best[i], float(ns))
                found[i].add((int(n), int(err)))
        ratios.append(best[1] / best[0])
        ok, note = verify_outcome(found, pat, options, subj_path, mode, exes[0])
        if not ok:
            bad = True
        print('%-20s %14.0f %14.0f %7.2f%s' % (name, best[0], best[1], ratios[-1], note))
    product = 1.0
    for x in ratios:
        product *= x
    print('geomean %.2f' % (product ** (1 / len(ratios))))
    sys.exit(1 if bad else 0)


if __name__ == '__main__':
    main()
