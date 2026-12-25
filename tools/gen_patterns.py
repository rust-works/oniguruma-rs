#!/usr/bin/env python3
"""Patterns for the differential tests: hand-written cases per feature, then random ones.

A case is (encoding, options, parse depth limit, pattern bytes); options and depth 0 mean the
defaults. Stage 4 can import `cases`.
"""
import random

# ONIG_OPTION_* of oniguruma.h
IGNORECASE, EXTEND, MULTILINE, SINGLELINE, FIND_LONGEST, FIND_NOT_EMPTY = 1, 2, 4, 8, 16, 32
NEGATE_SINGLELINE, DONT_CAPTURE_GROUP, CAPTURE_GROUP = 64, 128, 256
IGNORECASE_IS_ASCII = 1 << 15
WORD_IS_ASCII, DIGIT_IS_ASCII, SPACE_IS_ASCII, POSIX_IS_ASCII = [1 << n for n in (16, 17, 18, 19)]
TEXT_SEGMENT_WORD = 1 << 21

OPTIONS = [0, IGNORECASE, EXTEND, MULTILINE, SINGLELINE, FIND_LONGEST, FIND_NOT_EMPTY,
           NEGATE_SINGLELINE, DONT_CAPTURE_GROUP, CAPTURE_GROUP, IGNORECASE_IS_ASCII,
           WORD_IS_ASCII, DIGIT_IS_ASCII, SPACE_IS_ASCII, POSIX_IS_ASCII, TEXT_SEGMENT_WORD]

