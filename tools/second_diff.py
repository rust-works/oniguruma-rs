#!/usr/bin/env python3
"""As search_diff.py, for a loop, one character of any kind after it, and something after that. On the way back through the loop
the port passes over the places after whose first character what comes next cannot go on (`Follow::then`)."""
import random

import search_diff as sd

BODY = ['.', '.', '.', '(?m:.)', '\\w', '\\S', '[^b]', '[^,]', '[ab]', '[a-zé]', '\\D', 'a', '[^é]', '\\W', '[\\x80-\\x{ffff}]', '\\xE3', '\\xC3', '(?:a|é)', '\\p{L}',
        '\\h', '[\\xC3\\xA9]', '(?a:\\W)', '\\X']
LOOP = ['*', '*', '*', '+', '+', '{2,}', '{1,30}', '{0,5}', '{3,9}', '*?', '+?', '*+', '?']
ONE = ['.', '.', '(?m:.)', '\\w', '\\W', '\\S', '\\s', 'a', 'é', 'あ', '[ab]', '[^b]', '[^é]', '[a-zé]', '[あ-ん]', '\\xE3', '\\xC3', '\\x81', '[\\xC3a]', '\\xC3\\xA9', '\\d',
       '(?a:\\w)', '(?a:\\W)', '(?i:a)', '\\X', '\\R', 'a|b', '\\K.', '\\b.', '.\\b', '(?=a).', '[a&&[^b]]', '\\p{L}', '']
THEN = ['b', 'b', ',', '1', 'é', 'あ', '\\xA9', '\\xE3', '\\x81\\x82', '\\d', '[b1]', '$', '\\z', '\\Z', '\\b', '\\B', '^', '(?=b)', '(?!b)', '(?<=a)b', 'bc', '(?:b|,)', 'b?1',
        'b*1', '(b)', '(b)\\1', '(?=(?>(?=b)))', '(?=(?>(?=(?>b))))', '(?=b).', '(?>b)', '(b)?1', '(?:b|c)1', '(?>b|bc)1', '\\1', '\\Kb', '.1', '.*1', 'a{2}b', '(?m:$)', '\\n', '', '(?!)', '\\G', '(?i:B)']
TEXT = [b'a', b'a', b'aa', b'b', b'ab', b'c', b'1', b',', b'a1', b'\n', b' ', 'é'.encode(), 'é'.encode(), 'あ'.encode(), 'éb'.encode(), 'あ1'.encode(),
        '\U0001f600'.encode(), b'aaaaaaaaaaaa', 'ééééé'.encode()]
RAW = [b'\xe3', b'\xc3', b'\xa9', b'\x81', b'\xf0', b'\xff', b'\xe3\x81', b'\xc0\x80', b'\xed\xa0\x80', b'\xf5\x80', b'\xc3\xc3\xc3', b'\xe3\xe3\xe3\xe3']


def pattern(r):
    a, one, b = r.choice(BODY) + r.choice(LOOP), r.choice(ONE), r.choice(THEN)
    if '|' in one:
        one = '(?:%s)' % one
    a = r.choice(['%s'] * 5 + ['(%s)', '(%s)', '((%s))', '(?:%s)', '(?:%s)*', '(?:x|%s)', '(?>%s)', '(%s)*', '(?:%s){2}', '(?=%s)', '(a%s)']) % a
    one = r.choice(['%s'] * 6 + ['(%s)', '(?:%s)', '(?>%s)', '(?=%s)', '%s?', '%s{2}']) % one
    p = r.choice([a + one + b] * 6 + ['(%s)%s' % (a + one, b), '%s(%s)' % (a, one + b), '(?:%s)+' % (a + one + b), '(?<n>%s\\g<n>?)%s' % (one, b), '(%s)\\1%s' % (a, one + b)])
    if r.random() < 0.6:
        p += '|' + r.choice(['.\\S', '.', 'a', '(a)', '', r.choice(BODY) + '+' + r.choice(ONE).replace('|', '') + r.choice(THEN)])
    return r.choice([''] * 6 + ['^', '\\A', '(?<=a)', '\\b', '(b)?', 'x?']) + p


def cases(count, seed):
    r = random.Random(seed)
    for _ in range(count):
        pat = pattern(r)
        opt = sd.CAPTURE_GROUP
        for b in (1, 4, 16):
            if r.random() < 0.05:
                opt |= b
        for _ in range(3):
            few = r.sample(TEXT, r.randint(1, 6))
            bad = r.choice([0, 0, 0, 0.1, 0.3, 1])
            s = b''.join(r.choice(RAW) if r.random() < bad else r.choice(few) for _ in range(r.choice([0, 1, 2, 4, 8, 14, 25, 60])))[:300]
            if r.random() < 0.4:
                # one place that can do, far away
                rare = lambda: r.choice(['', '', 'b', 'ab', 'éb', 'a1', '~b', ',', 'bb', 'aé', 'aあ', ',1']).encode()
                s = rare() + r.choice([b'a', b'ac', 'é'.encode(), 'aé'.encode(), 'あ'.encode(), b'c', 'cあ'.encode()]) * r.randint(5, 60) + rare()
            stack = r.choice([0] * 7 + [5, 40, 160, 161, 320, 400])
            if r.random() < 0.2:
                # the stack is full, or has to grow, about where the loop ends
                n = r.choice([160, 320, 320])
                s = r.choice([b'a', b'a', 'é'.encode(), 'あ'.encode()]) * (n // r.choice([1, 1, 1, 2]) - r.randint(0, 9)) + r.choice([b'', b'', b'b', b'ab', b','])
                stack = r.choice([10, n, n, n + r.randint(0, 9), 2 * n])
            sopt = r.choice([sd.NOTEOL, sd.NOT_END_STRING, sd.WHOLE_STRING, sd.FIND_LONGEST, sd.FIND_NOT_EMPTY]) if r.random() < 0.08 else 0
            yield ('ascii' if r.random() < 0.08 else 'utf8', opt, sopt, r.choice([3, 10, 40, 100, 300] + [5000] * 8), r.choice([10, 100, 1000] + [20000] * 2 + [0] * 6),
                   stack, r.choice([0] * 6 + [1, 2, 3]), pat.encode(), s)


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
