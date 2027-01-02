#!/usr/bin/env python3
"""Compares the port's search with reference/src's on many pattern and subject pairs: the result
and every capture span from every start offset, with a region, without, and with one again. Linux;
needs gcc.

    tools/search_diff.py [--count N] [--seed S] [--shared] [--state] [--primed] [--show N]

Exits 1 on a difference. A case that crashes or hangs the C is counted and left out.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import os
import random
import re
import subprocess
import sys

from gen_patterns import cases as compile_cases
from parse_diff import build, port

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, 'target', 'reference')

IGNORECASE, EXTEND, MULTILINE, SINGLELINE, FIND_LONGEST, FIND_NOT_EMPTY = 1, 2, 4, 8, 16, 32
CAPTURE_GROUP = 256
NOTBOL, NOTEOL, VALIDITY = 1 << 9, 1 << 10, 1 << 12
NOT_BEGIN_STRING, NOT_END_STRING, NOT_BEGIN_POSITION = 1 << 22, 1 << 23, 1 << 24
WHOLE_STRING = 1 << 26

CHARS = ['a', 'a', 'a', 'b', 'b', 'c', 'd', 'x', 'y', 's', 'S', 'k', 'A', 'B', '0', '1', '9', '_',
         ' ', ' ', '\n', '\r', '\t', '.', ',', '-', '(', ')', '@', "'", ':', '/',
         'é', 'É', 'ß', 'ẞ', 'ﬀ', 'ﬁ', 'ſ', 'K', 'İ', 'ı', 'あ', 'い', 'ア', '漢', '１', 'ǅ', 'ΐ', 'ᾀ',
         '\u0301', '\u200d', '\u00a0', '\u2028', '\u0085', '\U0001f600', '\U0001f468', '\U0001f1fa',
         '\U0001f1f8', '\u1100', '\u1161', '\u0600', '\u0903', 'א', '"', 'f', 'i', 't']
RAW = [b'\xff', b'\x80', b'\xc3', b'\xe3\x81', b'\xf0', b'\x00']


def literal(r):
    return r.choice(['a', 'b', 'c', 'x', 's', 'k', 'é', 'ß', 'あ', '漢', ' ', 'ab', 'abc', 'abcab',
                     'ss', 'st', 'ffi', 'あい', 'the quick', '\U0001f600', '0', '12', '-', '\\.',
                     'aaaaaaaaaa', 'abcdefghijklmnopqrstuvwxyz', 'ab\\n', 'é1', 'İ'])


def atom(r, depth, names):
    x = r.random()
    if x < 0.34:
        return literal(r)
    if x < 0.50:
        return r.choice(['.', '\\w', '\\W', '\\d', '\\D', '\\s', '\\S', '\\h', '\\R', '\\N', '\\O',
                         '\\X', '[ab]', '[^ab]', '[a-z]', '[^a-z]', '[a-zé]', '[^a-zé]', '[あ-ん]',
                         '[^あ]', '[[:alpha:]]', '[[:^digit:]]', '\\p{Hiragana}', '\\P{Alpha}',
                         '[\\w\\s]', '[aé\\x{100}-\\x{200}]', '[^\\x00-\\x7f]', '(?s:.)', '\\n',
                         '\\xff', '\\x80', '[s\\x{212a}]'])
    if x < 0.60:
        return r.choice(['^', '$', '\\A', '\\z', '\\Z', '\\b', '\\B', '\\G', '\\y', '\\Y', '\\K',
                         '(?m:^)', '(?-m:$)'])
    if x < 0.68 and names[0]:
        n = r.randint(1, names[0])
        return r.choice(['\\%d' % n, '\\k<%d>' % n, '(?(%d)a|b)' % n, '(?(%d)c)' % n,
                         '\\k<-1>', '(?i)\\%d' % n])
    if x < 0.72 and names[1]:
        n = r.choice(names[1])
        return r.choice(['\\k<%s>' % n, '\\g<%s>' % n, '(?(<%s>)x|y)' % n, '\\k<%s+0>' % n,
                         '\\k<%s-1>' % n, '\\k<%s+1>' % n, '(?&%s)' % n])
    if x < 0.74:
        return r.choice(['(*FAIL)', '(*MISMATCH)', '(*MAX{2})', '(*MAX[t]{3})', '(*MAX{1,<})',
                         '(*COUNT[u])', '(*COUNT[t]{<})', '(*TOTAL_COUNT[u]{X})', '(*CMP{t,<,u})',
                         '(*CMP{t,!=,2})', '(*CMP{1,>=,2})', '(*ERROR)', '(*ERROR{-999})',
                         '(?{c})', '(?{c}<)', '(*MAX{t})', '(*FAIL[t])'])
    if x < 0.76:
        return r.choice(['\\g<0>?', '(?R)?', '\\g<1>', '\\g<-1>'])
    if depth <= 0:
        return literal(r)
    kind = r.choice(['(', '(', '(', '(?:', '(?:', '(?<n>', '(?=', '(?!', '(?<=', '(?<!', '(?>',
                     '(?i:', '(?~', '(?~|', '(?(?=a)', '(?m:', '(?x:', '(?W:', '(?y{w})(?:'])
    if kind == '(':
        names[0] += 1
    name = None
    if kind == '(?<n>':
        name = r.choice(['n', 'm', 'o'])
        kind = '(?<%s>' % name
    body = expr(r, depth - 1, names)
    if name:
        names[1].append(name)
    if kind == '(?~|':
        return '(?~|%s|%s)' % (literal(r), body)
    if kind == '(?y{w})(?:':
        return kind + body + ')'
    return kind + body + ')'


def term(r, depth, names):
    a = atom(r, depth, names)
    if r.random() < 0.35:
        a += r.choice(['*', '+', '?', '*?', '+?', '??', '*+', '++', '?+', '{2}', '{2,}', '{1,3}',
                       '{,2}', '{0}', '{3,5}?', '{2,3}+', '{0,}', '{10,}', '{5}', '*', '+'])
    return a


def expr(r, depth, names):
    alts = []
    for _ in range(r.choice([1, 1, 1, 2, 2, 3])):
        alts.append(''.join(term(r, depth, names) for _ in range(r.choice([0, 1, 1, 2, 2, 3, 4]))))
    return '|'.join(alts)


def pattern(r):
    p = expr(r, r.choice([1, 2, 2, 3]), [0, []])
    if r.random() < 0.08:
        p = r.choice(['(?i)', '(?m)', '(?x)', '(?i)']) + p
    # Aimed at the optimizer and the anchors.
    if r.random() < 0.15:
        p = r.choice(['^', '\\A', '\\G', '.*', '(?m).*', '\\b', '']) + literal(r) + p
    if r.random() < 0.10:
        p = p + literal(r) + r.choice(['$', '\\z', '\\Z', '', '\\b'])
    if r.random() < 0.05:
        p = r.choice(['.*', '.{2,4}', '\\w+', '\\d*', '[ab]?']) + literal(r) + p
    return p


# What the random patterns reach too rarely: recursion, levels, empty repeats and the optimizer.
AIMED = [p.encode() for p in (
    r'\A(?<n>a|\((?<m>\g<n>)*\))\z', r'\A(?<a>|.|(?:(?<b>.)\g<a>\k<b+0>))\z', r'(?<n>a\g<n>?b)',
    r'(?<n>(?:\g<n>x|y)*)', r'(?<n>(a)(?:\g<n>)?\k<n+1>)', r'(?<n>(?<m>.)(?:\g<n>|)\k<m-0>)',
    r'(?<n>[ab](?:\g<n>)?\k<n+1>)', r'(?<n>(?<m>[ab])(?(<m+0>)x|y)\g<n>?)', r'(?<n>(?<m>a)?(?(<m+1>)b)\g<n>?c)',
    r'(?<n>x(?<m>a|b|)*\g<n>?y)', r'(?<n>(?<m>a*)*\g<n>?\k<m>)', r'(?<n>(?<m>|a)*?b\g<n>??\k<m+1>)',
    r'(?<n>(?:(?<m>)|(?<o>a))*\k<m>x\g<n>?)', r'(?<n>(?<m>\g<n>?)*z)\k<m>', r'(?<n>(?:a|\g<n>b){0,3}c)',
    r'(?<n>(?:a(?=\g<n>)|b){2,4}?)', r'(?<n>(?>a\g<n>?)b?)', r'(?<n>(?<=a)b|a\g<n>)', r'(?<n>(?~ab)c\g<n>?)',
    r'\((?<n>\((?:\g<n>)?\))\)', r'(?<n>\(\g<n>?\))', r'(?<n>(?<m>\()\g<n>?\)\k<m+0>?)',
    r'(a*)*\1', r'(a*|b)*\1', r'(?:()|())*\1\2', r'(?:(a)|())*?\2', r'((a)*)*\2', r'(a|()){2,}\2',
    r'(?:(a)|(b)|())*\1\2\3x', r'((?:(a)|b|)*?)\2c', r'(?:(a*)|(b*))+\1\2', r'(?:x()|y()){2,5}\1\2',
    r'(?<n>a)(?<n>b)?\k<n>+', r'(?i)(?<n>a)(?<n>s)\k<n>', r'(?<n>a)|(?<n>b)c\k<n>',
    r'abc', r'abcab', r'a.cab', r'[ab]abc', r'.{0,3}abc', r'.{3}abc', r'\w+@\w+', r'abc$', r'abc\z',
    r'abc\Z', r'a.*c$', r'[ab]c\Z', r'^abc', r'\Aabc', r'\Gabc', r'(?m)^abc$', r'(?:^|x)abc',
    r'\d*abc', r'[ab]*\d', r'x?y?abc', r'(?:ab){2,}c', r'ab(?=c)', r'.*abc', r'.*abc.*', r'(?m).*abc',
    r'(?i)abc', r'(?i)ss', r'(?i)\xc3\x9fx', r'(?i)st', r'あい', r'x*あい', r'[^a]あ', r'.é',
    r'$', r'\z', r'\Z', r'a?$', r'\n?\z', r'(?:abc)?$', r'[xy]$', r'ab.{2}$', r'(?<=ab)$', r'\b$',
    r'(?<=abc)d', r'(?<!abc)d', r'(?<=a|bc)x', r'(?<=(a)\1)x', r'\y\X\y', r'(?y{w})\y\w+\y', r'\X\X',
    r'\K|a', r'ab\Kc', r'(?=a\Kb)ab', r'a*', r'a*?', r'', r'(?=)', r'.*', r'\G\w', r'(?~abc)d',
    r'(?~|abc|\w*)', r'x(?~|y)z', r'(?~|a)bcd(?<=cd)', r'(?~|abc)\w+', r'(?~|)', r'(*FAIL)|a',
    r'(?:a(*MAX{2})|b)*c', r'(?:(*COUNT[t]{X})a)*(*CMP{t,<,3})', r'(?:(*TOTAL_COUNT[t]{<})a)*?(*CMP{t,==,1})b',
    r'(?:a(*MAX[u]{3,<}))*\w(*MAX{u})', r'(?:ab)*(*ERROR{-3})', r'a(*MISMATCH)|b', r'(?:(*ERROR{-1})a|b)',
)]
AIMED_SUBJECTS = ['', 'a', 'b', 'ab', 'aab', 'aabb', 'abab', 'abba', 'aaabbbccc', '((a)a)', '(()(a))',
                  'xaxbyy', 'aaaa', 'aaabc', 'bbc', 'abbbc', 'aaxy', 'ccd', 'ab\\nabc', '(xax)', 'ssSſ', 'sssß', 'xyxy', 'abcabcabc', 'ababc\n', 'zabc\n', 'abc\nabc', 'aaaxbbbbx',
                  'abccba', 'level', 'xxxabcd@abc', 'ss ß st ﬆ', 'xxあいい', 'ééé', 'aaaaaaaaaaaaaaaaaaaaaaaab',
                  'cccczzzz', 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbabc']


# Around the nesting limit of calls, 20.
AIMED_SUBJECTS += ['(' * n + ')' * n for n in range(17, 25)]


def subject(r, pat):
    lits = [c for c in pat.decode('utf-8', 'replace') if c.isalnum() or c in ' .-']
    pool = CHARS + lits * 12
    x = r.random()
    if x < 0.04:
        n = r.randint(100, 1200)
        unit = ''.join(r.choice(pool) for _ in range(r.randint(1, 6)))
        s = (unit * (n // len(unit) + 1))[:n]
        if r.random() < 0.5:
            s += ''.join(r.choice(pool) for _ in range(5))
    else:
        s = ''.join(r.choice(pool) for _ in range(r.choice([0, 1, 2, 3, 4, 6, 8, 12, 18, 30])))
    b = s.encode('utf-8', 'ignore')
    if x > 0.97:
        i = r.randint(0, len(b))
        b = b[:i] + r.choice(RAW) + b[i:]
    return b


def limits(r):
    retm = r.choice([0, 1, 2, 5, 20, 100, 1000] + [100000] * 40)
    rets = r.choice([0] * 30 + [1, 10, 100, 1000])
    stack = r.choice([0] * 30 + [1, 2, 10, 50, 159, 160, 161, 200, 320, 321, 500, 1000])
    return retm, rets, stack


def cases(count, seed):
    r = random.Random(seed)
    pool = None
    for i in range(count):
        enc, copt, sopt = 'utf8', CAPTURE_GROUP, 0
        aimed = r.random() < 0.06
        if aimed:
            pat = r.choice(AIMED)
        elif r.random() < 0.08:
            if pool is None:
                pool = list(compile_cases(20000, seed))
            enc, copt, _, pat = r.choice(pool)
        else:
            pat = pattern(r).encode()
            if r.random() < 0.02:
                enc = 'ascii'
        if r.random() < 0.45:
            for o in (IGNORECASE, EXTEND, MULTILINE, FIND_LONGEST, FIND_NOT_EMPTY, SINGLELINE):
                if r.random() < 0.2:
                    copt |= o
        if r.random() < 0.1:
            copt &= ~CAPTURE_GROUP
        if r.random() < 0.08:
            # IS_ASCII options: ignore case, word, digit, space, posix
            copt |= 1 << r.choice([15, 16, 16, 17, 18, 19])
        if r.random() < 0.08:
            sopt = r.choice([NOTBOL, NOTEOL, VALIDITY, NOT_BEGIN_STRING, NOT_END_STRING,
                             NOT_BEGIN_POSITION, WHOLE_STRING])
        mode = r.choice([0] * 14 + [1, 2, 3])
        for _ in range(3):
            retm, rets, stack = limits(r)
            s = subject(r, pat)
            if aimed and r.random() < 0.7:
                s = r.choice(AIMED_SUBJECTS).encode()
                if r.random() < 0.3:
                    s = s + r.choice(AIMED_SUBJECTS).encode()
            # Long subjects and no limit can take the C for ever.
            if len(s) > 60:
                retm = min(retm, 2000)
                rets = rets or 20000
            yield enc, copt, sopt, retm, rets, stack, mode, pat, s


def with_stack_limit(case):
    """Gives a case a stack limit if the C may never end without one: in malformed text a look-behind
    can end before the place that it is at, so a loop with one can go back to where its last round
    began. No attempt fails there, so no retry limit stops it, and the stack grows for ever."""
    enc, stack, pat, s = case[0], case[5], case[7], case[8]
    if stack or enc == 'ascii' or not (b'(?<=' in pat or b'(?<!' in pat):
        return case
    try:
        s.decode()
    except UnicodeDecodeError:
        return case[:5] + (1000000,) + case[6:]
    return case


def run(program, lines, timeout, args=(), batch=2000):
    """One output line per input line; a crashed or hung line is reported as CRASH."""
    out = []
    while len(out) < len(lines):
        rest = lines[len(out):len(out) + batch]
        try:
            p = subprocess.run([program, *args], input=''.join(rest).encode(), capture_output=True,
                               timeout=timeout)
            stdout, status = p.stdout, p.returncode
        except subprocess.TimeoutExpired as e:
            stdout, status = e.stdout or b'', 'hang'
        got = stdout.decode().split('\n')[:-1]
        out.extend(got[:len(rest)])
        if len(got) < len(rest):
            if status == 0:
                sys.exit('%s stopped early' % program)
            out.append('CRASH %s' % status)
    return out


LIMIT_ERRORS = {'-15', '-17', '-18'}
STATE_RE = re.compile(r'#[^/\s]*')


def strip_state(line):
    return STATE_RE.sub('', line)


def split_outcomes(line):
    """Splits a search_dump 'R ...' line (after stripping '#state') into per-call outcomes."""
    toks = line.split()
    if not toks or toks[0] != 'R':
        return None
    out = []
    i = 1
    while i + 1 < len(toks):
        parts = toks[i].split('/')
        if len(parts) < 2:
            return None
        out.append(parts[0])
        out.append(parts[1])
        out.append(toks[i + 1])
        i += 2
    return out


def split_states(line):
    """Extracts the per-call '#state' annotation (or '') for each call in a search_dump 'R ...' line."""
    toks = line.split()
    if not toks or toks[0] != 'R':
        return None
    out = []
    i = 1
    while i + 1 < len(toks):
        parts = toks[i].split('/')
        if len(parts) < 2:
            return None
        for item in (parts[0], parts[1], toks[i + 1]):
            m = STATE_RE.search(item)
            out.append(m.group(0) if m else '')
        i += 2
    return out


def rewrite_limits(line, ca):
    parts = line.split()
    retm, rets, stack = int(parts[3]), int(parts[4]), int(parts[5])
    if '-17' in ca:
        retm = max(retm, 100000)
        rets = max(rets, 500000) if rets else 500000
    if '-18' in ca:
        rets = max(rets, 500000)
    if '-15' in ca:
        stack = max(stack, 100000)
        rets = max(rets, 500000) if rets else 500000
    parts[3] = str(retm)
    parts[4] = str(rets)
    parts[5] = str(stack)
    return ' '.join(parts) + '\n'


def run_parallel(program, lines, timeout, args=(), batch=200):
    """Runs independent batches concurrently, preserving output order."""
    workers = min(8, os.cpu_count() or 1)
    if workers <= 1 or len(lines) <= batch:
        return run(program, lines, timeout, args, batch=batch)
    chunks = [lines[i:i + batch] for i in range(0, len(lines), batch)]
    out = []
    with ThreadPoolExecutor(max_workers=workers) as pool:
        for got in pool.map(lambda c: run(program, c, timeout, args, batch=batch), chunks):
            out.extend(got)
    return out


def compare_results(lines, c_out, rs_out, extra, c_exe):
    """Differential oracle:
    - With 'full' in extra (`force_full`), require exact line equality with C including all
      kept-stack '#state' annotations (no ADR-0006 limit or state relaxation).
    - Otherwise (ADR-0006):
      * When neither C nor port hits a limit (-15, -17, -18), require exact outcome equality;
        when 'state' is also in extra, fail if C left '#-' (no kept stack) while port leaked a
        kept stack.
      * When C hits a limit and port succeeds, re-run C with unlimited retries/stack and require
        port's answer to equal unlimited C (unless even unlimited C hits a limit/hangs).
      * When port hits -15 in --shared mode where C succeeded only via cross-search kept-stack
        carryover, verify that a fresh C search with the same limits also hits -15.
    Returns (crashes, diffs, relaxed_verified, relaxed_capped).
    """
    crashes, diffs = [], []
    need_unlim = []
    need_fresh = []
    full_mode = 'full' in extra
    check_state = 'state' in extra
    reuses_mp = 'shared' in extra or not check_state

    for idx, (line, a, b) in enumerate(zip(lines, c_out, rs_out)):
        if a.startswith('CRASH'):
            crashes.append((idx, a, b))
            continue
        if full_mode:
            if a != b:
                diffs.append((idx, a, b))
            continue
        sa, sb = strip_state(a), strip_state(b)
        if sa == sb:
            if check_state and a != b:
                st_a, st_b = split_states(a), split_states(b)
                ca = split_outcomes(sa)
                if (st_a is None or st_b is None or ca is None
                        or len(st_a) != len(st_b) or len(st_a) != len(ca)):
                    diffs.append((idx, a, b))
                elif any(cx not in LIMIT_ERRORS and xa == '#-' and xb != '#-'
                         for cx, xa, xb in zip(ca, st_a, st_b)):
                    diffs.append((idx, a, b))
            continue
        if b.startswith('CRASH') or sa == 'E' or sb == 'E':
            diffs.append((idx, a, b))
            continue
        ca, pb = split_outcomes(sa), split_outcomes(sb)
        if ca is None or pb is None or len(ca) != len(pb):
            diffs.append((idx, a, b))
            continue
        st_a = split_states(a) if check_state else None
        st_b = split_states(b) if check_state else None
        if check_state and (st_a is None or st_b is None or len(st_a) != len(ca) or len(st_b) != len(pb)):
            diffs.append((idx, a, b))
            continue
        hard = False
        unlim = False
        fresh = False
        for k, (cx, px) in enumerate(zip(ca, pb)):
            if check_state and cx not in LIMIT_ERRORS and px not in LIMIT_ERRORS:
                if st_a[k] == '#-' and st_b[k] != '#-':
                    hard = True
                    break
            if cx == px:
                continue
            if cx in LIMIT_ERRORS:
                if px not in LIMIT_ERRORS:
                    unlim = True
            elif reuses_mp and px == '-15':
                fresh = True
            else:
                hard = True
                break
        if hard:
            diffs.append((idx, a, b))
        else:
            if unlim:
                need_unlim.append((idx, line, a, b, ca, pb))
            if fresh:
                need_fresh.append((idx, line, a, b, ca, pb))

    relaxed_verified, relaxed_capped = 0, 0
    if need_unlim:
        # Lift only the limit(s) C actually hit, capping exponential ReDoS and malformed-UTF-8
        # lookbehind loops in milliseconds instead of minutes.
        ulines = [rewrite_limits(item[1], item[4]) for item in need_unlim]
        uniq_ulines = list(dict.fromkeys(ulines))
        uargs = [x for x in extra if x == 'primed']
        u_map = dict(zip(uniq_ulines, run_parallel(c_exe, uniq_ulines, 15, uargs, batch=200)))
        for (idx, _line, a, b, ca, pb), uline in zip(need_unlim, ulines):
            u = u_map[uline]
            if u.startswith('CRASH'):
                relaxed_capped += 1
                continue
            ua = split_outcomes(strip_state(u))
            if ua is None or len(ua) != len(pb):
                diffs.append((idx, a, b))
                continue
            ok = True
            capped = False
            for cx, px, ux in zip(ca, pb, ua):
                if cx in LIMIT_ERRORS and px not in LIMIT_ERRORS:
                    if ux in LIMIT_ERRORS:
                        capped = True
                    elif ux != px:
                        ok = False
                        break
            if not ok:
                diffs.append((idx, a, b))
            elif capped:
                relaxed_capped += 1
            else:
                relaxed_verified += 1

    if need_fresh:
        flines = [item[1] for item in need_fresh]
        uniq_flines = list(dict.fromkeys(flines))
        # 'state' without 'shared' gives each start offset a fresh MatchParam in search_dump.
        f_map = dict(zip(uniq_flines, run_parallel(c_exe, uniq_flines, 60, ['state'], batch=200)))
        failed_idx = {d[0] for d in diffs}
        for (idx, fline, a, b, ca, pb) in need_fresh:
            if idx in failed_idx:
                continue
            f = f_map[fline]
            fa = split_outcomes(strip_state(f)) if not f.startswith('CRASH') else None
            if fa is None or len(fa) != len(pb):
                diffs.append((idx, a, b))
                continue
            # Where C hit a limit too, which of them the port names does not matter.
            ok = all(fx == '-15' for cx, px, fx in zip(ca, pb, fa)
                     if px == '-15' and cx not in LIMIT_ERRORS)
            if not ok:
                diffs.append((idx, a, b))

    return crashes, diffs, relaxed_verified, relaxed_capped


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--count', type=int, default=100000, help='patterns; 3 subjects each')
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--show', type=int, default=12)
    ap.add_argument('--shared', action='store_true',
                    help='one match parameter for all the cases, mostly with small stack limits')
    ap.add_argument('--state', action='store_true',
                    help='use a fresh match parameter per start offset, pre-warm patterns, and '
                    'check kept-stack #state (exact with --full; no leaked stack without --full)')
    ap.add_argument('--full', action='store_true',
                    help='force the full VM (bypass one_pass) and require exact outcome and '
                    '#state equality with C')
    ap.add_argument('--primed', action='store_true',
                    help='without --shared: each parameter has the stack of a search before, for as '
                    'many groups')
    args = ap.parse_args()
    build('search_dump')

    all_cases = list(cases(args.count, args.seed))
    extra = []
    if args.shared:
        extra = ['shared']
        r = random.Random(args.seed)
        all_cases = [c[:5] + (r.choice([0, 0, 50, 200, 320, 321, 400, 640, 1000, 2000]),) + c[6:]
                     for c in all_cases]
        # After a search that met a limit the port may leave its light matcher out for some time,
        # with a pattern at the same address. Searches without an attempt run that down, and leave
        # the stack as it is.
        filler = ('utf8', CAPTURE_GROUP, 0, 100000, 0, 0, 0, b'zq[ab]', b'.' * 40)
        all_cases = [x for c in all_cases
                     for x in ((c, filler) if c[5] and r.random() < 0.75 else (c,))]
    all_cases = [with_stack_limit(c) for c in all_cases]
    if args.state:
        extra.append('state')
    if args.primed:
        extra.append('primed')
    if args.full:
        extra.append('full')
    lines = ['%s %d %d %d %d %d %d %s %s\n' % (c[:7] + (c[7].hex() or '-', c[8].hex() or '-'))
             for c in all_cases]
    c_exe = os.path.join(OUT, 'search_dump')
    c_extra = [x for x in extra if x != 'full']
    c = run(c_exe, lines, 120, c_extra)
    rs = run(port('search_dump'), lines, 300, extra)

    refused, searches, matches, errors = 0, 0, 0, {}
    for a in c:
        if a.startswith('CRASH'):
            continue
        if a == 'E':
            refused += 1
        else:
            for t in a.split()[1:]:
                searches += 1
                head = re.split('[=?/!#]', t)[0]
                if '=' in t:
                    matches += 1
                elif head != '-1':
                    errors[head] = errors.get(head, 0) + 1

    raw_crashes, raw_diffs, verified, capped = compare_results(lines, c, rs, extra, c_exe)
    crashes = [(all_cases[i], a, b) for i, a, b in raw_crashes]
    diffs = [(all_cases[i], a, b) for i, a, b in raw_diffs]

    print('%d cases, %d refused by onig_new, %d start offsets, %d matched, %d C crashes or hangs, '
          '%d differences (%d relaxed-limit wins verified vs unlimited C, %d capped in unlimited C)'
          % (len(all_cases), refused, searches, matches, len(crashes), len(diffs), verified, capped))
    print('search errors:', sorted(errors.items()))
    for case, a, b in crashes[:5]:
        print('C crashed:', case, a, 'port:', b[:80])
    port_crashes = sum(1 for _, _, b in diffs if b.startswith('CRASH'))
    print('port crashes:', port_crashes)
    diffs.sort(key=lambda d: (len(d[0][7]) + len(d[0][8])))
    for case, a, b in diffs[:args.show]:
        x, y = a.split(), b.split()
        i = next((i for i, (p, q) in enumerate(zip(x, y)) if p != q), min(len(x), len(y)))
        print('--- %s copt=%d sopt=%d retry=%d/%d stack=%d mode=%d %r %r'
              % (case[:7] + (case[7][:200], case[8][:80])))
        print('  start #%d  C %s  port %s' % (i - 1, x[i:i + 2], y[i:i + 2]))
    sys.exit(1 if diffs else 0)


if __name__ == '__main__':
    main()
