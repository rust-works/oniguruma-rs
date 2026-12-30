#!/usr/bin/env python3
"""As search_diff.py, for patterns that end at the end of the text, `ab?c\\z`, and for those with many places that the optimization finds."""
import random

import search_diff as sd

ATOM = ['a', 'b', 'c', 'x', 'é', 'あ', '.', '.', '\\w', '\\d', '[ab]', '[^a]', '[aé]', '\\s', '\\n', '[^é]', '(?m:.)', '\\R', '(a)', '(b|c)', '(?:a|bc)', '(?:é|a)', '\\b', '(?=a)', '(?!b)', '(?<=a)', '(?<!a)', '(?<=^|b)', '\\X']
COUNT = [''] * 9 + ['?', '?', '*', '+', '{3}', '{4}', '{2,5}', '{3,}', '??', '*?', '+?', '?+', '{0,40}']
END = ['\\z', '\\z', '\\Z', '\\Z', '$', '(?-m:$)', '\\n?\\z', '\\n?\\Z', '(?:\\z|b)', '(?=\\z)', '(?:a|b)\\z', '(?:a\\z|b\\z)', '\\b\\z', '', '', '', '', '\\K\\z', '(\\z)', '\\Z\\n', '(?!a)\\z', '(?!b)', '(?<=a)\\Z', '(?<=a)']
TEXT = ['a', 'a', 'b', 'c', 'x', 'ab', 'abc', 'bca', 'é', 'あ', ' ', '1', '\n', 'aaa', 'bbbb', '\r\n', '\u0085', '\u2028']
RAW = [b'\xe3', b'\xc3', b'\xff', b'\x81', b'\xe3\x81', b'\x80\x80', b'\xf0\x9f', b'\n\x81', b'\n\xff']


def cases(count, seed):
    r = random.Random(seed)
    for _ in range(count):
        p = ''.join(r.choice(ATOM) + r.choice(COUNT) for _ in range(r.choice([1, 1, 2, 2, 3, 4])))
        if r.random() < 0.15:
            p = r.choice(['(?:%s){3}', '(%s)+', '(?:%s)?', '(%s){2,4}', '(?:%s|b)', '(?>%s)']) % p
        if r.random() < 0.3:
            p = r.choice(['a', 'ab', 'abc', '[ab]', 'é', '(a)', '(?<=a)b', '(?<!b)a', '(?<=b)', '^', '\\b']) + p
        p += r.choice(END)
        if r.random() < 0.05:
            p = '(?m)' + p
        for _ in range(4):
            b = ''.join(r.choice(TEXT) for _ in range(r.choice([0, 1, 1, 2, 3, 5, 8, 12, 20]))).encode() + r.choice([b''] * 4 + [b'\n', b'\n', b'\n\n', b'\r\n', b'a\n'])
            for _ in range(r.choice([0] * 9 + [1, 2])):
                i = r.choice([len(b), len(b), r.randint(0, len(b))])
                b = b[:i] + r.choice(RAW) + b[i:]
            options = sd.CAPTURE_GROUP | r.choice([0] * 10 + [sd.SINGLELINE, sd.MULTILINE, sd.FIND_LONGEST, sd.FIND_NOT_EMPTY])
            yield (r.choice(['utf8'] * 8 + ['ascii']), options, r.choice([0] * 14 + [sd.NOTEOL, sd.NOTBOL, sd.NOT_END_STRING, sd.NOT_BEGIN_STRING, sd.WHOLE_STRING, sd.VALIDITY]), r.choice([0, 100000, 20000, 20000, 1000, 100, 12, 5]), 0, r.choice([0] * 8 + [10, 20, 40, 163]), 0, p.encode(), b)


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
