#!/usr/bin/env python3
"""As search_diff.py, for what the optimization looks for: a string or a byte that is needed
some way from the start of the match, near the ends of the text, and in malformed text.

    tools/near_diff.py [--count N] [--seed S] [--shared] [--state] [--show N]
"""
import random

import search_diff as sd

PRE=['','','.?','.{0,2}','.{1,3}','.{2}','a?','a{0,2}','[ab]{1,2}','(?:a|bc)','(?:a|bcd|)','\\w','\\w?','é?','(?:é|a)','[^b]','(a)?','(?:ab?)?','(?=.{0,2}b)','(?!b)','(?<=a)','(?<!a)','(?<=é)','\\b','\\B','(?<=^|a)','(?:^|a)','^','(?:\\G|a)','\\G?','a*','\\w+','.*','.*?','(?s).*','(?:a|\\n)','\\X','(?:(?=a)|b)','[\\x80-\\xff]?','\\K','(?:.|\\n){0,2}','(?i:ss?)','(?~b)','(?:x\\K)?','\\R?','(?>a?)','a*+','(?:a|é){2}','(?:.a){0,2}']
CORE=['b','ab','abc','aab','é','é','あ','xb','[bc]','[b\\n]','[bé]','\\n','\\d','needle','(?:b|c)','(?:ab|cd)','(?i:b)','(?i:ß)','(?i:ss)','(?i:k)','b{2}','(b)','(b)\\1?','(?:b|é)','[^a]','$\\n','\\nb','\\xff','[b\\xff]','(?=b).','(?=ab)a']
TAIL=['','','','a?','a*','.?','.{0,2}','(?:a|a)*c','(?:a*)*c','(a|a?)+c','(?:a?){9}c','(?:\\w|a)*\\d','\\b','(?=a)','(?!a)','(?<=b)','(?<!b)','(?<=ab)','(?:a|)','(?:|a)','.*','.*?','(?:.a)*','é?','[^x]{0,3}','a{1,2}','(?:a?b?){0,7}z','\\n?','(?:a|\\n)?','\\K','(?(1)a|b)']
END=['','','','$','$','\\z','\\z','\\Z','\\Z','(?=$)','(?!\\z)','(?:$|a)','(?:\\z|\\n)','\\G','\\n\\z','\\n?\\z','a?\\z','.?\\Z','\\b\\z','(?<=b)\\z','(?=\\n?\\z)','$\\z','\\Z\\n']
BAD=[b'\x80',b'\xff',b'\xe3',b'\xe3\x81',b'\xc3',b'\xf0\x9f',b'\n\x80',b'\xe0\x81\x81',b'\xe3b',b'\xc3\n',b'\n\xe3',b'\n\x80\x80']
OK=[b'a',b'a',b'a',b'b',b'b',b'\n','é'.encode(),'あ'.encode(),b'c',b'x',b'1',b's',b'k','ß'.encode(),b'ab',b'abc',b'needle',b'z']
def one(r):
    p=''.join(r.choice(PRE) for _ in range(r.choice([1,1,1,2])))+r.choice(CORE)+''.join(r.choice(TAIL) for _ in range(r.choice([1,1,2])))+r.choice(END)
    return p
def cases(n,seed):
    r=random.Random(seed*104729+5)
    for _ in range(n):
        p=one(r); x=r.random()
        if x<.12: p+='|'+one(r)
        elif x<.2: p=r.choice(['(%s)','(?:%s)+','(?:%s){1,2}','(?>%s)','(?=%s)','(?:%s)?','(?m)%s','(?i)%s','(?-s)%s'])%p
        if r.random()<.12: p=r.choice(['\\A','\\G','^'])+(p if '|' not in p else '(?:'+p+')')
        copt=256
        if r.random()<.25:
            for o in (1,4,8,16,16,16,32,64,1<<9,1<<10,1<<22,1<<23,1<<24,1<<26):
                if r.random()<.1: copt|=o
        sopt=r.choice([0]*25+[1<<9,1<<10,1<<22,1<<23,1<<24,1<<26])
        enc=r.choice(['utf8']*8+['ascii'])
        for _ in range(5):
            pool=r.sample(OK,r.choice([2,3,4,8]))+(r.sample(BAD,2) if r.random()<.35 else [])
            t=b''.join(r.choice(pool) for _ in range(r.choice([0,1,2,2,3,3,4,5,6,8,11,16,24,40])))
            if r.random()<.15: t=r.choice([b'a',b'z',b'\n',b'x','é'.encode()])*r.choice([7,8,9,15,16,17,31,33,64])+t
            if r.random()<.2: t+=r.choice([b'\n',b'\n',b'\n\n',b'\n\x80',b'\xe3',b'\n\xe3'])
            retm=r.choice([4000]*8+[81,82,83,85,90,100,120,150,200,300,500,1000]+[0,3,40,80])
            st=r.choice([0]*8+[81,82,90,100,130,159,160,161,200,320,400,17,80])
            yield enc,copt,sopt,retm,r.choice([0]*15+[50,1000]),st,r.choice([0]*9+[1,2,3]),p.encode(),t


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
