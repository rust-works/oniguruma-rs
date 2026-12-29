#!/usr/bin/env python3
"""As search_diff.py, for all small patterns of a loop in a group in a loop, on short texts.

    tools/nested_diff.py [--count N] [--seed S] [--shared] [--show N]

Without --count, or with one that is no less than there are, every pattern; or else N of them.
"""
import itertools
import random
import sys

import search_diff

LOOPS = [q + kind for q in ('*', '+', '?', '{0,3}', '{1,3}', '{2}', '{2,}')
         for kind in ('', '?', '+')]
GROUPS = ['(?:%s)', '(%s)', '(?>%s)']
FIRST = ['', 'x', 'b?', '(x)']
INNER = ['a', '[ab]', '.', '(a)', '(?:ab|a)']
LAST = ['', 'b', 'b??']
AFTER = ['', '$', '\\z', '\\Z', 'b', 'z', '(?=b)', '(?=$)', '(?!a)', '\\1']
# One loop more, around it all or inside.
THIRD = ['(?:%s)*', '(?:%s)+?', '(?:%s){0,2}', '(?:%s|b)*?', '(%s){1,2}']
TEXTS = ['', 'a', 'xa', 'xaxaxa', 'xaaxaab', 'aabab', 'bxabxaabz', 'abaabxa\nxa', 'xaxaaaxaz', 'aaaaaaz',
         'xabxabxab', 'bbabbaxxa']


def shapes():
    return itertools.product(LOOPS, GROUPS, FIRST, INNER, LAST, LOOPS, AFTER)


def pattern(shape):
    outer, group, first, inner, last, loop, after = shape
    return group % (first + inner + loop + last) + outer + after


def cases(count, seed):
    r = random.Random(seed)
    total = sum(1 for _ in shapes())
    keep = min(1.0, count / total)
    for shape in shapes():
        if keep < 1.0 and r.random() >= keep:
            continue
        pat = pattern(shape)
        if r.random() < 0.15:
            pat = r.choice(THIRD) % pattern(shape[:6] + ('',)) + shape[6]
        copt = search_diff.CAPTURE_GROUP
        if r.random() < 0.05:
            copt |= r.choice([search_diff.IGNORECASE, search_diff.FIND_LONGEST,
                              search_diff.FIND_NOT_EMPTY, search_diff.WHOLE_STRING])
        for text in r.sample(TEXTS, 3):
            retm = r.choice([100000] * 9 + [r.randint(0, 60)])
            mode = r.choice([0] * 9 + [1, 2, 3])
            yield 'utf8', copt, 0, retm, 0, 0, mode, pat.encode(), text.encode()


if __name__ == '__main__':
    if not any(a.startswith('--count') for a in sys.argv):
        sys.argv += ['--count', str(10 ** 9)]
    search_diff.cases = cases
    search_diff.main()
