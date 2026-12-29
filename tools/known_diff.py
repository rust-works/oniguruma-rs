#!/usr/bin/env python3
"""As search_diff.py, for attempts that go back so often that it pays to remember what has failed:
loops in loops that can share out a run in many ways, on runs too short for the retry limit, about
as long as it allows, and longer.

    tools/known_diff.py [--count N] [--seed S] [--shared] [--show N]
"""
import random

import search_diff as sd

ONE = ['a', 'a', '[ab]', '\\w', '.', '[^,]', '(?:a|b)', '(?:a|ab)', '(?:a|aa)', 'a?', 'é', '[aé]', '\\d', '(a)',
       '(a|aa)', '(?:a|b|ab)']
MANY = ['*', '+', '+', '*', '{1,}', '*?', '+?', '{0,3}', '{2,}', '?', '++']
AROUND = ['(?:%s)', '(%s)', '(?:%s)', '(?:%s,?)', '(?:%s|b)', '(?:b|%s)', '(%s|c)', '(?:%s\\b)', '(?:,?%s)',
          '(?>%s)', '(?=%s)a', '(?:%s(?=.))', '(?:\\K%s)', '(?:%s|)']
# Loops of a back reference, which have a way of their own.
BACK = ['(%s)\\1*', '(%s)\\1+', '(%s)\\1*?', '(%s)\\1*+', '(%s)b?(?:\\1)*', '(%s)(?:\\1b)*', '(%s)(\\1)*',
        '(%s)\\1{0,3}']
END = ['b', 'c', '$', '\\z', ',', 'x', '[xy]', '(?:c|x)', '(c)?x', '\\bx', '', '(?=x)', '(?!a)x', 'b$', '\\1x']


def pattern(r):
    if r.random() < 0.2:
        body = r.choice(ONE + ['a+', 'ab?', 'a|ab', '[ab]+?', 'a*', 'aé', ''])
        return r.choice(['', '', 'x', '.*?', '^']) + r.choice(BACK) % body + r.choice(END)
    p = r.choice(ONE) + r.choice(MANY)
    for _ in range(r.choice([1, 1, 1, 2])):
        if r.random() < 0.3:
            p += r.choice(ONE) + r.choice(MANY)
        p = r.choice(AROUND) % p + r.choice(MANY)
    p = r.choice(['', '', '', '^', '\\A', 'x', '(x)?', '\\w', 'a*']) + p + r.choice(END)
    if r.random() < 0.15:
        p += '|' + r.choice(['aab', 'x', 'a+c', '(a+)+y', ''])
    return p


def subject(r):
    unit = r.choice([['a'], ['a'], ['a'], ['a', 'b'], ['ab'], ['é'], ['a', 'é'], ['1'], ['a', ','], ['aa', 'b']])
    s = ''.join(r.choice(unit) for _ in range(r.choice([3, 5, 7, 8, 9, 10, 11, 12, 14, 18, 24, 40])))
    s = r.choice(['', '', 'x', 'b', ',']) + s + r.choice(['', '!', 'c', 'x', 'b', ',', '\n', '!x', ',ax', '\nac'])
    if r.random() < 0.2:
        s += r.choice(['aac', 'aaaaaaax', s])
    b = s.encode()
    if r.random() < 0.1:
        i = r.randint(0, len(b))
        b = b[:i] + r.choice([b'\xe3', b'\x80', b'\xf0\x9f', b'\xff']) + b[i:]
    return b


def cases(count, seed):
    r = random.Random(seed)
    for _ in range(count):
        pat = pattern(r).encode()
        copt = sd.CAPTURE_GROUP
        if r.random() < 0.2:
            copt |= r.choice([sd.FIND_LONGEST, sd.FIND_LONGEST, sd.IGNORECASE, sd.MULTILINE,
                              sd.FIND_NOT_EMPTY, sd.WHOLE_STRING, sd.NOTEOL])
        enc = r.choice(['utf8', 'utf8', 'ascii'])
        for _ in range(3):
            retm = r.choice([100, 101, 200, 300, 1000] + [r.randint(50, 6000)] * 5 + [6000] * 8)
            stack = r.choice([0] * 14 + [17, 50, 100, 159, 160, 161, 320])
            mode = r.choice([0] * 12 + [1, 3])
            yield enc, copt, 0, retm, r.choice([0] * 12 + [500]), stack, mode, pat, subject(r)


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
