#!/usr/bin/env python3
"""As search_diff.py, for back references that ignore case, to characters whose case variants have more bytes or
fewer: such a match can be shorter than its group.

    tools/fold_diff.py [--count N] [--seed S] [--shared] [--state] [--show N]
"""
import random

import search_diff as sd

KELVIN, ANGSTROM, OHM = chr(0x212a), chr(0x212b), chr(0x2126)
# Variants of one character, of different lengths.
FOLD = [['ſ', 's', 'S'], [KELVIN, 'k', 'K'], [ANGSTROM, 'å', 'Å'], ['ß', 'ẞ', 'ss', 'SS'], ['ﬁ', 'fi', 'FI'],
        ['ⱥ', 'Ⱥ'], ['ⱦ', 'Ⱦ'], [OHM, 'ω', 'Ω'], ['ǰ', 'J' + chr(0x30c)], ['a', 'A']]
# C folds as many bytes of the text as the group has: the first two of the second are the first one,
# and it takes all three.
CUT = [('é', chr(0x3240)), ('ſ', chr(0x14c0))]
OTHER = ['é', 'あ', 'aa', 'xyz', chr(0x1f600), '']
START = ['\\A', '\\G', '', '', '^', '.?', '\\b', 'a*', '(?:)', '(?<=a)']
AFTER = ['x', 'x', '[xy]', '\\d', 'xyz', '[\\x01\\x02]', '$', '\\z', '', 'é', '(?=x)', '.x', 'x+']
REFER = ['(?i:\\1)', '(?i:\\1)', '(?i:\\1)', '(?i:\\1)+', '(?i:\\1)?', '(?i:\\1){2}', '(?i:\\1|b)', '(?i)\\1',
         '(?i:\\1\\1)', '\\1', '(?=(?i:\\1))', '(?>(?i:\\1))']


# One character between two groups that C cannot look for: it has no map for it, where it has one for a
# '-', and would then make an attempt for that.
ANY_OTHER = '[^kK%s]' % KELVIN


def aimed(r):
    """A match that is there, but shorter or longer than C takes it to be, before something rare."""
    fold = r.choice(FOLD[:-1])
    by_len = sorted(fold, key=lambda c: len(c.encode()))
    short, long = by_len[0], by_len[-1]
    rare, end = r.choice([('[\\x01\\x02]', '\x01'), ('[\\x01\\x02]', '\x02'), ('x', 'x'), ('xyz', 'xyz')])
    kind = r.randrange(7)
    if kind < 2:
        a, b = (long, short) if r.random() < 0.8 else (short, long)
        pat, s = '(%s|%s)(?i:\\1)' % (a, r.choice(['é', 'あ', 'm'])), a + b
    elif kind < 4:
        n = r.choice([1, 2, 3])
        many = r.choice({1: ['+', '{1,2}', '{1,3}'], 2: ['+', '{2}', '{1,2}'], 3: ['+', '{3}', '{2,4}']}[n])
        between, text = r.choice([('', ''), (ANY_OTHER, '-')])
        pat, s = '(?i:(%s)%s)%s\\1' % (long, many, between), short * n + text + short
        if r.random() < 0.5:
            pat = '(?i:(%s))%s%s\\1' % (long, many, between)
    elif kind == 4:
        n = r.randint(1, 9)
        pat = '(?i:(?<n>%s)%s)%s%s' % (long, r.choice(['{1,2}', '+', '']), ANY_OTHER, '\\g<n>' * n)
        s = short + '-' + short * n
    elif kind == 5:
        a, b = r.choice(CUT)
        pat, s = r.choice(['(%s)', '(%s|m)', '(m|%s)']) % a + '(?i:\\1)', a + b
    else:
        pat, s = '(?<c>b\\g<c>?\\k<c>)', 'b' * r.choice([2, 3, 4, 6])
    pat = r.choice(['', '\\A', '\\A', '\\G', '\\G']) + pat + rare
    return pat, r.choice(['', '', '', '', '.']) + s + end


def cases(count, seed):
    r = random.Random(seed)
    for _ in range(count):
        if r.random() < 0.5:
            pat, s = aimed(r)
            for n in (4, 30, 60):
                yield ('utf8', sd.CAPTURE_GROUP, 0, 5000, 0, 0, 0, pat.encode(),
                       (s + '.' * n).encode())
            continue
        fold = r.choice(FOLD)
        char = r.choice(fold)
        group = r.choice(['%s|%s', '%s|%s', '%s', '%s%s', '(?:%s|%s)+', '%s?|%s', '[%s]|%s'])
        group = group % ((char, r.choice(OTHER)) if group.count('%s') == 2 else char)
        after = r.choice(AFTER)
        pat = r.choice(START) + '(' + group + ')' + r.choice(REFER) + after
        if r.random() < 0.25:
            # its length may be noted before the variants are known
            refer = r.choice(['\\1', '\\1', '-\\1', '\\1+', '(?i:\\1)', '\\g<1>' * r.randint(1, 8)])
            pat = '%s(?i:(%s))%s%s%s' % (r.choice(START), char, r.choice(['{1,2}', '?', '+', '{2}', '']),
                                         refer, r.choice(['[\\x01\\x02]', '[\\x01\\x02]', 'x']))
        if r.random() < 0.15:
            # called while the group may have started again and not ended
            called = r.choice(['\\1' + after, '(?i:\\1)' + after, 'b|\\1', char + '\\g<c>?\\k<c>'])
            pat = '%s(?:(%s\\g<c>?)|(?<c>%s))%s%s' % (r.choice(START), char, called,
                                                    r.choice(['+', '{2}', '{1,3}', '*']), after)
        copt = sd.CAPTURE_GROUP
        if r.random() < 0.15:
            copt |= r.choice([sd.IGNORECASE, sd.FIND_LONGEST, sd.MULTILINE, sd.FIND_NOT_EMPTY])
        for _ in range(3):
            s = r.choice(['', '', '', 'a', 'é', '..']) + char
            s += r.choice(['', '', '', '-'])
            s += ''.join(r.choice(fold) for _ in range(r.choice([1, 1, 1, 2, 3, 8])))
            s += r.choice(['x', 'x', 'y', 'xyz', '1', '\x01', '\x01', '', 'é', 'b'])
            s += r.choice(['', '....', '........', 'x', '\n', '.' * 20, 'x' * 9, '.' * 300])
            b = s.encode()
            if r.random() < 0.06:
                i = r.randint(0, len(b))
                b = b[:i] + r.choice([b'\xe3', b'\x80', b'\xc3']) + b[i:]
            yield ('utf8', copt, 0, r.choice([5000] * 9 + [30, 100]), r.choice([0] * 12 + [500]),
                   r.choice([0] * 9 + [81, 160]), r.choice([0] * 9 + [1, 3]), pat.encode(), b)


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
