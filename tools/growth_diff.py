#!/usr/bin/env python3
"""Looks for searches whose cost grows faster with the length of the text than it does in C, or in another version of the
port: such a pattern can be a hundred times slower on a long text though all rows of bench.py are faster. Random patterns of
loops that can share out a run of one character in many ways, on texts of 500 to 4,000 bytes that are mostly that character,
with a retry limit that C comes to and with the default one. Counts instructions on macOS and time elsewhere, where it needs
a quiet machine.

    tools/growth_diff.py [--count N] [--seed S] [--old PROGRAM] [--port PROGRAM] [--show N] [--deep]

PROGRAM is `growth_dump` as built in another tree: to compare with, or instead of this one's. This one is built with checks, as
for the other scripts, which cost it about a third more: to compare two versions, build both by `cargo build --release --example
growth_dump` and give both. Exits 1 if a result differs, or if something grows faster than in C, or takes much more than in the
other version, whatever C takes. Texts for which C needs more than 30 million backtracks are not compared with it, nor are those
after one that takes long: how many these are is printed.
--deep: instead of random patterns, a few on longer texts that need a large stack. That takes minutes, as the first search and C
are slow at them."""
import argparse
import math
import os
import random
import sys

import search_diff as sd

LENGTHS = [500, 1000, 2000, 4000]
IGNORECASE, CAPTURE_GROUP = 1, 256
# Both are needed: the port takes so many times as much, and so many times more of it than for the text before
SLOWER, FASTER_GROWTH = 2.5, 1.6

ONE = ['\\w', '\\w', '.', '[^x]', '\\h', '[a-z]', '\\S', 'a', 'a', '\\x61', '(?:a|b)', '(?:a|b|c|d)', '(?:aa|a)', '[^,]', '[aé]', '\\D', '(?i:A)',
       '(?:\\w\\s?)', '(?:b|a)', '(?:,|\\w)']
GREEDY, LAZY, POSSESSIVE = ['*', '+', '+', '{2,}', '?'], ['*?', '+?', '{2,}?', '??'], ['*+', '++']
COUNTED = ['{10,}', '{3}', '{1,20}', '{2,5}?', '{5,}?', '{0,}', '{100}', '{,30}']
WORDS = ['a', 'aa', 'aaa', 'ab', 'aabcabc', 'X', 'aX', '[XY]', 'b', '\\b', '$', '\\z', 'é', ',', '[a-c]X', 'aaaaaaaaaa', '(?=a)', '\\w\\h\\h\\h', '\\v', '^']


def loop(r, depth):
    quantifier = r.choice(r.choice([GREEDY, GREEDY, LAZY, LAZY, COUNTED, POSSESSIVE]))
    if depth and r.random() < 0.3:
        return r.choice(['(%s)', '(?:%s)', '(?:%s)', '(?:%s|b)', '(?:%s|\\w)']) % row(r, depth - 1) + r.choice(['', quantifier, '*', '+', '*?'])
    return r.choice(['%s', '%s', '%s', '(%s)']) % (r.choice(ONE) + quantifier)


def row(r, depth):
    return ''.join(loop(r, depth) + (r.choice(WORDS) if r.random() < 0.45 else '') for _ in range(r.choice([1, 2, 2, 3, 3, 4, 5])))


def plain(r):
    """Three loops or more that all take the same, without what keeps an attempt from remembering what has failed (counts, cuts,
    look aheads), and something at the end that is not there."""
    p = ''
    for _ in range(r.choice([2, 3, 3, 4, 5])):
        x = r.choice(ONE[:-2]) + r.choice(['*', '+', '*?', '+?', '+', '*?', '{10,}'])
        if x.startswith('(?:\\w') or x.endswith('}'):
            x = r.choice(['a', '\\x61']) + r.choice(['{10,}', '+'])
        p += r.choice(['%s', '%s', '%s', '(%s)', '(?:%s|b)', '(?:%s)+', '(?:%s|b)*?']) % x + r.choice(['', '', '', 'a', 'aa', '\\w', '.'])
    return p + r.choice(['X', 'aabcabc', 'abc', '[XY]', '\\d', ',X', '[A-Z]_', '(X)', 'aX', '\\v'])


# A loop goes over the rest of the text at each place, which does not count in C as a backtrack
WALKS = ['(?:.*Y|x)*?[yz]z', '(?:.*Y|(x))*[wz]z', '(?s)(?:.*Y|x)*?[yz]z', '(?:\\w*Y|(x))*[wz]z']


def deep():
    """Many ways that are only given up at the end of a long text: each needs an entry of the stack. From the second search on there
    is room for them, and what has failed is remembered from one start to the next, unless a matcher ends such attempts."""
    for p in ['(?:(x)|y)*[yz]z', '(?:x|xy)*yz', '(?:(x)|y)*yz', '(?:x|xx)*yz']:
        for limit in (50000, 10000000):
            yield CAPTURE_GROUP, limit, p.encode(), [b'x' * n + b'qyz' for n in (5000, 10000, 17000, 24000)]


