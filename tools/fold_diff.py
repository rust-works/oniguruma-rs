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
OTHER = ['é', 'あ', 'aa', 'xyz', chr(0x1f600), '']
START = ['\\A', '\\G', '', '', '^', '.?', '\\b', 'a*', '(?:)', '(?<=a)']
AFTER = ['x', 'x', '[xy]', '\\d', 'xyz', '[\\x01\\x02]', '$', '\\z', '', 'é', '(?=x)', '.x', 'x+']
REFER = ['(?i:\\1)', '(?i:\\1)', '(?i:\\1)', '(?i:\\1)+', '(?i:\\1)?', '(?i:\\1){2}', '(?i:\\1|b)', '(?i)\\1',
         '(?i:\\1\\1)', '\\1', '(?=(?i:\\1))', '(?>(?i:\\1))']


def cases(count, seed):
    r = random.Random(seed)
    for _ in range(count):
        fold = r.choice(FOLD)
        char = r.choice(fold)
        group = r.choice(['%s|%s', '%s|%s', '%s', '%s%s', '(?:%s|%s)+', '%s?|%s', '[%s]|%s'])
        group = group % ((char, r.choice(OTHER)) if group.count('%s') == 2 else char)
        after = r.choice(AFTER)
        pat = r.choice(START) + '(' + group + ')' + r.choice(REFER) + after
        if r.random() < 0.15:
            # called while the group may have started again and not ended
            called = r.choice(['\\1' + after, '(?i:\\1)' + after, 'b|\\1'])
            pat = '%s(?:(%s\\g<c>?)|(?<c>%s))%s%s' % (r.choice(START), char, called,
                                                    r.choice(['+', '{2}', '{1,3}', '*']), after)
        copt = sd.CAPTURE_GROUP
        if r.random() < 0.15:
            copt |= r.choice([sd.IGNORECASE, sd.FIND_LONGEST, sd.MULTILINE, sd.FIND_NOT_EMPTY])
        for _ in range(3):
            s = r.choice(['', '', '', 'a', 'é', '..']) + char
            s += ''.join(r.choice(fold) for _ in range(r.choice([1, 1, 1, 2, 3])))
            s += r.choice(['x', 'x', 'y', 'xyz', '1', '\x01', '', 'é', 'b'])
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
