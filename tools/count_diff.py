#!/usr/bin/env python3
"""As search_diff.py, for counted loops, one in another, with ways left open in a round.

    tools/count_diff.py [--count N] [--seed S] [--shared] [--show N]
"""
import random
import search_diff as sd
A = ['x','x','a','b','[ab]','\\w','[^x]','.','é','\\d',',','(?:a|b)','(?:x|xa)','(?:a|ab|b)','(?=x)','\\b','(?>a|ab)','(?!b)']
Q = ['','','','*?','+?','??','{0,2}?','{1,3}?','*','+','?','{1,2}','{0,3}','{2}','{2,}','*+']
def body(r,d):
    s=''
    for _ in range(r.randint(1,3)):
        if d and r.random()<.3: s+=r.choice(['(?:%s)','(?:%s)','(%s)','(?>%s)'])%body(r,d-1)+r.choice(['{0,3}','{1,3}','{2}','{2,4}','{0,2}?','{1,}','*','+','?','*?','{3}','{0,40}'])
        elif d and r.random()<.1: s+='(?:%s|%s)'%(body(r,d-1),body(r,d-1))
        else:
            a=r.choice(A); s+=a+(r.choice(Q) if a[-1] not in 'b' or a=='b' else '')
    return s
def cases(n,s):
    r=random.Random(s)
    for _ in range(n):
        pat=r.choice(['']*6+['^','\\A','\\G','a?','(x)?'])+'(?:'.join(['',''])+body(r,2)+')'+r.choice(['{0,3}','{1,3}','{3}','{2,3}','{0,2}','{2,}','{1,2}?','{0,3}?','{4,6}'])+r.choice(['$','\\z','z','(?=z)','','b','x','\\b','(?:z|$)','{1,2}$'][:9])
        copt=256
        for b in (1,4,8,16,32):
            if r.random()<.05: copt|=b
        for _ in range(3):
            pool=r.choice([[b'xa'],[b'x',b'a'],[b'x',b'a',b'b'],[b'xa',b'xaa',b'x'],[b'ab',b'x',b'a'],['é'.encode(),b'x',b'a'],[b'x',b'a',b',',b'1',b'z']])
            sub=r.choice([b'',b'',b'b',b' '])+b''.join(r.choice(pool) for _ in range(r.randint(0,14)))+r.choice([b'',b'',b'z',b'\n',b'b'])
            yield r.choice(['utf8']*3+['ascii']),copt,0,r.choice([5000]*8+[20,60,100]),r.choice([0]*9+[500]),r.choice([0]*8+[5,81,160,200]),r.choice([0]*8+[1,2,3]),pat.encode(),sub


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
