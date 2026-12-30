#!/usr/bin/env python3
"""As search_diff.py, for loops over a class or something in brackets, `\\((?:[^()]|\\g<0>)*\\)`, called or not, and choices whose
second way needs one byte: what the light matcher takes in one go, and the ways that it does not note as they fail at once."""
import random

import search_diff as sd

PAIRS = ['()', '()', '()', 'ab', '<>', 'ax', '""']
TEXT = ['a', 'b', 'x', ' ', 'é', '-', 'ab', '\n', '1']


def esc(c):
    return '\\' + c if c in '().' else c


def pattern(r):
    o, c = r.choice(PAIRS)
    O, C = esc(o), esc(c)
    group = r.random() < 0.5
    name = '1' if group else '0'
    cls = r.choice(['[^%s%s]' % (o, c)] * 4 + ['[^%s]' % c, '[^%s]' % o, '[^%s%sx]' % (o, c), '\\w', '[a-z]', '[^%s%s]+' % (o, c), '[^%s%s]++' % (o, c), '.', 'x', 'é', '[^%s%sé]' % (o, c),
                                              '[^%s%s]?' % (o, c), '(?:x|%s)' % O, '(x)', '[ -~]'])
    other = r.choice(['\\g<%s>' % name] * 5 + ['%s(?:%s)*%s' % (O, cls, C), O, O + 'x', O + '(?!x)', O + O, '(%s)' % O, '(%s)%s' % (O, C), '%s\\b' % O, 'x\\g<%s>' % name])
    ways = [cls, other]
    if r.random() < 0.2:
        ways.reverse()
    if r.random() < 0.2:
        ways.insert(r.randint(0, 2), r.choice(['x', 'ab', '\\b', '(?=x)a', '(?!x)', '(?>a+)', 'a++', '', C + 'x']))
    body = '(?:%s)%s' % ('|'.join(ways), r.choice(['*', '*', '*', '*', '+', '*?', '?', '++', '{0,3}', '{2,}', '{4}']))
    p = O + body + r.choice([C] * 8 + [C + 'x', C + C, C + '?', '(%s)' % C, '', '(?=%s)' % C, '$', '(?:%s|$)' % C])
    if group:
        p = r.choice(['(%s)', '(%s)', '(?>(%s))', '(%s)\\1', '(%s)+', '(%s)?x', '(?=(%s))', '(?:(%s)|x)+', '(%s)\\b']) % p
    elif r.random() < 0.1:
        p = '(?:%s|x)+' % p
    if 'g<' not in p and r.random() < 0.5:
        p = p.replace(')', ')', 1)
    return r.choice([''] * 6 + ['\\A', 'x', '^', '(?<=a)']) + p + r.choice([''] * 6 + ['x', '\\z', 'a?']), o, c


def text(r, o, c, d):
    s = ''
    for _ in range(r.choice([0, 1, 1, 2, 3, 5, 8])):
        x = r.random()
        if d and x < 0.35:
            s += o + text(r, o, c, d - 1) + (c if r.random() < 0.9 else '')
        elif x < 0.42:
            s += r.choice([o, c])
        else:
            s += r.choice(TEXT) * r.choice([1, 1, 2, 5])
    return s


def cases(count, seed):
    r = random.Random(seed)
    for _ in range(count):
        p, o, c = pattern(r)
        for _ in range(3):
            if r.random() < 0.05:
                n = r.randint(15, 24)
                s = o * n + text(r, o, c, 1) + c * r.choice([n, n, n - 1])
            else:
                s = text(r, o, c, r.choice([1, 3, 5])) + o + text(r, o, c, 2) + c
            b = s.encode()[:200]
            if r.random() < 0.04:
                i = r.randint(0, len(b))
                b = b[:i] + r.choice([b'\xe3', b'\xc3', b'\xff']) + b[i:]
            yield ('ascii' if r.random() < 0.05 else 'utf8', sd.CAPTURE_GROUP, 0, r.choice([20000, 20000, 100000, 60, 200, 1000]), 0, r.choice([0] * 6 + [20, 60, 163, 170, 200, 330]), 0, p.encode(), b)


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