HAND = r'''
|a|abc|a|b|c|a|||(a)|()|(|)|a)|((a)|.|^a$|\A\z\Z\G|\b\B\y\Y\K|\<\>|\`\'
a*|a+|a?|a*?|a+?|a??|a*+|a++|a?+|a{2}|a{2,}|a{2,3}|a{,3}|a{3,2}|a{2}?|a{2}+|a{2,3}+|a{2,3}?|a{|a{2|a{2,|a{a}|{|{2}|*|+|?|a|*
a{100000}|a{100001}|a{1,100001}|a{99999999999999999999}|(?:a{100000}){100000}|(?:a{1000}){1000}|x{1}|x{1,1}|abc{2}|abc*|abc{1,1}|ab{0}
(?:a*)*|(?:a*)+|(?:a*)?|(?:a*)??|(?:a*)*?|(?:a*)+?|(?:a+)*|(?:a+)+|(?:a+)?|(?:a+)??|(?:a+)*?|(?:a+)+?|(?:a?)*|(?:a?)+|(?:a?)?|(?:a?)??|(?:a?)*?|(?:a?)+?
(?:a??)*|(?:a??)+|(?:a??)?|(?:a??)??|(?:a??)*?|(?:a??)+?|(?:a*?)*|(?:a*?)+|(?:a*?)?|(?:a*?)??|(?:a*?)*?|(?:a*?)+?|(?:a+?)*|(?:a+?)+|(?:a+?)?|(?:a+?)??|(?:a+?)*?|(?:a+?)+?
(?:a*){3,5}|(?:a+){0,5}|(?:a*){3}|(?:a?){3,5}|(?:a{2}){3}|a**|a+*|a?{2}|a{2}*|a{2}{3}|a{2,}{3,}
^*|\b*|(?=a)*|(?=a){2}|(?:^)*|(?:a|^)*|(?:^|a)*|(?:ab|cd)*|\K*|(?i)*|a(?i)*
[a]|[^a]|[a-z]|[a-]|[-a]|[a-b-c]|[0-9-a]|[]a]|[^]a]|[]|[^]|[|[a|[a-z|[z-a]|[\w]|[\W\d\D\s\S\h\H]|[[:alpha:]]|[[:^digit:]]|[[:word:]]|[[:xdigit:]]|[[:foo:]]|[[:alpha]|[[:]|[[a]|[a[b]|[\[]|[a&&b]|[&&]
[\p{Alpha}]|[\P{Alpha}]|[\p{^Alpha}]|[\P{^Alpha}]|\p{Alpha}|\P{Alpha}|\p{^Alpha}|\p{Word}|\P{Word}|[\p{Word}]|\p{Hiragana}|\p{Foo}|\p{Alpha|\p{|\p|\p{}|\p{a(b}|[\p{Foo}]|[a-\w]|[\w-a]|[\w-]|[a-[:digit:]]|[--a]|[!--]|[--]|[a--]|[---]
[\x41-\x5a]|[\x{100}-\x{200}]|[\x{100}-a]|[a-\x{10000}]|[\x{41 42 43}]|[\x{41-43 45}]|[\x{41 - 43}]|[\x{41 -}]|[\o{101 102}]|[\101-\132]|[\400]|[\xff]|[\xe3\x81\x82]|[\xe3\x81]|[\x80]|[\200]|[\xe3\x81\x82-\xe3\x81\x93]|[\u0041]|[\u00]|[a-\x{110000}]|[\x{7fffffff}]|[a-\x{ffffffff}]|[\x{100000000}]
\x41|\x4|\x|\xg|\x{41}|\x{}|\x{41|\x{41}}|\x{41 42 43}|\x{41 42|\x{41,42}|\x{000000041}|\x{ffffffff}|\x{110000}|\x{d800}|\o{101}|\o{}|\o{8}|\o{101 102}|\o{777777777777}|\101|\0|\01|\012|\0123|\18|\19|\8|\9|\81|\400|\777|\u0041|\u{41}|\u41|\U00000041
\xe3\x81\x82|\xe3\x81|\xe3\x81\x82+|\xe3\x81\x82\xe3\x81\x84*|\xff|\x80|\xc3\x28|a\xc3\xa9*|\xc3\xa9{2}|\n\t\r\f\a\e\v\b|\cA|\c?|\c|\c\n|\M-a|\C-a|\q|\.|\\|a\
\Qabc\E|\Qa*b|\Q\E|\Q\E*|\Qab\E*|a\Q+\E+|\R|\N|\O|\X|\R*|\X{2}|\w\W\s\S\d\D\h\H
(?:a)|(?=a)|(?!a)|(?<=a)|(?<!a)|(?>a)|(?<n>a)|(?'n'a)|(?<n>a)(?<n>b)|(?<a>x)(?<b>y)(?<c>z)|(?#c)a|(?#\))a|(?#|(?|a)|(?|(?=|(?<|(?<=|(?<n|(?<n>|(?<>a)|(?<1>a)|(?<-n>a)|(?<a-b>c)|(?<a b>c)|(?<a)b>c)|(?<é>a)|(?P<n>a)|(?P=n)|(?@a)|(?@<n>a)|(?y{g})
(?i)ab|(?i:ab)c|(?m).|(?s).|(?-m)^$|(?x) a b # c|(?-i)a|(?i-x:a b)|(?ix)a b|(?i)a|b|a(?i)b|c|(?W)\w|(?D)\d|(?S)\s|(?P)\w|(?a)\w|(?y{w})\y|(?C)(a)|(?I)a|(?L)a|(?i-)a|(?-)|(?i|(?i:|(?z)|(?C:a)|(?I:a)|(?L:a)|(?-C)|(?C)(?C)
(a)\1|\1(a)|(\1)|\2(a)(b)|(a)\k<1>|(a)\k<-1>|(a)\k<+1>|\k<+1>(a)|(a)\k<0>|(a)\k<-0>|(a)\k<2>|(?<n>a)\k<n>|(?<n>a)\k'n'|\k<n>|(?<n>a)\k<m>|(?<n>a)\k<n+1>|(?<n>a)\k<n-1>|(a)\k<1+2>|(?<n>a)\k<n+>|(?<n>a)\k<n+a>|(?<n>a)\k<n+1x>|(?<n>a)\k<n+99999999999>|(a)\k<99999999999>|(a)\k<1a>|\k<a b>|\k<|\k<n|\k<>|\ka|\k|(?<n>a)(?<n>b)\k<n>|(a)(a)(a)(a)(a)(a)(a)(a)(a)(a)\10|\10|\1000|\1001|(?<n>a)\1
\g<0>|\g<1>(a)|(a)\g<1>|(a)\g<-1>|\g<+1>(a)|(?<n>a)\g<n>|\g<n>(?<n>a)|\g'n'(?<n>a)|\g<-0>|\g<+0>|\g<-5>|(a)\g<-2>|\g<1a>|\g<>|\g<|\g<n|\ga|\g|(?<n>a|b\g<n>)|(?R)|(a)(?1)|(?0)|(?-1)(a)|(a)(?-1)|(?+1)(a)|(?&n)(?<n>a)|(?&1)|(?&)|(?R|(?Ra)|(?1|(?1a)|(?-a)|(?+a)|(?-i:a)|(?-9)
(a)(?(1)b|c)|(a)(?(1)b)|(a)(?(1))|(a)(?(1)|c)|(?(1)a)|(a)(?(-1)b)|(a)(?(+1)b)(c)|(?<n>a)(?(<n>)b|c)|(?<n>a)(?('n')b)|(a)(?(<1>)b)|(?(<n>)a)|(?(a)b|c)|(?(?=a)b|c)|(a)(?(1+1)b)|(a)(?(1)b|c|d)|(?(1a)b)|(?(<1a>)b)|(?(<1)b)|(?()b)|(?(|(?(1|(?(1)|(?(a)|(?(?!a))|(?(a)b)|(a)(?(1)[s]|x)|(?i)(a)(?(1)[s])|(?(*FAIL)a|b)|(?(?{x})a|b)|(?(?{x}))|(?(*FAIL))
(?~a)|(?~abc)|(?~|a|b*)|(?~|a|\O*)|(?~|a|(?:ab)*)|(?~|a|b{2,3}+)|(?~|a|b*?)|(?~|a|[b]+)|(?~|a)|(?~|)|(?~)|(?~||)|(?~|a|b|c)|(?~|(?:a|b)|\d+)|(?~|a|c)|(?~|a|(?>\w*))|(?~|a|\xe3\x81\x82*)|(?~|a|ab*)|(?~|(?|(?~|
(?{x})|(?{x}[t])|(?{x}[t]X)|(?{x}<)|(?{x}>)|(?{x}X)|(?{{a}b}})|(?{{{x}}})|(?{x}[1t])|(?{x}[])|(?{x}[t)|(?{x}[t]|(?{x}y)|(?{x})(?{y})|(?{a}[t])(?{b}[t])|(?{}|(?{}})|(?{x|(?{{x})|(?{
(*FAIL)|(*MISMATCH)|(*MAX{2})|(*MAX[t]{2,X})|(*MAX{t})(*FAIL)[t]|(*MAX{2,XY})|(*ERROR)|(*ERROR{-3})|(*COUNT)|(*COUNT[t]{<})|(*TOTAL_COUNT{X})|(*CMP{1,==,2})|(*CMP{t,<,u})(*COUNT[t])(*COUNT[u])|(*CMP{t,<,u})|(*CMP{1,a\b,2})|(*CMP{1,a\,b,2})|(*FOO)|(*1a)|(*)|(*FAIL|(*FAIL[t]|(*FAIL{})|(*FAIL{1})|(*MAX)|(*MAX{})|(*MAX{,})|(*MAX{1,2,3})|(*MAX{ 1})|(*MAX{-1})|(*MAX{+})|(*MAX{99999999999999999999})|(*ERROR{a})|(*ERROR{1}x)|(*COUNT{ab})|(*COUNT{\a})|(*COUNT{\,})|(*CMP{[t],a,2})|(*CMP{1,2})|(*CMP{1,a,2,3})|(*CMP{1,a,2,3,4,5})|a(*FAIL)*|(*FAIL[t])(*FAIL[t])|(?{x}[t])(*MAX{t})|(*MAX{u})
a b|a #x\nb|a# (|  |\ |[ ]
'''

