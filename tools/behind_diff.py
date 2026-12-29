"""behind_diff.py <count> <seed> [--shared]: look-behinds, and starts in characters, in text that is not well-formed."""
import random, sys
import search_diff as sd
R = sys.argv; count, seed = int(R[1]), int(R[2])
IN = ['[^,]','.','\\W','\\w','é','İ','[é,]','[[:^digit:]]','a','(?:a|é)','(?:ab|é)','[^a]','あ','\\S','x|..','(?m:.)','\\b','^','\\H','(?i:k)','..']
REST = ['İ','é','a','ab','é1','[é,]','[,;]','\\w','\\W','.','[a-f]+1','a+b','x*,','(a)|é','(?:a|b)c','é+','(?i:ab)','[^,]*,','.*é','\\d{2}','あ|い','漢字','']
def cases(n, s):
    r = random.Random(s)
    raw = [b'\xe3', b'\xf0', b'\xc3', b'\xc4', b'\x80', b'\xb0', b'\xa9', b'\xe3\x81', b'\xf0\x9f', b'\xff', b'\xf0\x9f\x98', b'\xc4\xb0', b'\xc3\xa9', 'あ'.encode(), '漢字'.encode(), b'a', b'ab', b'b', b'1', b'2', b',', b'x', b'k', b'G', b' ', b'\n', b'c', b'aaaaaaaaaaaaaaaaaa', b'11111111111111111']
    for _ in range(n):
        lb = r.choice(['(?<=%s)','(?<=%s)','(?<!%s)','(?<=%s|a)']) % r.choice(IN)
        rest = r.choice(REST)
        pat = r.choice(['\\G','\\G','\\G','','','','\\A','^','(?:a|)','\\G.?','(?:\\G|x)','a?','[ab]']) + lb + rest + r.choice(['','','','$','\\z','\\Z','b',lb + '.'])
        copt = sd.CAPTURE_GROUP
        for o in (1,2,4,8,16,32):
            if r.random() < .06: copt |= o
        if r.random() < .15: copt |= 1 << r.choice([15,16,17,18,19])
        for _ in range(3):
            sub = b''.join(r.choice(raw) for _ in range(r.randint(1, 9)))
            yield ('ascii' if r.random() < .08 else 'utf8'), copt, 0, r.choice([0,3,5,17]+[2000]*8), r.choice([10,100]+[20000]*8), r.choice([0]*8+[5,17,160,320]), r.choice([0]*6+[1,2,3]), pat.encode(), sub
sd.cases = cases
sys.argv = ['search_diff', '--count', str(count), '--seed', str(seed)] + R[3:]
sd.main()
