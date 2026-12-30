#!/usr/bin/env python3
"""As search_diff.py, for lazy loops over one character and what comes after them: `(?:a*?(b)){3}`, `(.*?),`, `x??y`."""
import random

import search_diff as sd

ONE = ['a', 'b', 'x', '.', '.', '.', '(?m:.)', '[ab]', '[^,]', '[^a]', '\\w', '\\W', '\\d', '\\s', 'é', '[aé]', '[^é]', '[é-ü]', '\\h', '\\O', '\\N', '[[:alpha:]]', '\\p{Greek}', '(?i:a)', '(?i:k)', '\\R']
LAZY = ['*?', '*?', '*?', '+?', '+?', '??', '??', '{2,}?', '{0,3}?', '{1,2}?', '{3}?', '*', '?', '*+']
THEN = ['a', 'b', 'x', ',', ',', '1', 'é', 'ab', 'éa', '[ab]', '[^,]', '\\w', '\\d', '\\b', '\\B', '\\z', '\\Z', '$', '^', '\\A', '\\n', '(?=a)', '(?!a)', '(?=b)x', '(?<=a)', '(?<=a)b', '(?<!b)', '(?>ab?)', 'a++',
        'a|b', '(?:a|b)', '(?:a|bc|,)', '(?:|a)', '(?:a|)', 'x*', 'x*,', 'b?', 'b?a', 'b??', '\\Kb', '(?~ab)', '\\1', '\\1b', '(?(1)a|b)', '(*FAIL)', '\\X', '\\y', '']
WRAP = ['%s', '%s', '%s', '%s', '(%s)', '(%s)', '(?:%s)', '(?:%s)*', '(?:%s)+', '(?:%s){3}', '(?:%s){3,5}', '(?:%s){4,}', '(%s){3}', '(%s){4,6}?', '(%s)*', '(%s)+?', '(?:%s)?', '(?:%s)??', '(?>%s)', '(?=%s)', '(?!%s)', '(?:%s|b)', '(?:x|%s)',
        '(?:%s|%s)', '(%s|(b))', '((%s)a|b)', '(?:(%s)|(,)){3}', '(?<=%s)', '(?:%s)\\g<0>?']
TEXT = ['a', 'a', 'aa', 'b', 'ab', 'x', ',', ',', '1', ' ', 'é', 'É', 'α', 'k', 'K', '\n', '\r\n', 'aaaaaaaaaa', 'xxxxxxx,', 'ababab', 'あ', '\u0301']


def part(r, d):
    s = ''
    for _ in range(r.choice([1, 1, 1, 2, 2, 3])):
        x = r.random()
        lazy = r.choice(ONE) + r.choice(LAZY)
        if x < 0.25:
            lazy = '(%s)' % lazy
        elif x < 0.32:
            lazy = '(%s)%s' % (r.choice(ONE), r.choice(LAZY))
        then = r.choice(THEN)
        if r.random() < 0.25:
            then = '(%s)' % then
        s += (r.choice(THEN) if r.random() < 0.15 else '') + lazy + then
        if d and r.random() < 0.5:
            s += part(r, d - 1)
    w = r.choice(WRAP)
    return w.replace('%s', s, 1).replace('%s', r.choice(ONE) + r.choice(LAZY) + r.choice(THEN))


