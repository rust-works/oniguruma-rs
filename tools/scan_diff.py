#!/usr/bin/env python3
"""As search_diff.py, for what looks at many bytes at a time: possessive loops and searches for a
byte of a set, over long runs with other and malformed characters between them.

    tools/scan_diff.py [--count N] [--seed S] [--shared] [--show N]
"""
import random

import search_diff

BODIES = ['a', 'z', 'é', 'あ', '\\xc3', '[a-z]', '[^a-z]', '[^,]', '[^é]', '[a-zé]', '[^a-zé]',
          '\\w', '\\W', '\\d', '\\D', '\\s', '\\S', '.', '(?m:.)', '\\h', '[\\x00-\\x7f]',
          '[^\\x00-\\x7f]', '[ab]', '[^\\n]', '\\p{Alpha}', '[\\w\\s]', '[\\x80-\\xff]',
          '(?W:\\w)', '(?i:k)', '[@#%.]']
SETS = ['[@#%]', '[ab]', 'é|0', 'é|あ', '[é,]', '[^a-z.]', '(?i)k', '(?i)ss', '(?i:ab)c', '@|#',
        '[0-9]+[a-f]', '.[@#]', '..é|..0', '[a-z]{2}[@#]', '\\d\\w', '[\\x80-\\xff]', '\\W',
        'あ|い|漢', '(?:^|x)[@#]', '[,;]$', '(?<=a)[@#]', 'x*[@#]']
POSSESSIVE = ['*+', '++', '*+', '++']
REPEATS = POSSESSIVE + ['{2,}+', '*', '+', '?+']
FILLERS = [c.encode() for c in 'aaazk..0_ ']
# around the blocks of 8, 16 and 32 bytes
RUNS = [0, 1, 3, 7, 14, 15, 16, 17, 18, 30, 31, 32, 33, 34, 47, 48, 49, 63, 64, 65]
OTHERS = [c.encode() for c in '@#,éあ漢\n0xKſ\U0001f600\x7f']
MALFORMED = [bytes([c]) for c in (0x80, 0xa9, 0xbf, 0xc0, 0xc3, 0xe3, 0xf0, 0xf4, 0xf8, 0xfc,
                                  0xff, 0)] + [b'\xe3\x81', b'\xf0\x9f', b'\xf0\x9f\x98']


def pattern(r):
    if r.random() < 0.45:
        return r.choice(SETS) + r.choice(['', '', r.choice(POSSESSIVE), r.choice(BODIES)])
    body = r.choice(BODIES)
    before = r.choice(['', '', '', '(', '(?:', '(?>', 'x', '(?<=a)', '\\b', '[ab]'])
    pat = before + body + r.choice(REPEATS)
    if before in ('(', '(?:', '(?>'):
        pat += ')' + r.choice(['', '*', '++'])
    pat += r.choice(['', '', '', body, r.choice(BODIES), '$', ',', '\\z', '\\K.', '(?!a)'])
    if r.random() < 0.15:
        pat += '|' + r.choice(BODIES) + r.choice(REPEATS)
    return pat


def subject(r):
    s = b''
    malformed = r.random() < 0.6
    for _ in range(r.randint(1, 5)):
        s += r.choice(FILLERS) * r.choice(RUNS)
        for _ in range(r.randint(0, 3)):
            s += r.choice(MALFORMED if malformed and r.random() < 0.6 else OTHERS)
    return s[:260]


def cases(count, seed):
    r = random.Random(seed)
    for _ in range(count):
        pat = pattern(r).encode()
        enc = 'ascii' if r.random() < 0.12 else 'utf8'
        copt = search_diff.CAPTURE_GROUP
        for o in (search_diff.IGNORECASE, search_diff.EXTEND, search_diff.MULTILINE,
                  search_diff.SINGLELINE, search_diff.FIND_LONGEST, search_diff.FIND_NOT_EMPTY):
            if r.random() < 0.06:
                copt |= o
        if r.random() < 0.12:
            # IS_ASCII options: ignore case, word, digit, space, posix
            copt |= 1 << r.choice([15, 16, 17, 18, 19])
        sopt = 0
        if r.random() < 0.08:
            sopt = r.choice([search_diff.NOTBOL, search_diff.NOTEOL, search_diff.VALIDITY,
                             search_diff.NOT_BEGIN_STRING, search_diff.NOT_END_STRING,
                             search_diff.NOT_BEGIN_POSITION, search_diff.WHOLE_STRING])
        for _ in range(3):
            retm = r.choice([0, 1, 2, 15, 16, 17, 33, 100] + [2000] * 16)
            rets = r.choice([1, 10, 40, 100, 1000] + [20000] * 4 + [0] * 16)
            if not retm and not rets:
                retm = 2000  # with no limit at all, C can go on for ever
            stack = r.choice([0] * 10 + [1, 2, 5, 16, 17, 18, 33, 34, 50, 160, 161, 320])
            mode = r.choice([0] * 6 + [1, 2, 3])
            yield enc, copt, sopt, retm, rets, stack, mode, pat, subject(r)


if __name__ == '__main__':
    search_diff.cases = cases
    search_diff.main()
