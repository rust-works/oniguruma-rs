#!/usr/bin/env python3
"""As search_diff.py, for patterns that start with a loop, lazy loops, long runs, malformed text.

    tools/run_diff.py [--count N] [--seed S] [--shared] [--show N]
"""
import random
import search_diff as sd
ONE = ['a','a','b','\\w','\\W','\\d','[ab]','[^,]','[^a]','.','(?m:.)','[a-zé]','[^é]','[あ-ん]','\\s','\\S','\\D','\\p{L}','[é]','[^\\x00-\\x7f]','(?a:\\w)','(?a:\\W)','\\h','é','[\\x80-\\x{ff}]']
Q = ['+','+','*','{2,}','{3,}','+?','*?','++','*+','{2,}?','{1,3}','{2,5}?']
REST = ['b','c','ab','a1','\\w\\d','@','$','\\b','\\B','\\z','\\Z','^','(?=b)','(?!b)','(?<=b)c','(?<!a)c','(?<=ab)1','(?:b|c)1','(?:,a+)+x','(b)?c','b*c','.c','\\K1','\\G','(?:a*)*c','(?:ab?)+1','[^a]1','é','あ1','\\Rb','.*c','.*?c','[^,]*?c1','(?:x|,)?1','(?>b|bc)1','\\X1','(?:\\w,)*1','','\\1c','a{2}c']
PRE = ['']*9+['(?=a)','\\G','^','(?:)','\\A','(?<=a)','(?<!b)','\\K','\\b','(?:^|,)','x?']
RAW = [b'\xe3', b'\xf0', b'\xc3', b'\x80', b'\xa9', b'\xe3\x81', b'\xf0\x9f', b'\xf5', b'\xff', b'\xc0', b'\xed\xa0\x80', b'\xf4\xbf\xbf\xbf', b'\xf0\x9f\x98']
GOOD = [b'a',b'a',b'aa',b'aaa',b'aaaaaaaaaaaaaaaaaaaaaaa',b'b',b'ab',b'c',b'1',b'11',b',',b'x',b' ',b'\n',b'\r\n',b'@','é'.encode(),'あ'.encode(),'あいう'.encode()*5,'é'.encode()*20,'\U0001f600'.encode(),('\U0001f600'*9).encode(),'漢'.encode(),b'ac',b'a1',b'c1',b'b1']
def cases(n, s):
    r = random.Random(s)
    for _ in range(n):
        o, q = r.choice(ONE), r.choice(Q); lp = o+q
        lp = r.choice(['%s']*6+['(%s)','((%s))','(?:%s)+','(?>%s)',o+'%s',o+o+'%s','(?i:%s)']) % lp
        pat = r.choice(PRE)+lp+r.choice(REST)+r.choice(['']*5+REST)
        if r.random() < .1: pat += '|'+r.choice(REST)
        copt = sd.CAPTURE_GROUP
        for b in (1,2,4,8,16,32):
            if r.random() < .06: copt |= b
        if r.random() < .08: copt |= 1 << r.choice([15,16,17,18,19])
        for _ in range(3):
            few = r.sample(GOOD, r.randint(1,5)); p = r.choice([0,0,.1,.3])
            sub = b''.join(r.choice(RAW) if r.random() < p else r.choice(few) for _ in range(r.choice([0,1,3,6,10,16,30])))[:300]
            sopt = 0
            if r.random() < .08: sopt = r.choice([sd.NOTBOL,sd.NOTEOL,sd.VALIDITY,sd.NOT_BEGIN_STRING,sd.NOT_END_STRING,sd.NOT_BEGIN_POSITION,sd.WHOLE_STRING,sd.FIND_LONGEST,sd.FIND_NOT_EMPTY])
            yield ('ascii' if r.random() < .05 else 'utf8'), copt, sopt, r.choice([0,3,5,17,33,40,60,100]+[5000]*10), r.choice([10,100,500]+[20000]*2+[0]*8), r.choice([0]*8+[5,17,160,161,320,400]), r.choice([0]*6+[1,2,3]), pat.encode(), sub


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
