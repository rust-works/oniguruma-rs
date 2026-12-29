#!/usr/bin/env python3
"""As search_diff.py, for the attempts that can be passed over as they cannot match: patterns with
an anchor or a least length, whose attempts near the end or after one that fails still take
retries, with limits about as low as passing over them allows.

    tools/edge_diff.py [--count N] [--seed S] [--shared] [--show N]
"""
import random

import search_diff as sd

ONE = ['a', 'b', '[ab]', '(?:a|b)', '\\w', '[^x]', '.', '(a|b)', 'é', '\\d', '[a-c]', '(?:ab|a)']
MANY = ['', '', '+', '*', '+?', '*?', '?', '??', '{2}', '{1,3}', '{2,}']
ROUND = ['(?:%s)+', '(?:%s){3}', '(?:%s){2,4}', '(%s)*', '(?:%s)*?', '%s', '%s', '(?:%s|x)+', '(?:%s){2,}?']
END = ['\\z', '\\z', '\\Z', '$', '(?!.)', 'b\\z', 'c\\Z', 'c', 'x', '1$', '\\b\\z', '\\n\\z', '(?=c)', '']
START = ['', '', '', '', '[^x]?', 'x?', '^', '\\b', '(?<=x)', '(?<!a)', '.*', '.{2}', '\\G']


def pattern(r):
    if r.random() < 0.5:
        # Many ways to share out what is just too short for all the rounds: where the anchor says
        # that no match can start, an attempt takes long.
        body = r.choice(['', '[^x]?', 'x?', '(?:x|)']) + '%s%s' % (
            r.choice(['(?:a|b)', '[ab]', '(a|b)', '\\w', '[a-c]']) + r.choice(['+?', '+', '??', '*', '?']),
            r.choice(['(?:a|b)', '[ab]', '(a|b)']) + r.choice(['+', '+?']))
        n = r.choice(['{2}', '{3}', '{3}', '{4}', '{3,5}', '{2,}'])
        return r.choice(['', '', '', '[^x]?', 'x?', '(x)?']) + '(?:%s)%s' % (body, n) + r.choice(END[:6])
    body = ''.join(r.choice(ONE) + r.choice(MANY) for _ in range(r.choice([1, 2, 2, 3])))
    return r.choice(START) + r.choice(ROUND) % body + r.choice(END)


def subject(r):
    if r.random() < 0.5:
        s = ''.join(r.choice(['x', 'x', 'xx', 'a', 'ab', 'é']) for _ in range(r.randint(0, 5))) + r.choice(['x', 'xx', ''])
        s += ''.join(r.choice('ab') for _ in range(r.randint(3, 9))) + r.choice(['', '', '', '', '\n'])
        b = s.encode()
        if r.random() < 0.25:
            # a character of more bytes, or a part of one, about where the range ends
            i = max(0, len(b) - r.randint(0, 9))
            b = b[:i] + r.choice(['é'.encode(), 'あ'.encode(), b'\xe3', b'\x80', b'\xc3', b'\xf0\x9f']) + b[i:]
        return b
    unit = r.choice(['ab', 'aab', 'abx', 'aabbx', 'abé', 'ab1', 'abc'])
    s = ''.join(r.choice(unit) for _ in range(r.choice([2, 5, 8, 10, 12, 16, 24])))
    s = r.choice(['', '', 'x', 'xx', 'xxaxx', 'é']) + s + r.choice(['', '', '', '\n', 'c', 'x', '1', 'c\n'])
    b = s.encode()
    if r.random() < 0.08:
        i = r.randint(0, len(b))
        b = b[:i] + r.choice([b'\xe3', b'\x80', b'\xc3']) + b[i:]
    return b


def cases(count, seed):
    r = random.Random(seed)
    for _ in range(count):
        pat = pattern(r).encode()
        copt = sd.CAPTURE_GROUP
        if r.random() < 0.15:
            copt |= r.choice([sd.FIND_LONGEST, sd.IGNORECASE, sd.MULTILINE, sd.SINGLELINE,
                              sd.FIND_NOT_EMPTY, sd.NOT_END_STRING])
        enc = r.choice(['utf8', 'utf8', 'utf8', 'ascii'])
        for _ in range(3):
            retm = r.choice([r.randint(1, 80)] + [r.randint(81, 130)] * 5 + [r.randint(130, 700)] * 4)
            stack = r.choice([0] * 9 + [r.randint(60, 200)])
            mode = r.choice([0] * 9 + [1, 3])
            yield enc, copt, 0, retm, 0, stack, mode, pat, subject(r)


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
