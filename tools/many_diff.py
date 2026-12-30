#!/usr/bin/env python3
"""As search_diff.py, for many attempts in one search, limits near the small thresholds and around growth, both encodings.

    tools/many_diff.py [--count N] [--seed S] [--shared] [--show N]
"""
import random
import search_diff as sd
sd.LIMS = [0,0,1,2,5,10,16,24,31,32,33,34,40,47,48,49,50,63,64,65,66,77,78,79,80,81,82,83,84,100,128,129,159,160,161,162,200,319,320,321,322,400,640,641]
ATOM = ['a','b','c','é','[ab]','\\w','\\W','[^,]','.','[^é]','[あ-ん]','(?s:.)','\\d','[^a]','\\S']
Q = ['*','*','+','+','?','*?','+?','*+','++','{0,40}','{1,40}','{2,30}','{0,3}','{2,}','{0,20}?','']
def atom(r): return r.choice(ATOM)+r.choice(Q)
def before(r):
    n = r.choice([1,2,3,5,8,12,16,20,31,33,38,39,40,41,42,60,78,79,80,81,82])
    return r.choice([lambda: 'x?'*n, lambda: '(x)?'*min(n,12), lambda: 'x*y*'*min(n,16), lambda: '(?:'*n+'x?'+')?'*n, lambda: '(?:'+'|'.join('x%d'%i for i in range(n))+'|)', lambda: '(?:x|y|z|)'*min(n,10), lambda: '('*min(n,20)+'x?'+')'*min(n,20), lambda: '(?:x{0,40})'*min(n,8), lambda: '(?=x?)'*n, lambda: '(?!x)'*n, lambda: '(?>x?)'*n])()
def cases(n, s):
    r = random.Random(s)
    for _ in range(n):
        x = r.random()
        body = ''.join(r.choice([atom(r),atom(r),'('+atom(r)+')','(?:'+atom(r)+atom(r)+')'+r.choice(['*','+','?','{0,3}']),r.choice(['\\b','(?=b)','(?<=a)','(?<!b)','$','^'])]) for _ in range(r.randint(1,3)))
        pat = (before(r) if x < .45 else '')+body+r.choice(['z','b','c',',','1','\\b1','$','@','(?=z)','bz','(?:z|1)','é','',''])
        copt = 256
        for b in (1,4,8,16,32):
            if r.random() < .05: copt |= b
        for _ in range(3):
            C = [b'a',b'b',b'c',b',',b'1',b'z',b' ',b'\n','é'.encode(),'あ'.encode(),b'\xe3',b'\xf0\x9f',b'\x80',b'\xff',b'ab',b'aaaa','ééé'.encode()]
            pool = r.sample(C, r.randint(1,4)); runs = r.choice([1,1,3,10,40,157,161,330])
            sub = b''.join(r.choice(pool)*r.choice([1,runs]) for _ in range(r.randint(1,14)))[:r.choice([40,120,350,700])]
            yield r.choice(['ascii','utf8']), copt, 0, r.choice([5000]*8+[1,5,16,31,32,33,40,48,64,65,78,79,80,81,82,83,100,160,400]), r.choice([0]*9+[50,1000]), r.choice(sd.LIMS), r.choice([0]*6+[1,2,3]), pat.encode(), sub


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
