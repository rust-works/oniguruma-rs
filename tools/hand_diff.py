#!/usr/bin/env python3
"""As search_diff.py, for searches that change the matcher on the way: the light one gives an attempt up after 50 returns, the
general one goes on, and after some hundred backtracks the light one again, with what has failed remembered."""
import random

import search_diff as sd

BODY = ['a', 'b', '[ab]', '.', '\\w', '[^c]', 'ab', 'é', '(?:a|b)', '(a|b)', '(?:ab|a)', '(a)', '(?m:.)', 'a?b?']
LOOP = ['+', '*', '+', '*', '?', '+?', '*?', '{2,}', '{1,3}', '']
END = ['c', 'c', 'd', 'c', '[cd]', 'c$', 'c\\z', '(c)', '(?=c)', 'cd', 'c?d', '\\Kc', '(?!a)c', 'b\\z', '$']
SEP = [' ', ' ', '\n', ',', 'x', '']


def slow(r):
    """Many ways to fail."""
    x = r.random()
    if x < 0.4:
        a, b = r.choice(BODY), r.choice(BODY)
        return '(?:%s%s|%s%s)%s' % (a, r.choice(LOOP), b, r.choice(LOOP), r.choice(['+', '*', '+', '*?', '{3,}']))
    if x < 0.7:
        return ''.join(r.choice(['%s', '(%s)']) % (r.choice(BODY) + r.choice(['*', '+', '*?', '+'])) for _ in range(r.choice([2, 3, 3, 4])))
    return '(%s%s)%s' % (r.choice(BODY), r.choice(LOOP), r.choice(['+', '*', '+?']))


def high(r):
    """The same with C's stack about as high as it can be before it grows: what has failed is remembered with how high it got."""
    # and how many entries each character leaves
    fill, each = r.choice([('(?:a|b)*', 2), ('(?:a|b)*', 2), ('(a|b)*', 4), ('(?:a|b|c)*', 2)])
    if r.random() < 0.6:
        # it comes to a place with few entries first, and with more later
        body = r.choice(['(?:aa|a)*', '(?:aa|a|b)*', '(?:ab|a|b)*', '(?:aaa|a)*', '(?:aa|a)+', '(?:[ab]a|a|b)*', '(?:(aa)|a)*', '(?:aa|a|b)*b?', '(?:aa|(?:a|b))*', '(?:a+b|a|b)*'])
    else:
        body = slow(r)
    p = fill + '-' + r.choice(['', '', 'x*', '(?:x|y)*']) + body + r.choice(END)
    if r.random() < 0.3:
        p = '(?:%s|z)' % p
    n = r.choice([160, 160, 160, 320]) // each - r.randint(0, 40) // each
    s = ''.join(r.choice('ab') for _ in range(n)) + '-' + 'x' * r.choice([0, 0, 1, 3]) + ''.join(
        r.choice(r.choice(['ab', 'aab', 'a', 'a'])) for _ in range(r.choice([7, 9, 11, 13, 16, 19]))) + r.choice(['', '', 'c', 'd'])
    return p, s.encode()


def cases(count, seed):
    r = random.Random(seed)
    for k in range(count):
        if k % 4 == 1:
            p, s = high(r)
            for _ in range(2):
                s = s[r.randint(0, 3):]
                yield ('utf8', sd.CAPTURE_GROUP, 0, r.choice([50000, 50000, 5000]), 0, r.choice([0] * 7 + [160, 170, 330]), 0, p.encode(), s)
            continue
        p = r.choice([''] * 5 + ['\\b', 'a', '(x)?', '(?<=a)', '\\G', '^', '.*', '\\K', 'a\\K']) + slow(r) + r.choice(END)
        if r.random() < 0.35:
            p += '|' + r.choice(['x', 'xa', '(x)', '', 'b', 'a\\Kb', '.x', '[xy]+', 'a{3}', '(b)\\K'])
        if r.random() < 0.1:
            p += r.choice(['|(e)\\1', '(*FAIL)|a', '(?(1)a|b)'])
        opt = sd.CAPTURE_GROUP | r.choice([0] * 5 + [sd.FIND_LONGEST, sd.FIND_NOT_EMPTY, 1, 4])
        for _ in range(3):
            s = r.choice(SEP).join(''.join(r.choice(r.choice(['ab', 'aab', 'a', 'abé'])) for _ in range(r.choice([2, 6, 9, 11, 13, 16, 30]))) + r.choice(['', '', '', 'c', 'd', 'cd'])
                                   for _ in range(r.choice([1, 2, 3, 5])))
            s = (r.choice(['', '', 'x']) + s + r.choice(['', '', '', 'c', 'x', '\n', 'cd'])).encode()[:150]
            if r.random() < 0.05:
                i = r.randint(0, len(s))
                s = s[:i] + r.choice([b'\xe3', b'\xc3', b'\xff']) + s[i:]
            if r.random() < 0.1:
                # so many entries that the stack grows
                s += b'ab' * r.randint(70, 100) + r.choice([b'', b'c', b'cd'])
            sopt = r.choice([0] * 12 + [sd.NOTEOL, sd.NOT_END_STRING, sd.FIND_LONGEST, sd.FIND_NOT_EMPTY])
            yield ('ascii' if r.random() < 0.06 else 'utf8', opt, sopt, r.choice([50000, 50000, 50000, 5000, 1000, 600, 500, 400, 300, 256, 100]), r.choice([0] * 6 + [1000, 100000]),
                   r.choice([0] * 5 + [20, 60, 160, 165, 200, 320, 400]), r.choice([0] * 6 + [1, 2, 3]), p.encode(), s)


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
