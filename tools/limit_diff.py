#!/usr/bin/env python3
"""As search_diff.py, with the retry limit at just what C needs: for each case it is looked for how many backtracks the longest
attempt makes in C, and then both search with limits around that. The light matcher that remembers what has failed only has
bounds for that number, and tells that it is over the limit by the lower one: if that were too high, it would end searches that
C goes on with. Loops mostly, as they pass over many characters at once, and branches that a table or the next byte rules out,
which it counts without going there.

    tools/limit_diff.py [--count N] [--seed S] [--few-steps]

That matcher also has a bound for its own steps, `MOST_STEPS`, for the case that the lower one were wrong. As that one is exact,
no search is known that comes to this, so without --few-steps a fault there goes unnoticed. With it, the port is a copy in
target/few-steps where an attempt may only go back three times: nearly all are left to the other matcher then."""
import argparse
import os
import random
import shutil
import subprocess
import sys

import search_diff as sd

ONE = ['.', '.', '[^x]', '[^,]', '\\w', '(?s:.)', '[ab]', 'a', 'é', '[aé]', '[^é]', '\\D', '[^/]', '(?:a|b)', '(?:ab|a|é)', '(?:\\w\\s?)',
       '(?:b|,|é|a)', '(?:b|c|a)', '(?:ab|,a|a)', '(?:b|a)', '(?:bb|ab|a)']
LOOP = ['*?', '*?', '+?', '+?', '*?', '??', '{2,}?', '*', '+']
THEN = ['', '', '', 'b', ',', ',x', '[A-Z]_', '[ab]x', 'é,', '(,)', '(?:,|x)', '\\b_', '$', '\\z', 'x?,', '(?=b)', ',?x', 'ab']
WRAP = ['%s', '%s', '%s', '(%s)', '(?:%s)', '(%s)?', '(?:%s)*', '(?:%s)+', '(?:%s)*?', '(%s)+?', '(?:%s|b)', '(?:b|%s)', '(?:%s){2}']
# most are not there, but not so that the search sees it before it starts
END = ['X', '[XY]', '[XY]', ',[XY]', '[A-Z]_', '\\z', '$', '(X)', '\\bX', 'éX', '(?=X)', '[XY][12]']
TEXT = ['a', 'a', 'a', 'b', 'ab', 'é', 'あ', ',', ' ', 'x', 'a,', 'A', '/', '1']
# more than this C is not asked for, and not for so much on a long text, where it takes many attempts
MOST = 1 << 17


def most(s):
    return MOST if len(s) < 150 else MOST >> 5


def part(r, d):
    s = ''.join((part(r, d - 1) if d and r.random() < 0.3 else r.choice(ONE) + r.choice(LOOP)) + r.choice(THEN) for _ in range(r.choice([1, 2, 2, 3])))
    return r.choice(WRAP) % s


def many(r):
    """Two to four loops that can share out a run in many ways, or loops in a loop: C goes back 1,000 to 100,000 times."""
    one = r.choice([['.', '[^x]', '\\D', '(?s:.)'], ['[^,X]', '.', '[^/]'], ['\\w', '[ab]', '[^ X]', '[a-é]'], ['.', '[^é]', '[^X]', '(?:a|b|é|,)']])
    then = r.choice([[''], [''], ['', 'b', ','], [',', 'b', '[ab]', '[bé]a'], ['', '(b)', '(?:,|b)', '\\b']])
    loops = [r.choice(['%s', '%s', '(%s)', '(?:%s)']) % (r.choice(one) + r.choice(['*?', '+?', '*?', '+?', '*', '+']) + r.choice(then))
             for _ in range(r.choice([2, 2, 3, 3, 4]))]
    p = ''.join(loops)
    if r.random() < 0.4:
        p = r.choice(['(?:%s)+', '(?:%s)*?', '(%s)+?', '(?:%s){2,}?', '(?:%s|b)+', '(?:%s){1,3}?']) % ''.join(loops[:2]) + r.choice(['', '', loops[-1]])
    return p


def greedy(r):
    """Greedy loops, by one byte, by a set, by characters of more bytes, over all and counted, each before something that can start
    at every place or at few of them. And runs of one character that are longer than what is looked at in one go."""
    c = r.choice(['a', 'a', 'a', 'b', 'é', 'あ', ' '])
    body = [c, c, '\\w', '.', '.', '(?s:.)', '[^x]', '[^,]', '[a-é]', '[^X]', '\\S', '(?:%s|b)' % c, '(?:,|%s)' % c, '(?:%sb|%s)' % (c, c)]
    # these start at every place of a run, and fail at the second byte
    body += ['(?:%sb)' % c, '(?:%s,)' % c, '(?:%sb)' % c]
    then = ['', '', c, c, c + c, '\\w', '.', '[^,]', '(%s)' % c, '(?:%s|b)' % c, '(?:b|,|%s)' % c, '\\b', 'b', ',', ',%s' % c, '(?=%s)' % c]
    p = ''.join(r.choice(['%s', '%s', '(%s)', '(?:%s)', '(?:%s|b)', '(?:%s)+', '(?:%s)*']) % (r.choice(body) + r.choice(['*', '+', '+', '*', '{2,}', '{1,3}', '?', '{3,9}']) + r.choice(then))
                for _ in range(r.choice([1, 2, 2, 3])))
    p = r.choice(['', '', '0|', '\\A', '($)0*|', '\\b']) + p + r.choice(['X', '[XY]', '[A-Z]_', '\\d', ',X', '(X)', '\\z', '(?=X)', 'x'])
    long = [70, 100, 128, 200, 400] if r.random() < 0.6 else [5, 17, 40, 64]
    for _ in range(2):
        run = [c * max(1, r.choice(long) + r.choice([-1, 0, 0, 1])) for _ in range(r.choice([1, 1, 2]))]
        yield p.encode(), (r.choice(['', '', ',', 'b', 'x']) + r.choice(['', ',', 'b', '\n', 'x', 'é', ' ', 'X']).join(run) + r.choice(['', '', '', ',', 'x', '\n', 'X'])).encode()