def aimed(r):
    """What a round leaves of its groups when it has failed can be seen by a round before it that goes on: the groups of a loop of a fixed count
    are not reset. And long runs, whose failures count."""
    one = r.choice(['.', '.', '(?m:.)', '[ab]', '[^x]', '\\w', '[ab,]'])
    lazy = one + r.choice(['*?', '*?', '+?', '??'])
    then = r.choice([',', ',', 'b', 'a', '[b,]', '(?:b|,)', 'b?,', 'a?b'])
    ref = r.choice(['\\1', '\\1', '\\1', '(?:\\1|x)', '(?=\\1)', '(?!\\1)', '\\1?', '\\1b', '(?i:\\1)'])
    body = r.choice(['(%(l)s)%(c)s%(m)s%(r)s'] * 6 + ['(%(l)s%(o)s)%(c)s%(m)s%(r)s', '(%(l)s)%(m)s%(r)s', '%(l)s(%(c)s)%(m)s%(r)s', '%(l)s(%(m)s)%(c)s%(r)s', '(%(l)s)%(t)s%(r)s', '(%(l)s)%(r)s%(t)s', '%(r)s(%(l)s)%(t)s', '(%(l)s%(t)s)%(r)s', '%(l)s(%(t)s)%(r)s', '(%(t)s)%(l)s%(r)s', '(%(o)s)%(l)s%(r)s', '(%(l)s)(%(t)s)%(r)s', '%(l)s(%(o)s%(t)s)%(r)s', '(%(o)s)%(r)s%(l)s',
                     '(%(o)s)%(t)s%(r)s%(l)s', '(%(l)s)%(r)s', '(%(l)s(%(t)s))\\2%(r)s', '%(l)s(%(t)s)', '(%(l)s)%(t)s']) % {'c': r.choice([',', ',', 'b', 'x']), 'm': r.choice(['a?', 'x??', '.??', '[ab]*', '(?:a|)', '(?:|a)', '(?:|,)', '.?', ',*']), 'l': lazy, 't': then, 'r': ref, 'o': r.choice(['a', '.', '[ab]', 'b?', 'a*'])}
    return r.choice(['', '', '', '\\A', '^', 'x?', '(?:a|b)']) + '(?:%s)' % body + r.choice(['{3}', '{3}', '{4}', '{5}', '{3,5}', '{4,}', '{3,6}?', '']) + r.choice(['', '\\z', 'x', ',', '$', '\\1', '(?:x|\\z)'])


def aimed_text(r):
    chars = r.choice(['aaabb,,x', 'aaabb,,x', 'aéébb,,x', 'éé,,x'])
    if r.random() < 0.15:
        return (r.choice(['a', 'ab', 'ab', 'é', 'a,', 'x']) * r.choice([r.randint(20, 100)] * 4 + [300, 800]) + r.choice(['', ',', 'b,', 'x']))[:900].encode()
    return ''.join(r.choice(chars) for _ in range(r.choice([3, 5, 7, 9, 12, 16, 25]))).encode()


def full(r):
    """With C's stack nearly full, of 160 entries or 320, where the loop starts: what it needs for a moment makes the stack grow, or is too much."""
    fill, each = r.choice([('(?:a|b)*', 2), ('(?:a|b)*', 2), ('(a|b)*', 4), ('(?:a|b|c)*', 2), ('(?:a|ab)*', 2), ('(?:(a)|b)*', 4), ('(?:a?)*', 2), ('(?:a|bb)*?', 2), ('(?:a|bb)*?', 2), ('(?:a|bb)*?', 2), ('[ab]*', 1)])
    lazy = r.choice(['.', '[^,]', 'x', '\\w', '(?m:.)']) + r.choice(['*?', '+?', '??'])
    then = r.choice([',', ',', '(,)', '(?>,)', '(?:,|;)', '(?=,)', '(?:,x)?;', '(?:x?,){3}', '\\b,', '\\z', '.,', '.,', '(.),', '((.),)', '\\w;', '(?:.;)'])
    p = r.choice(['%s%s', '(%s)%s', '(?:(%s)%s){3}', '(?:%s%s){3}', '(%s%s)', '(?:(%s)%s)*', '(%s)%s\\1', '(?:%s%s|y)', '(?:%s%s){3,}']) % (lazy, then)
    n = r.choice([160, 160, 160, 320]) // each - r.randint(0, 8)
    p = fill + r.choice(['-', '-', 'x', '']) + p
    # with another way, it is tried although what it needs is not there
    return r.choice(['%s', '(?:%s|z)']) % p, ('a' * n + r.choice(['-', '-', 'x', '']) + ''.join(r.choice(['x', 'x', 'x', ',', ';', 'y']) for _ in range(r.randint(0, 4)))).encode()


