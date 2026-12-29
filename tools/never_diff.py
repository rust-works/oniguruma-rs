#!/usr/bin/env python3
"""As search_diff.py, for an anchor, a look-ahead that goes back a lot, groups that cannot match with references to them and
calls of them, and then a string or a set: C takes what comes before the string to be endless and makes no attempt, or it makes
one that comes to the limit. The ways that the port has for a single attempt have to do the same."""
import random

import search_diff as sd

ANCHOR = ['\\A', '\\A', '\\A', '\\G', '\\G', '^', '(?m:^)', '', '', '\\b', '(?:\\A|\\G)', '(?:\\A)']
END = ['', '', '', '', '\\z', '\\Z', '$', '(?m:$)']
SLOW = ['(?=(?:.|.)*b)', '(?=(?:.|.)*b)', '(?=(?:a|a|c)*b)', '(?=(?:a|aa|c)+b)', '(?=(?:.?.?)*b)', '(?!(?:.|.)*b)', '(?=.*b)', '', '', '(?:.|.)*',
        '(?=(?:\\w|.)*[bd])', '(?>(?:.|.)*b)?', '(?<!(?:x))']
NEVER = ['(?<!)', '(?<!)', '(?!)', '(?!)', '[^\\x00-\\x{10ffff}]', '(?<!)a', 'a(?<!)', '(?<!|a)', '(?!|a)', '(?<!a|)', '(?!a?)', '(?:(?!)|(?<!))', '[a&&b]',
         'a(?!)', '(?=(?!))', '(?>(?<!))', '(?<=(?!))', '(?!)*', '(?!)?', '(?<!)?', '$a', 'a\\A']
LITERAL = ['c', 'c', 'ca', 'aa', 'cab', 'aaaa', 'é', '[cd]', '[ca]', '[^b]', 'c|d', '(?:c|a)', '(?i:c)', '(?i:ca)', '.c', '\\w', 'c?a', '']


def group(r):
    a, b = r.choice(NEVER), r.choice(NEVER)
    return r.choice(['(%s)' % a] * 4 + ['(?:(%s))' % a, '(%s|%s)' % (a, b), '(%s)?' % a, '(?:(%s)|)' % a, '(?:(%s)|c)' % a, '(%s){2}' % a, '(x|%s)' % a,
                                        '(a%s)' % a, '(%s|a)' % a])


def use(r, n):
    k = r.randint(1, n)
    return r.choice(['\\%d', '\\%d', '\\%d', '\\g<%d>', '\\g<%d>\\1', '\\%d*', '\\%d+', '\\%d?', '\\%d{2}', '(?:\\%d|c)', '(?:\\%d)', '(?=\\%d)', '(?(%d)a|c)',
                     '(?i:\\%d)', '\\g<%d>?', '(?<!\\%d)', '(?!\\%d)']) % k


def pattern(r):
    n = r.choice([1, 1, 1, 2])
    parts = [r.choice(SLOW), ''.join(group(r) for _ in range(n)), r.choice(['', '', '', 'c', 'a?', '.*', '.{0,3}']),
             ''.join(use(r, n) for _ in range(r.choice([1, 1, 1, 2]))), r.choice(LITERAL)]
    if r.random() < 0.2:
        parts[0], parts[1] = parts[1], parts[0]
    if r.random() < 0.1:
        parts[3], parts[4] = parts[4], parts[3]
    body = ''.join(parts)
    if r.random() < 0.08:
        body = '(?:%s)%s' % (body, r.choice(['', '*', '?', '|c']))
    return r.choice(ANCHOR) + body + r.choice(END)


def cases(count, seed):
    r = random.Random(seed)
    for _ in range(count):
        pat = pattern(r)
        for _ in range(3):
            n = r.choice([0, 1, 2, 5, 12, 20, 26, 26, 30])
            s = r.choice(['c', 'c', '', 'x', 'ca', 'd']) + r.choice(['a' * n, 'a' * n, ''.join(r.choice('aac') for _ in range(n))]) + r.choice(
                ['', '', '', '', 'b', 'c', 'é', '\n', 'cc'])
            yield ('ascii' if r.random() < 0.04 else 'utf8', sd.CAPTURE_GROUP | r.choice([0] * 9 + [16]), r.choice([0] * 9 + [4096]),
                   r.choice([10, 100, 1000, 5000, 100000]), r.choice([0] * 5 + [50, 5000]), r.choice([0] * 6 + [170, 400]), r.choice([0, 0, 0, 1, 2]), pat.encode(),
                   s.encode())


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
