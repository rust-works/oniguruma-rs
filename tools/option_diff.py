#!/usr/bin/env python3
"""As search_diff.py, with every option, one or many at a time, where a pattern is compiled, where
it is searched with, and in both; on patterns that anchor, look behind and end in a literal, and
on those of the other comparisons.

    tools/option_diff.py [--count N] [--seed S] [--shared] [--show N]
"""
import random
import re

import scan_diff
import search_diff as sd

# What the options are about: the ends of the text and of lines, and the start of the search.
HOLD_IN_BOTH = [sd.NOTBOL, sd.NOTEOL, sd.VALIDITY, sd.NOT_BEGIN_STRING, sd.NOT_END_STRING,
                sd.NOT_BEGIN_POSITION, sd.WHOLE_STRING, sd.FIND_LONGEST, sd.FIND_NOT_EMPTY]
NEGATE_SINGLELINE, DONT_CAPTURE_GROUP = 1 << 6, 1 << 7
COMPILE = [sd.IGNORECASE, sd.EXTEND, sd.MULTILINE, sd.SINGLELINE, NEGATE_SINGLELINE,
           DONT_CAPTURE_GROUP] + [1 << n for n in range(15, 22)]

BEFORE = ['^', '\\A', '\\G', '\\b', '\\B', '(?<=a)', '(?<!a)', '(?<=^)', '(?<=\\G)', '(?<=\\A|a)',
          '(?<=a|bc)', '(?<!\\G)', '(?<=[^,])', '(?<=é)', '(?<=.)', '(?=a)', '(?!a)', '(?:^|a)',
          '(?:\\G|x)', '(?:\\A|,)', '\\n^', '.*', '(?s:.*)', 'a*', '\\w+', '[^,]*+', '\\K', '\\y', '']
AFTER = ['$', '\\z', '\\Z', '\\b', '\\B', '(?=$)', '(?=\\z)', '(?!\\z)', '(?!\\Z)', '(?<=a)$', '(?:$|a)',
         '(?:\\z|,)', '(?:\\Z|x)', '$\\n', '\\n\\z', '\\n?\\Z', '\\n*$', '.*', '.*$', 'a*\\z', '\\w*$', '\\K$',
         '\\G', '\\y', '']
MIDDLE = ['a', 'ab', 'abc', 'needle', 'é', 'あ', 'aé', '漢字', '\\n', 'a\\n', '[ab]', '[^a]', '[a-zé]', '.',
          '\\w', '\\d+', '[a-z]+', '[^,]*', 'a|b', 'ab|cd|ef', '(a)', '(a)|b', '(ab)+', '(a|b)*', 'a?',
          'a{2}', '(?i:ab)', '(?i:ss)', '(?i:k)', '(?>a+)', '(a)\\1', '(a)\\1*', '(a+)\\1*', '(ab?)\\1+', '(a)(b)?\\1*', '(a|ab)\\1*?', '(é)\\1*', '(a*)\\1*b', '(?i:(a)\\1*)', '\\x80', '\\xe3', '']


def pattern(r):
    x = r.random()
    if x < 0.6:
        if r.random() < 0.25:
            # nothing but a literal and an anchor, which have ways of their own through the search
            lit = r.choice(['a', 'b', 'ab', 'abc', 'needle', 'é', 'あ', 'aé', '漢字', 'a' * 17, '(ab)', '(a)b'])
            return r.choice(['', '', '^', '\\A', '\\G', '\\b', '.*', 'a?']) + lit + r.choice(
                ['', '$', '\\z', '\\Z', '\\b', '$'])

        def one():
            return ((r.choice(BEFORE) if r.random() < 0.5 else '') + r.choice(MIDDLE)
                    + (r.choice(MIDDLE) if r.random() < 0.3 else '')
                    + (r.choice(AFTER) if r.random() < 0.7 else ''))
        pat = one()
        if r.random() < 0.2:
            pat += '|' + one()
        if r.random() < 0.15:
            pat = r.choice(['(%s)', '(?:%s)+', '(%s)?', '(?>%s)', '(?m)%s', '(?s)%s', '(?-s)%s']) % pat
        return pat
    if x < 0.8:
        return scan_diff.pattern(r)
    return sd.pattern(r)


PIECES = [c.encode() for c in ('a', 'a', 'b', 'ab', 'abc', 'needle', 'é', 'あ', '漢字', '\n', '\n', ',',
                               ' ', '1', 'x', 'k', 'ss', 'cd', 'K', 'A' * 15, 'a' * 16, 'z' * 33)]


def literals(pat):
    """What the pattern looks for, more or less: a text without it says little."""
    s = pat.decode('utf-8', 'replace')
    s = re.sub(r'\\[xpP]\{[^}]*\}|\\x..|\\.|\(\?<?[^)a-z]?|\[[^\]]*\]|\{[^}]*\}', '|', s)
    return [w.encode() for w in re.findall(r'[\w,@ ]+', s)] or [b'a']


def subject(r, pat):
    x = r.random()
    if x < 0.6:
        lits = literals(pat)
        filler = [b'', b'', b'', b'a', b'b', b'x', b'\n', b',', b' ', 'é'.encode(), 'あ'.encode(),
                  b'x' * 17, r.choice(scan_diff.MALFORMED)]
        return b''.join(r.choice(filler) + r.choice(lits) for _ in range(r.choice([1, 1, 2, 3, 5]))
                        ) + r.choice([b'', b'', b'', b'\n', b'\n', b'\n\n', r.choice(filler)])
    if x < 0.7:
        return scan_diff.subject(r)
    if x < 0.75:
        return sd.subject(r, pat)
    pieces = PIECES + (scan_diff.MALFORMED if r.random() < 0.25 else [])
    return b''.join(r.choice(pieces) for _ in range(r.choice([0, 1, 1, 2, 2, 3, 4, 6, 9])))


def some(r, options):
    """None, one or a few of them."""
    n = r.choice([0, 1, 1, 1, 2, 2, 3])
    bits = 0
    for o in r.sample(options, n):
        bits |= o
    return bits


def cases(count, seed):
    r = random.Random(seed)
    for _ in range(count):
        pat = pattern(r).encode()
        enc = 'ascii' if r.random() < 0.1 else 'utf8'
        copt = 0 if r.random() < 0.1 else sd.CAPTURE_GROUP
        if r.random() < 0.5:
            copt |= some(r, HOLD_IN_BOTH)
        if r.random() < 0.3:
            copt |= some(r, COMPILE)
        for _ in range(3):
            sopt = some(r, HOLD_IN_BOTH) if r.random() < 0.4 else 0
            retm = r.choice([0, 1, 2, 3, 5, 17, 100] + [2000] * 20)
            # none in most: with one, the port leaves all to the matcher that works as C's does
            rets = r.choice([1, 2, 10, 100] + [20000] * 4 + [0] * 20)
            if not retm and not rets:
                retm = 2000  # with no limit at all, C can go on for ever
            stack = r.choice([0] * 14 + [1, 2, 17, 50, 159, 160, 161, 200, 320])
            mode = r.choice([0] * 5 + [1, 2, 3])
            yield enc, copt, sopt, retm, rets, stack, mode, pat, subject(r, pat)


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