def long(r):
    """Runs so long that what they fail on the way counts, or that they are looked through in blocks; what stops them can be on the edge of one."""
    c = r.choice(['é', 'é', 'あ', 'a', 'a', 'ab', 'aé'])
    one = r.choice(['.', '.', '(?m:.)', '[^,]', '[^x;]', '[^,x]'])
    then = r.choice([',', ',', ',x', ',x', '(,x)', '(,)x', c[0] + ',', '[,;]', '[é,]x', ',[xé]', ',é', '[;,]x', '\b,'])
    p = r.choice(['%s%s', '%s%s', '(%s)%s', '(?:%s%s|z)', '(?:(%s)%s|z)', 'x?%s%s', '\\A%s%s', '(%s%s)y?']) % (one + r.choice(['*?', '*?', '+?']), then)
    n = r.choice([r.randint(56, 72), r.randint(120, 136), r.randint(184, 200), r.randint(150, 400), r.randint(150, 400)]) // len(c)
    s = c * n
    if r.random() < 0.25:
        # two bytes with an edge between them
        s = 'a' * (r.choice([71, 71, 198, 453]) + r.randint(-2, 2)) + r.choice([',x', ',x', ',é', ';x', 'é,'])
        return p, 0, s.encode()
    for _ in range(r.choice([0, 0, 1, 2])):
        i = r.randint(0, len(s))
        s = s[:i] + r.choice([',', 'x', ';', ',a', 'é']) + s[i:]
    limit = r.choice([0, 0, 1000, n * len(c) + r.randint(-3, 3), n + r.randint(-3, 3), n // 2, n // 3])
    return p, max(limit, 0), (s + r.choice(['', ',', ',x', ',x', ',é', ';x', 'x,'])).encode()[:900]


def cases(count, seed):
    r = random.Random(seed)
    for k in range(count):
        if k % 5 == 3:
            p, limit, b = long(r)
            for _ in range(2):
                yield ('utf8', sd.CAPTURE_GROUP, 0, limit, 0, r.choice([0, 0, 0, 160, 400]), 0, p.encode(), b)
                b = b[1:]
            continue
        if k % 5 == 1:
            p, b = full(r)
            for _ in range(2):
                b = b[r.randint(0, 3):]
                yield ('utf8', sd.CAPTURE_GROUP, 0, r.choice([0, 100000, 1000]), r.choice([0, 0, 10**9]), r.choice([0, 160, 160, 162, 165, 320]), 0, p.encode(), b)
            continue
        if k % 3 == 0:
            p = aimed(r)
            for _ in range(3):
                b = aimed_text(r)
                yield ('utf8', sd.CAPTURE_GROUP, 0, r.choice([0, 100000, 20000, 5000, 1000, 500, 200, 60, 30, 20, 12, 8]), 0, r.choice([0, 0, 0, 0, 0, r.randint(3, 60)]), 0, p.encode(), b)
            continue
        p = part(r, r.choice([0, 0, 1, 2]))
        p = r.choice([''] * 6 + ['\\A', '^', 'a', '(b)?', '(a)', '(?i)', '.*', '\\G']) + p + r.choice([''] * 6 + ['\\z', '$', '\\1', ',', '|b'])
        for _ in range(3):
            b = ''.join(r.choice(TEXT) for _ in range(r.choice([0, 1, 2, 3, 4, 6, 9, 14]))).encode()[:120]
            if r.random() < 0.06:
                i = r.randint(0, len(b))
                b = b[:i] + r.choice([b'\xe3', b'\xc3', b'\xff', b'\x81', b'\xe3\x81']) + b[i:]
            options = sd.CAPTURE_GROUP | r.choice([0] * 12 + [sd.FIND_LONGEST, sd.FIND_NOT_EMPTY])
            yield (r.choice(['utf8'] * 12 + ['ascii']), options, r.choice([0] * 20 + [sd.NOTEOL, sd.NOT_END_STRING, sd.NOT_BEGIN_POSITION]), r.choice([0, 100000, 20000, 20000, 1000, 100, 30, 12, 5]), 0, r.choice([0] * 8 + [10, 20, 40, 163, 170]), 0, p.encode(), b)


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