# Extra cases that the '|'-separated table cannot hold.
MORE = [rb'a|b|c', rb'|', rb'||', rb'(a|b)*c', rb'a||b', rb'x(?:|a)', rb'[a|b]', rb'(?~|a|b)',
        b'a\nb', b'(?x)a\nb # c\nd', b'[\xe3\x81\x82-\xe3\x82\x93]', b'(?i)\xc3\x9f', b'(?i)ss',
        b'(?i)ffi', b'(?i)[\xc3\x9f]', b'(?i)[^\xc3\x9f]', b'(?i)[a-z]', b'(?i)[^a-z]',
        b'(?i)\\p{Alpha}', b'(?i)[\\x{390}]', b'(?i)[\\x{1f80}]', b'(?i)[\\x{fb00}-\\x{fb17}]',
        b'(?i)[s\\x{212a}]', b'(?<\xe3\x81\x82>a)\\k<\xe3\x81\x82>', b'\\p{\xc3\xa9}',
        b'(?<n\xff>a)', b'\x00', b'a\x00*', b'[\x00]', b'(?#\x00)',
        b'(?<aaa>)(?<bbb>)(?<ccc>)(?<ddd>)(?<eee>)(?<fff>)(?<ggg>)(?<hhh>)',
        b''.join(b'(?<g%d>x)' % i for i in range(80)),
        b'(x)' * 40, b'(?<n>x)' * 40 + b'\\k<n>', b'[a' * 3 + b']' * 3]


