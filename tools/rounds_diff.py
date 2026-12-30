#!/usr/bin/env python3
"""As search_diff.py, for long runs of greedy loops, with every kind of exit and limits around what C's stack holds.

    tools/rounds_diff.py [--count N] [--seed S] [--shared] [--show N]
"""
import random
import search_diff as sd
L = ['a*','a+','[ab]*','\\w*','\\w+','[^,]*','.*','.*','(?s:.*)','[a-zé]*','é*','[^é]*','\\W*','(?s:.)*','(a*)','(.*)','(?:a*b)*','(?:.*,)*','(?:a*b?)*','(?>a*)','(?>.*)a?','(?=.*)','(?!.*z)','(?<x>.*)\\k<x>','(?~z)','(?~|z|.*)','.*+','a{0,40}','(?:\\w*,?)+','(?<n>a*b\\g<n>?)','(?i:k*)','[^\\x00-\\x7f]*']
E = ['','b','a','ab','c','z','[bc]','[^a]','\\w','$','\\z','\\b','^','(?=b)','(b)','(b)?c','\\1','é','あ','.',',','(?:b|c)','(?>a*)b','a*c','.*c','\\K','(?<=ab)','(?<!a)','\\R','\\X','(?:)*','(?>b|bc)','.*z','(?!a)']
U = [b'a',b'a',b'a',b'ab',b'aaab',b'a,',b'aaaaaaaaaaaaaaaa,', 'é'.encode(),'aé'.encode(),'あ'.encode(),'aaaaあ'.encode(),'\U0001f600'.encode(),b'\xe3',b'\xf0a',b'\xc3',b'K',b'aaaaaaaaaaaaaaaaaaaa\n',b'\xf5']
def cases(n, s):
    r = random.Random(s)
    for _ in range(n):
        pat = r.choice(['']*5+['a?','(a)?','(?:a?)'*3,'^','\\G','(?<=a)','(?:x|)','()'*26])+r.choice(L)+r.choice(E)+r.choice(['']*2+L)+r.choice(E)
        if r.random() < .15: pat = r.choice(['(?>%s)c?','(?=%s)a','(?!%s)a','(?:%s)*','(?:%s|b)+','(?<=a)(?:%s)'])%pat
        copt = 256
        for b in (1,4,8,16,32):
            if r.random() < .05: copt |= b
        for _ in range(3):
            u = r.choice(U); n1 = r.choice([1,5,15,16,17,18,31,32,33,60,140,150,157,158,159,160,161,162,300,317,319,320,321,322,640,700])
            sub = (r.choice([b'',b'',b'b',b'x','é'.encode()])+(u*(n1//len(u)+1))[:n1 if r.random()<.5 else None]+r.choice([b'',b'b',b'c',b'z',b'ab',b'\n',b'\xe3','あ'.encode(),b'abc'])+r.choice([b'',b'',(r.choice(U)*20)[:r.randint(0,60)]]))[:900]
            yield ('ascii' if r.random()<.08 else 'utf8'), copt, 0, r.choice([5,16,17,18,30,100,159,160,161,320,322,500]+[3000]*6), r.choice([0]*5+[20,170,700]), r.choice([0,0,1,100,159,160,161,200,319,320,321,400,640,641,1000]), r.choice([0]*6+[1,2,3]), pat.encode(), sub


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
