#!/usr/bin/env python3
"""As search_diff.py, for match-stack limits around the sizes at which the stack grows, and for
text that is not valid UTF-8 where a character reaches over the next one. All cases are fixed.

    tools/stack_diff.py [--shared] [--show N]
"""
import search_diff

LOOPS = [('b*+', 'b', ''), ('b++', 'b', ''), ('[bc]*+', 'b', ''), ('[^a]*+', 'b', ''),
         ('\\w*+', 'b', ''), ('[bé]*+', 'b', ''), ('c*b', 'c', 'b'),
         # greedy, where one entry stands for many of C: kept, popped, cut and popped to a mark
         ('b*', 'b', ''), ('[bc]*b', 'b', ''), ('.*', 'b', ''), ('.*[bc]c', 'b', 'c'),
         ('(?s:.)*b?', 'b', ''), ('.*', 'あ', ''), ('[^a]*b?', 'é', 'b'), ('(?>b*b)b*c', 'b', 'c'),
         ('(?=.*b).*c', 'b', 'c'), ('(?!.*c)b*b?', 'b', ''), ('(?:[bc]*c)*.', 'bbbbbbbbbbbbbbbbbbbbc', '')]
PATTERNS = ['[ab]', 'é|0', '[@#%.]', '.[ab]', '..[ab]', '^[ab]', '[ab]$', '(?=[ab]).', '[^,]*+',
            '\\w*+', '[a-zé]*+', '(?~[^,]*+b)', '(?<n>[a-z]*+)\\g<n>', '(?:x*+|y)*z', '[a-z]*+1',
            '[\\x80-\\xff]*+', '[^a]*+', '(?<=a|[a-z]{2}).']
MALFORMED = [b'\xe3', b'\xf0', b'\xc3', b'\x80', b'\xf5', b'\xff', b'\xe3\xe3a', b'\xf0aaa',
             b'\xc3a', b'\xe3\x81', b'\xf0\x9f\x98']


def cases(_count, _seed):
    copt = search_diff.CAPTURE_GROUP
    # The stack has 160 entries at first and doubles. Each `a?` leaves one on it. With many
    # groups the C does not begin with a stack of its own frame.
    for n in [*range(155, 164), *range(315, 324), 639]:
        for loop, char, tail in LOOPS:
            for rounds in (0, 1, 2, 40, 200):
                for limit in (0, 1, 100, 159, 160, 161, 200, 319, 320, 321, 640):
                    for groups in ('', '()' * 25):
                        pat = groups + 'a?' * n + loop
                        s = 'a' * n + char * rounds + tail
                        yield 'utf8', copt, 0, 100000, 0, limit, 0, pat.encode(), s.encode()
    for pat in PATTERNS:
        for bad in MALFORMED:
            for enc in ('utf8', 'ascii'):
                for n in (1, 5, 6, 7, 8, 9, 33):
                    for s in (bad * n + b'a', b'x' * n + bad, b'q' * (15 + n) + bad + b'a@',
                              b'.' * n + bad * 3 + b'a'):
                        for retries in (0, 1, 2, 3, 2000):
                            yield enc, copt, 0, retries, 20000, 0, 0, pat.encode(), s


if __name__ == '__main__':
    search_diff.cases = cases
    search_diff.main()