def hand():
    pats = []
    for line in HAND.split('\n'):
        pats.extend(p.encode() for p in split(line))
    return pats + MORE


def split(line):
    """Splits a table line at the '|' between cases: those at nesting depth 0."""
    out, cur, depth = [], '', 0
    for part in line.split('|'):
        cur = part if not cur and depth == 0 else cur + '|' + part
        depth = nesting(cur)
        if depth <= 0:
            out.append(cur)
            cur, depth = '', 0
    if cur:
        # An unclosed group takes the rest of the line: split it plainly instead.
        out.extend(cur.split('|'))
    return out


def nesting(s):
    depth, i = 0, 0
    while i < len(s):
        if s[i] == '\\':
            i += 1
        elif s[i] == '(':
            depth += 1
        elif s[i] == ')':
            depth -= 1
        i += 1
    return depth


# Patterns for branches that neither the hand table nor the generator reached.
EDGES = [rb'\g<+2147483647>', rb'()\g<+2147483646>', rb'\g<-2147483647>', rb'\k<-2147483647>',
         rb'\x{100000000}', rb'\o{77777777777}', rb'\o{100000000}', rb'\x{000000061}', rb'\x{61 -}',
         rb'[\x{61-}]', rb'\x{61-', rb'[\x{61 - 62}]', rb'\x{61 ', rb'\o{141 ', rb'a{', rb'a{1',
         rb'a{1,', rb'a{,', rb'a{,}', rb'a{,2', rb'a{x', rb'a{1,2x}', rb'a{100001}', rb'a{1,100001}',
         rb'a{3,2}', rb'a{3,2}+', rb'\400', rb'\777', rb'[\400]', rb'\000', rb'\c', rb'\c?',
         rb'\c\\', rb'\C-a', rb'\M-a', rb'[\x{110000}-\x{110001}]', rb'[a-\x{7fffffff}]',
         rb'[\xff-\x{100}]', rb'[\x{100}-\xff]', rb'(?i)[\x80-\x{10ffff}]', rb'(?i)[^\x80-\x{10ffff}]',
         rb'[^\x00-\x{10ffff}]', rb'(?i)[\x00-\x{ffffffff}]', rb'(?{})', rb'(?{a}[', rb'(?{a}[t',
         rb'(?{a}', rb'(*MAX', rb'(*MAX{', rb'(*MAX{}', rb'(*MAX{1}', rb'(*MAX{,})', rb'(*FAIL[a]',
         rb'(*ERROR{})', rb'(*ERROR{' + b'1' * 200 + rb'})', rb'(*CMP{' + b'a' * 200 + rb',==,1})',
         rb'(*CMP{a,' + b'=' * 200 + rb',1})', rb'(*COUNT[t]{X})(*CMP{t,<,5})', rb'(*CMP{t,<,5})',
         rb'(*MAX{t})', rb'(?(a', rb"(?'", rb"(?'n'a)", rb'(?', rb'(?i', rb'(?i-', rb'(?y{g})']
