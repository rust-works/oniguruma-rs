#!/usr/bin/env python3
"""As search_diff.py, for calls and recursion, also of the whole pattern, with groups in loops in what is called and
back references after them: where a group starts and which count a loop has depends on the call it is in.

    tools/call_diff.py [--count N] [--seed S] [--shared] [--state] [--primed] [--show N]
"""
import random

import search_diff as sd

ROUNDS = ['+', '+', '+', '*', '+?', '*?', '?', '??', '{2}', '{2}', '{3}', '{1,3}', '{2,}', '{2,3}?', '{1,2}+', '++', '', '']
TAKES = ['a', 'a', 'b', 'b', 'c', 'ab', '[ab]', '[^a]', '.', '\\w', 'a+', 'a*?', 'b?', 'é', '']
INNER = ['(a)', '(b)', '(a|b)', '(b|)', '(?:(a)|b)', '(a+?)', '((a)|b)']
AFTER = ['', '', '', '\\1', '\\1', '\\1', '\\2', '\\1+', '\\1c', '(?i:\\1)', 'c', 'd', '$', '\\z', '\\b', '(?(1)b|c)', '(?=\\1)',
         '(?!\\1)', '(?(2)a|c)', '.*\\1', '\\K\\1']
START = ['', '', '', '', '', '\\A', '\\G', '^', '\\B', 'a?', '[ab]*', '(?=.)', '()', '.??']
AROUND = ['%s', '%s', '%s', '%s', '(?:%s)?', '(?:%s|)', '(%s)?', '(?=%s)', '(?!%s)', '(?>%s)', '(?>%s|b)', '(?<=a)%s',
          '(?:%sc){0,2}', '(?:%s|b){1,2}']


class Pattern:
    def __init__(self, r):
        self.r = r
        self.named = r.random() < 0.4

    def call(self):
        r = self.r
        to = r.choice(['0', '0', '0', '1', '1', '2', '3'] + ['n'] * 6 * self.named)
        return r.choice(AROUND) % ('\\g<%s>%s' % (to, r.choice(['?', '?', '?', '??', '', '', '*', '{0,2}'])))

    def way(self, depth):
        """One way of a group. Most take something before a call, without which it is refused."""
        r = self.r
        s = r.choice(TAKES[:10] if r.random() < 0.8 else TAKES)
        for _ in range(r.choice([0, 0, 1, 1, 1, 2])):
            x = r.random()
            if x < 0.45:
                s += self.call()
            elif x < 0.65:
                s += r.choice(INNER) + r.choice(ROUNDS)
            elif x < 0.80 and depth:
                s += self.group(depth - 1)
            elif x < 0.88:
                s += r.choice(['\\1', '\\2', '\\1?', '(?(1)b|a)', '\\k<n>' if self.named else '\\1'])
            else:
                s += r.choice(TAKES)
        return s

    def group(self, depth, head='('):
        r = self.r
        if head == '(' and r.random() < 0.15:
            head = r.choice(['(?:', '(?>'])
        ways = [self.way(depth) for _ in range(r.choice([1, 2, 2, 2, 3]))]
        r.shuffle(ways)
        return head + '|'.join(ways) + ')' + r.choice(ROUNDS)

    def all(self):
        r = self.r
        s = r.choice(START)
        if self.named:
            s += self.group(1, '(?<n>')
        if not self.named or r.random() < 0.4:
            s += self.group(1)
        s += r.choice(AFTER)
        if self.named and r.random() < 0.3:
            s += r.choice(['\\g<n>', '\\g<n>\\k<n>', '\\k<n>', '\\g<n>\\1'])
        return s


def small(r):
    """The pattern itself is what is called, and its first group goes round there."""
    a, b, c = r.sample(['a', 'b', 'c', '[ab]', '[^a]', '.', '(b)'], 3)
    call = '\\g<0>' + r.choice(['?', '?', '?', '??', '', '*'])
    ways = [a + call + r.choice(['', '', c]), b]
    r.shuffle(ways)
    s = '(' + '|'.join(ways) + ')'
    if r.random() < 0.3:
        s = '(?:' + s + r.choice(['', '', c]) + ')'
    return r.choice(['', '', '', '\\B', '.??']) + s + r.choice(ROUNDS[:14]) + r.choice(AFTER)


def cases(count, seed):
    r = random.Random(seed)
    for _ in range(count):
        pat = small(r) if r.random() < 0.35 else Pattern(r).all()
        copt = sd.CAPTURE_GROUP
        if r.random() < 0.12:
            copt |= r.choice([sd.IGNORECASE, sd.FIND_LONGEST, sd.MULTILINE, sd.FIND_NOT_EMPTY])
        for _ in range(3):
            pool = r.choice(['ab', 'aab', 'abb', 'abc', 'aabbcc', 'abcd', 'aabbcé', 'ab '])
            s = ''.join(r.choice(pool) for _ in range(r.choice([1, 2, 2, 3, 3, 4, 4, 5, 6, 7, 9, 12])))
            if r.random() < 0.1:
                s += '.' * 300
            b = s.encode()
            if r.random() < 0.06:
                i = r.randint(0, len(b))
                b = b[:i] + r.choice([b'\xe3', b'\x82\xa2', b'\xc3', b'\xff']) + b[i:]
            # a limit for the search, or a low one for a match, leaves nothing to the light matcher
            yield ('utf8', copt, 0, r.choice([5000] * 12 + [50, 300]), r.choice([0] * 19 + [5000]),
                   r.choice([0] * 9 + [160, 200, 320]), r.choice([0] * 9 + [1, 3]), pat.encode(), b)


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
