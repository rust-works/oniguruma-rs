#!/usr/bin/env python3
"""As search_diff.py, for what no other comparison reaches in the light matcher: attempts that go back so often that what
failed is remembered (Mode::KNOWN), with every operation that can be in them, and more than four choices open at one place."""
import random

import search_diff as sd

ONE = ['a', 'b', '[ab]', '[^c]', '.', '\\w', '\\W', '\\D', 'ab', 'ba', 'aba', 'é', '[é-ü]', '[^é]', '[^é-ü]', '[^aé]', '[bé]', '(?W:\\w)', '(?W:\\W)',
       '(?:a|é)', '(?i:a)', '(?s:.)']
LOOP = ['{2,30}', '{1,20}', '{0,25}', '{3,}', '{12}', '{2,30}', '*+', '++', '?+', '+', '*', '?', '', '', '']
LOOK = ['(?<=[ab])', '(?<=é)', '(?<=a)', '(?<=b|é)', '^', '(?m:^)', '$', '\\b', '\\B', '\\G', '\\y', '\\Y', '(?y{w})\\y', '(?!)', '\\K', '\\Z', '(?<=^|a)',
        '(?W:\\b)', '\\A']
CLASS = ['é', 'è', 'ê', 'ë', 'í', 'ï', 'ò', 'ü', 'あ', 'い', 'う', '漢', 'a', 'b', '[é-ê]', '[ë-ì]', '[ð-ó]']


def part(r, d=1):
    x = r.random()
    if x < 0.70:
        return r.choice(ONE) + r.choice(LOOP)
    if x < 0.85:
        return r.choice(LOOK) + r.choice(ONE)
    if d and x < 0.95:
        return r.choice(['(?:', '(']) + '|'.join(part(r, 0) for _ in range(r.choice([2, 3]))) + ')' + r.choice(['', '?', '*', '+'])
    return r.choice(['a', '(?:)', '']) + r.choice(LOOK)


def deep(r):
    n = r.choice([5, 6, 7])
    s = r.choice(CLASS)
    for c in r.sample(CLASS, n):
        s = r.choice(['(?:', '(?:', '(']) + s + r.choice(['x', '', 'y']) + '|' + c + ')' + r.choice(['', '', '?'])
    return s + r.choice(['', '+', '*', 'x', '{2}'])


def cases(count, seed):
    r = random.Random(seed)
    for _ in range(count):
        if r.random() < 0.15:
            pat, pool = deep(r), 'éèêëíïòüあいう漢abxy'
        else:
            k = r.choice([2, 3, 3, 4])
            ways = '|'.join(r.choice(['', '', '', part(r)]) + part(r) for _ in range(k))
            pat = r.choice(['', '', '(x)', '\\A', '(?<=x)', '()']) + r.choice(['(?:', '(?:', '(']) + ways + ')' + r.choice(['*', '+', '+', '*?', '+?']) + r.choice(
                ['c', 'c', 'c', 'cd', '\\z', '(?=c)', '(c)', 'c$', '(?!)', '[c-e]'])
            pool = r.choice(['ab', 'aab', 'abé', 'aé', 'abab\n', 'ab-', 'éü', 'aaaaaab'])
        for _ in range(2):
            s = ''.join(r.choice(pool) for _ in range(r.choice([3, 8, 14, 20, 26, 32, 40]))) + r.choice(['', '', 'c', 'd', 'x', 'cx'])
            b = (r.choice(['', '', 'x']) + s).encode()
            if r.random() < 0.05:
                i = r.randint(0, len(b))
                b = b[:i] + r.choice([b'\xe3', b'\xc3', b'\xff']) + b[i:]
            yield ('ascii' if r.random() < 0.04 else 'utf8', sd.CAPTURE_GROUP, 0, r.choice([20000, 20000, 200000]), 0, r.choice([0] * 9 + [400]), 0, pat.encode(), b)


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