# Many names, so that the name table is rehashed and C's iteration order changes.
EDGES += [b''.join(b'(?<n%d>a)' % i for i in range(n)) for n in (11, 12, 60, 200, 700)]
EDGES += [b''.join(b'(?<%s>a)' % bytes([97 + i % 26, 97 + i // 26 % 26]) * (1 + i % 3)
                   for i in range(300))]
EDGES += [b'(a)' * n + rb'\k<1>' for n in (31, 32, 33, 1000)]
EDGES += [b'(' * 1 + b'(?@a)' * 40, b'(?<n>a)' * 1200 + rb'\k<n>']

FRAGMENTS = [
    'a', 'b', 'c', 's', 'S', 'k', 'x', 'é', 'ß', 'ﬀ', 'あ', 'İ', ' ', '\n', '#', '.', '^', '$', '|',
    '(', ')', '[', ']', '{', '}', '*', '+', '?', '-', '&', ',', ':', '=', '!', '<', '>', "'", '~',
    '@', '0', '1', '2', '9', 'n', 'i', 'm', '\\', '_', '"',
    '(?', '(?:', '(?=', '(?!', '(?<=', '(?<!', '(?>', '(?<n>', '(?<m>', "(?'n'", '(?#', '(?i)',
    '(?i:', '(?x)', '(?m)', '(?s)', '(?-', '(?~', '(?~|', '(?(', '(?{', '(*', '(?C)', '(?I)', '(?L)',
    '(?&n)', '(?R)', '(?1)', '(?-1)', '(?+1)', '(?P', '(?@', '(?W)', '(?a)', '(?y{g})', '(?y{w})',
    '[', '[^', '[[:', ':]]', 'alpha', 'digit', 'word', '&&', 'a-z',
    '\\w', '\\W', '\\s', '\\S', '\\d', '\\D', '\\h', '\\H', '\\b', '\\B', '\\y', '\\Y', '\\A', '\\z',
    '\\Z', '\\G', '\\K', '\\R', '\\N', '\\O', '\\X', '\\Q', '\\E', '\\p{', '\\P{', '\\p{Alpha}',
    '\\p{Word}', 'Greek', '\\x', '\\x{', '\\o{', '\\u', '\\0', '\\1', '\\2', '\\8', '\\k<', "\\k'",
    '\\g<', "\\g'", '\\c', '\\C-', '\\M-', '\\[', '\\]', '\\(', '\\)', '\\{', '\\\\', '\\n', '\\xff',
    '\\xe3', '\\x81', '\\x82', '\\101', '\\400', 'FAIL', 'MAX', 'CMP', 'ERROR', 'COUNT',
    'MISMATCH', 'TOTAL_COUNT', '41', '100', 'FF', '[t]', 'n>', '1>', '+1', '-1', '{2}', '{1,3}',
    '{,2}', '{3,}', '*?', '+?', '??', '*+', '++',
]

RAW = [b'\xff', b'\x80', b'\xc3', b'\xe3\x81', b'\xf4\x90\x80\x80', b'\xed\xa0\x80', b'\x00']

ATOMS = ['a', 'b', 'ab', 'abc', 's', 'ss', 'k', 'é', 'ß', 'あ', '.', '\\w', '\\d', '\\s', '\\h',
         '\\b', '^', '$', '\\R', '\\N', '\\O', '\\X', '\\K', '\\y', '\\p{Alpha}', '\\P{Greek}',
         '\\x41', '\\x{3042}', '\\x{61 62}', '\\101', '\\Qa+\\E', '\\n', ' ', '(?#c)', '# c\n',
         '\\1', '\\2', '\\k<n>', '\\k<n+1>', '\\g<n>', '\\g<1>', '(?&n)', '(?R)', '(*FAIL)',
         '(*MAX[t]{2})', '(*COUNT[u]{<})', '(*CMP{t,<,u})', '(*ERROR)', '(?{c}[v])', '(?~|)']
CC_ATOMS = ['a', 'b', 'z', 's', 'k', 'é', 'ß', 'ﬁ', 'あ', 'ん', '0', '9', '-', '^', '&&', '[', ']',
            '\\w', '\\W', '\\d', '\\s', '\\S', '\\h', '\\p{Greek}', '\\P{Alpha}', '[:alpha:]',
            '[:^space:]', '[:punct:]', '\\x41', '\\x{100}', '\\x{41 43-45}', '\\101', '\\200',
            '\\xe3\\x81\\x82', '\\n', '\\]', '\\-']
GROUPS = ['(', '(?:', '(?=', '(?!', '(?<=', '(?<!', '(?>', '(?<n>', '(?<m>', '(?i:', '(?x:',
          '(?s:', '(?m:', '(?-i:', '(?~', '(?~|a|', '(?(1)', '(?(<n>)', '(?(?=a)', '(?(a)',
          '(?(*FAIL)', '(?W:', '(?P:', '(?C:', '(?I:']
QUANTS = ['', '', '', '*', '+', '?', '*?', '+?', '??', '*+', '++', '?+', '{2}', '{2,}', '{1,3}',
          '{,2}', '{0}', '{1}', '{1,1}', '{3,2}', '{2}?', '{2,3}+', '{1000}']


def random_cc(r, depth):
    body = ''
    for _ in range(r.randint(1, 5)):
        x = r.random()
        if x < 0.25:
            body += r.choice(CC_ATOMS) + '-' + r.choice(CC_ATOMS)
        elif x < 0.3 and depth < 2:
            body += random_cc(r, depth + 1)
        else:
            body += r.choice(CC_ATOMS)
    return '[' + ('^' if r.random() < 0.25 else '') + body + ']'


def random_tree(r, depth):
    branches = []
    for _ in range(r.choice([1, 1, 1, 2, 3])):
        seq = ''
        for _ in range(r.randint(0, 4)):
            x = r.random()
            if x < 0.2 and depth < 3:
                term = r.choice(GROUPS) + random_tree(r, depth + 1) + ')'
            elif x < 0.35:
                term = random_cc(r, 0)
            elif x < 0.38:
                term = r.choice(['(?i)', '(?x)', '(?m)', '(?-i)', '(?s)', '(?C)', '(?I)', '(?L)'])
            else:
                term = r.choice(ATOMS)
            seq += term + r.choice(QUANTS)
        branches.append(seq)
    return '|'.join(branches)


def random_soup(r):
    out = b''
    for _ in range(r.randint(1, 14)):
        if r.random() < 0.02:
            out += r.choice(RAW)
        else:
            out += r.choice(FRAGMENTS).encode()
    return out


def mutate(r, pool):
    """A hand-written pattern with a few bytes deleted, doubled or spliced in."""
    p = r.choice(pool)
    for _ in range(r.randint(1, 3)):
        i = r.randrange(len(p) + 1)
        j = min(len(p), i + r.randint(1, 4))
        x = r.random()
        if x < 0.25:
            p = p[:i] + p[j:]
        elif x < 0.4:
            p = p[:j] + p[i:]
        elif x < 0.55:
            p = p[:i]
        elif x < 0.8:
            p = p[:i] + r.choice(FRAGMENTS).encode() + p[i:]
        else:
            q = r.choice(pool)
            p = p[:i] + q[r.randrange(len(q) + 1):]
    return p[:4000]


def random_options(r):
    x = r.random()
    if x < 0.55:
        return 0
    if x < 0.65:
        return IGNORECASE
    if x < 0.95:
        return r.choice(OPTIONS)
    return r.choice(OPTIONS) | r.choice(OPTIONS)


def cases(count, seed=1):
    r = random.Random(seed)
    for p in hand():
        for enc in ('utf8', 'ascii'):
            for o in (0, IGNORECASE, EXTEND, MULTILINE | SINGLELINE, CAPTURE_GROUP,
                      DONT_CAPTURE_GROUP):
                yield enc, o, 0, p
    for p in EDGES:
        for enc in ('utf8', 'ascii'):
            for o in (0, IGNORECASE, CAPTURE_GROUP):
                yield enc, o, 0, p
    for p in hand():
        for depth in (1, 2, 3, 4, 6):
            yield 'utf8', 0, depth, p
    for p in (b'(' * 5000, b'(' * 5000 + b')' * 5000, b'(?:' * 2000 + b')' * 2000,
              b'[' * 5000, b'a' + b'*' * 5000):
        yield 'utf8', 0, 0, p
        yield 'utf8', 0, 1024, p
    pool = [p for p in hand() if p] + [p for p in EDGES if len(p) < 200]
    for i in range(count):
        enc = 'ascii' if r.random() < 0.1 else 'utf8'
        depth = r.choice([2, 3, 5, 8]) if r.random() < 0.03 else 0
        if i % 3 == 0:
            p = mutate(r, pool)
        elif i % 3 == 1:
            p = random_tree(r, 0).encode()
            # Damage some of the well-formed ones.
            if r.random() < 0.15 and p:
                k = r.randrange(len(p))
                p = p[:k] + p[k + 1:] if r.random() < 0.5 else p[:k]
        else:
            p = random_soup(r)
        yield enc, random_options(r), depth, p