def cases(count, seed):
    """Every other one with `(?s:` around all of it: only then is `.*` one operation that goes over the ends of lines, which
    `(?s:.)*` is not."""
    for k, (p, s) in enumerate(plain_cases(count, seed)):
        yield (b'(?s:' + p + b')' if k % 2 else p), s


def plain_cases(count, seed):
    r = random.Random(seed)
    for k in range(count):
        if k % 4 == 3:
            yield from greedy(r)
            continue
        if k % 4 == 2:
            p = r.choice(['', '0|', '0|', '\\A', '\\b', '($)0*|']) + many(r) + r.choice(['[XY]', '[XY]', '[A-Z]_', '(?=[XY])', ',?[XY][12]', '\\d$'])
            some = r.sample(['a', 'a', 'b', 'ab', 'é', ',', ' ', 'a,', 'あ'], r.choice([1, 2, 3, 5]))
            for n in (r.randint(10, 30), r.randint(20, 60), r.randint(50, 130)):
                yield p.encode(), (''.join(r.choice(some) for _ in range(n)) + r.choice(['', '', '', 'X', 'é', ','])).encode()
            continue
        p = r.choice(['', '', '0|', '0|', '0|', '\\A', '\\b', '(a)?', '($)0*|', '\\G']) + part(r, 2) + r.choice(END)
        some = r.sample(TEXT, r.choice([1, 2, 3, 5, 8]))
        for n in (r.randint(8, 25), r.randint(20, 70), r.randint(40, 120)):
            s = ''.join(r.choice(some) for _ in range(n)) + r.choice(['', '', '', '', 'X', ',', 'A', 'é', '\n'])
            yield p.encode(), s.encode()


def with_few_steps():
    """The program of a copy of the port with a bound that is come to."""
    to = os.path.join(sd.ROOT, 'target', 'few-steps')
    os.makedirs(to, exist_ok=True)
    for d in ('src', 'tools'):
        shutil.copytree(os.path.join(sd.ROOT, d), os.path.join(to, d), dirs_exist_ok=True)
    for f in ('Cargo.toml', 'README.md'):
        shutil.copy(os.path.join(sd.ROOT, f), to)
    path = os.path.join(to, 'src', 'exec', 'one_pass.rs')
    with open(path) as f:
        text = f.read()
    for name, now, few in (('MOST_STEPS', 4, 0), ('LEAST_STEPS', 4096, 3)):
        line = 'const %s: u64 = %d;'
        assert text.count(line % (name, now)) == 1, name
        text = text.replace(line % (name, now), line % (name, few))
    with open(path, 'w') as f:
        f.write(text)
    env = dict(os.environ, CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS='true', CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS='true')
    subprocess.run(['cargo', 'build', '-q', '--release', '--example', 'search_dump', '--target-dir', os.path.join(to, 'target')], cwd=to, check=True, env=env)
    return os.path.join(to, 'target', 'release', 'examples', 'search_dump')


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--count', type=int, default=3000, help='patterns; 2 or 3 subjects each')
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--few-steps', action='store_true')
    args = ap.parse_args()
    sd.build('search_dump')
    port = with_few_steps() if args.few_steps else sd.port('search_dump')
    reference = os.path.join(sd.OUT, 'search_dump')

    def lines(of):
        return ['utf8 256 0 %d 0 0 0 %s %s\n' % (limit, p.hex(), s.hex()) for limit, p, s in of]

    def is_over(line):
        return any(x.startswith('-17') for t in line.split()[1:] for x in t.split('/'))

    # by halves: no error at the second, one at the first
    found = [[0, most(s), p, s] for p, s in cases(args.count, args.seed)]
    enough = sd.run(reference, lines((n, p, s) for _, n, p, s in found), 300)
    found = [f for f, a in zip(found, enough) if a != 'E' and not a.startswith('CRASH') and not is_over(a)]
    while any(f[1] - f[0] > 1 for f in found):
        at = [(f[0] + f[1]) // 2 for f in found]
        got = sd.run(reference, lines((n, f[2], f[3]) for n, f in zip(at, found)), 300)
        for f, n, a in zip(found, at, got):
            f[0 if is_over(a) else 1] = n

    tried = [(max(limit, 1), p, s) for _, n, p, s in found
             for limit in [n - 1, n, n + 1, n + 9, n + n // 50, n + n // 8, n + n // 2, 2 * n + 3]]
    tlines = lines(tried)
    c = sd.run(reference, tlines, 300)
    rs = sd.run(port, tlines, 300)
    _crashes, raw_diffs, verified, capped = sd.compare_results(tlines, c, rs, [], reference)
    diffs = [(len(tried[i][1]) + len(tried[i][2]), tried[i], a, b) for i, a, b in raw_diffs]
    print('%d searches of %d cases, %d of them with 1,000 backtracks or more and %d with 10,000, '
          '%d over the limit, %d differences (%d relaxed verified, %d capped)'
          % (len(tried), len(found), sum(f[1] >= 1000 for f in found), sum(f[1] >= 10000 for f in found),
             sum(map(is_over, c)), len(diffs), verified, capped))
    for _, (limit, p, s), a, b in sorted(diffs)[:10]:
        print('--- retry=%d %r %r\n  C    %s\n  port %s' % (limit, p, s[:80], a[:160], b[:160]))
    sys.exit(1 if diffs else 0)


if __name__ == '__main__':
    main()
