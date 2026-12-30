#!/usr/bin/env python3
"""As search_diff.py, for loops with a count that is raised while a choice made before it is open: `(xa??){2}`."""
import random

import search_diff as sd

TAKES = ['x', 'x', 'y', '[xy]', 'xy', 'é', '.', '\\w', '(x)', '(?:x|y)', '(?:x|yy|z)', '(y|x)', '(?>x+)', '[^a]']
MAY = ['(?:\\B| )', '(?:\\B| |a)', 'a??', 'a??', 'a*?', 'a?', 'a*', 'a+?', '(a)??', '(a)?', '(a)*?', '(?:a|b)??', '(?:a|b|)', '(?:|a)', '(|a)', '(?:ab)??', '(?:ab)*?', '(?>a?)', '(?=a)', '(?!a)',
       'a{0,2}?', 'a{0,2}', 'a{1,2}?', 'é??', '[ab]*?', '(?:b(a)?)?', '(?:b(a)??)??', '\\b', '(?<=x)', '(?:a??|b)', '']
# C writes a short loop with a small count out
COUNT = ['{2}', '{3}', '{4}', '{4}', '{5}', '{7}', '{3,5}', '{4,}', '{1,3}', '{2,3}', '{2,}', '{0,2}', '{1,2}', '{0,3}', '{2}?', '{1,3}?', '{2,}+', '{4,6}']
END = ['\\z', '$', 'b', '', '\\Z', 'a', '(?=b)', '(?!a)', 'x', '\\1', '\\b', 'y?$', '(?:b|$)', '(b)?\\z']


def loop(r, d):
    s = ''.join(r.choice(TAKES) if r.random() < 0.9 else '' for _ in range(r.choice([1, 1, 1, 2])))
    s += ''.join(r.choice(MAY) for _ in range(r.choice([1, 1, 2, 3])))
    if d and r.random() < 0.4:
        s = r.choice([s, '']) + loop(r, d - 1) + r.choice(['', '', r.choice(MAY)])
    if r.random() < 0.15:
        s += '|' + r.choice(TAKES) + r.choice(MAY)
    return r.choice(['(?:', '(?:', '(', '(?>']) + s + ')' + r.choice(COUNT + ['*', '+', '?'] * (d == 0 or 1))


def cases(count, seed):
    r = random.Random(seed)
    for _ in range(count):
        pat = r.choice(['', '', '', '(y)?', '\\A', '^', '(?:y|z)??', '(?=x)']) + loop(r, r.choice([0, 1, 1, 2])) + r.choice(END)
        for _ in range(4):
            s = ''.join(r.choice(['x', 'xa', 'xa', 'xb', 'xaa', 'xab', 'y', 'ya', 'a', 'é', 'xy', 'xba', 'x ', 'xx ', '\n']) for _ in range(r.choice([1, 2, 3, 3, 4, 5, 6, 9, 12])))
            b = (r.choice(['', '', 'z', 'a']) + s + r.choice(['', '', 'b', 'a', '\n', 'x'])).encode()
            if r.random() < 0.03:
                i = r.randint(0, len(b))
                b = b[:i] + r.choice([b'\xe3', b'\xc3', b'\xff']) + b[i:]
            yield ('ascii' if r.random() < 0.05 else 'utf8', sd.CAPTURE_GROUP, 0, r.choice([0, 100000, 100000, 20000, 12]), 0, r.choice([0] * 9 + [40]), 0, pat.encode(), b)


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