def cases(count, seed):
    """Options, limit, pattern and texts."""
    for p in WALKS:
        for limit in (1000, 5000, 50000, 10000000):
            yield CAPTURE_GROUP, limit, p.encode(), [b'x' * n + b'qyz' for n in LENGTHS]
    r = random.Random(seed)
    for k in range(count):
        p = row(r, 2) + r.choice(['', '', '', 'X', 'b', '[A-Z]_', '\\d', ',$', '(X)', 'abc']) if k % 3 == 0 else plain(r)
        p = r.choice(['', '', '', '0|', '\\v*', '($)0*|', '\\b', '(?s)', ' |']) + p
        # the character, what comes first, and what is between the runs
        c = r.choice(['a', 'a', 'a', 'a', 'a', 'ab', 'a ', 'é', 'aé'])
        first = r.choice(['', '', '', 'K\x85aaaaB\u0130\x85', ', ', 'X'])
        between = r.choice(['', '', '', ' ', ',', 'b', 'é', 'X', '\n'])
        n = r.choice([31, 97, 250, 333])
        texts = [(first + (c * n + between) * (length // (len(c) * n) + 1))[:length].encode() for length in LENGTHS]
        options = CAPTURE_GROUP * r.choice([0, 1, 1]) | IGNORECASE * r.choice([0, 0, 1])
        yield options, r.choice([1000, 50000, 50000, 10000000]), p.encode(), texts


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--count', type=int, default=2000)
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--old')
    ap.add_argument('--port')
    ap.add_argument('--show', type=int, default=12)
    ap.add_argument('--deep', action='store_true')
    args = ap.parse_args()
    sd.build('growth_dump')

    all_cases = list(deep() if args.deep else cases(args.count, args.seed))
    # a line ends at the first text that takes long, so a slow pattern has one for each
    lines = ['%d %d %s %s\n' % (o, limit, p.hex(), ' '.join(t.hex() for t in part))
             for o, limit, p, texts in all_cases for part in ([[t] for t in texts] if args.deep else [texts])]

    def costs(program):
        out = sd.run(program, lines, 1500)
        if args.deep:
            out = [' '.join(out[k:k + len(LENGTHS)]) for k in range(0, len(out), len(LENGTHS))]
        return [[] if a == 'E' or a.startswith('CRASH') else [tuple(map(int, x.split(':'))) if ':' in x else x for x in a.split()] for a in out]

    c, new = costs(os.path.join(sd.OUT, 'growth_dump')), costs(args.port or os.path.join(sd.ROOT, 'target', 'release', 'examples', 'growth_dump'))
    old = costs(args.old) if args.old else None
    if args.deep:
        print('millions, first/later search:')
        for k, (o, limit, p, texts) in enumerate(all_cases):
            for name, cost in (('C', c), ('port', new), ('other version', old)):
                if cost:
                    print('%-14s %s %d %s' % (name, p.decode(), limit, ' '.join(x if isinstance(x, str) else '%.0f/%.0f' % (x[1] / 1e6, x[2] / 1e6) for x in cost[k])))
    differ, measured, grown = [], 0, {'C': [], 'the other version': []}
    ratios = []

    def both(a, b):
        """The texts that both have measured, which are the first ones."""
        return [(x, y) for x, y in zip(a, b) if not isinstance(x, str) and not isinstance(y, str)]

    for k, (case, a, b) in enumerate(zip(all_cases, c, new)):
        others = old[k] if old else []
        if any(x[0] != y[0] for x, y in both(a, b) + both(others, b)):
            differ.append((case, a, b))
        pairs = both(a, b)
        if len(pairs) >= 2:
            measured += 1
            ratios.append(pairs[-1][1][2] / pairs[-1][0][2])
        for w in (1, 2):
            q = [y[w] / x[w] for x, y in pairs]
            over = [q[i] for i in range(1, len(q)) if q[i] > SLOWER and q[i] > FASTER_GROWTH * q[i - 1]]
            if over:
                grown['C'].append((max(over), case, q))
                break
        for w in (1, 2):
            q = [y[w] / x[w] for x, y in both(others, b)]
            if any(x > SLOWER for x in q):
                grown['the other version'].append((max(q), case, q))
                break
    print('%d patterns, %d measured, %d results differ; cost to C: mean %.3f, most %.1f' %
          (len(all_cases), measured, len(differ), math.exp(sum(map(math.log, ratios)) / max(1, len(ratios))), max(ratios, default=0)))
    for name, cost in (('C', c), ('the port', new), ('the other version', old or [])):
        print('%s: %d texts not measured after one that took long, %d for more than 30 million backtracks'
              % (name, sum(a.count('+') for a in cost), sum(a.count('-') for a in cost)))
    for (o, limit, p, texts), a, b in differ[:args.show]:
        print('DIFFERS %d %d %r %r\n  C    %s\n  port %s' % (o, limit, p, texts[0][:40], a, b))
    for name, found in grown.items():
        if name == 'C' or old:
            print('%d %s' % (len(found), 'grow faster than in C' if name == 'C' else 'take more than %.1f times as much as in the other version' % SLOWER))
        for _, (o, limit, p, texts), q in sorted(found, key=lambda x: -x[0])[:args.show]:
            print('  %s  %d %d %r %r' % (' '.join('%.2f' % x for x in q), o, limit, p, texts[0][:40]))
    sys.exit(1 if differ or any(grown.values()) else 0)


if __name__ == '__main__':
    main()
