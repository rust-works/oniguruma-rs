#!/usr/bin/env python3
"""As search_diff.py, for ways left open at a place where a group, a count or a mark changes, in patterns
that show it afterwards.

    tools/state_diff.py [--count N] [--seed S] [--shared] [--show N]
"""
import random
import search_diff as sd
T = ['x','y','a','b','1',',','é']
def lazy(r,c): return r.choice(['%s*?','%s??','%s+?','(%s)??','(%s)*?','(%s*?)','(?:%s|)','(?:|%s)','(%s|)','(|%s)','%s{0,2}?','(?:(%s)|)','(?:|(%s))','()%s*?','%s*?()','(?>%s?)','(?>%s*?)','(?:(?=%s)()|)'])%c
def test(r,c): return r.choice(['()','(?=%s)','(?!%s)','(?=(%s))','(?=%s*?)','(?!%s*?y)','(?<=%s)','(?<!%s)','(?<=(?:%s|x))','(?<=%s|y)','(?>()|%s)','\\b','(?:()|%s)','(?(1)%s|)','(?(1)|%s)','(?=(?:%s|y)??)','(%s{0})'])
def item(r,d):
    c=r.choice(T); x=r.random()
    if x<.35: return lazy(r,c)
    if x<.55:
        t=test(r,c); return t%c if '%s' in t else t
    if x<.75: return c
    if d: return r.choice(['(?:%s)','(%s)','(?>%s)','(?:%s|z)','(?:y|%s)'])%seq(r,d-1)+r.choice(['','{0,3}','{1,3}','{2}','{2,3}','?','*','??','{0,2}?'])
    return c+r.choice(['?','*','+'])
def seq(r,d): return ''.join(item(r,d) for _ in range(r.randint(1,3)))
SEE = ['','$','\\z','\\1','\\1$','\\2$','(?(1)a|b)','(?(1)$|z)','(?(2)$|z)','z','(z)','\\1z','(?=\\1z)','(?!\\1)','x$']
def cases(n,s):
    r=random.Random(s)
    for _ in range(n):
        pat=r.choice(['']*5+['^','\\G','(x)?','(?:(y)|x)'])+r.choice(['x','','y',''])+r.choice(['%s','(?:%s){0,3}','(?:x%s){1,3}','(?:[xy]%s)*','(?:%s,)*','(?:x%s){2,3}','(x%s){1,2}'])%seq(r,1)+r.choice(SEE)
        copt=256
        for b in (1,4,8,32):
            if r.random()<.03: copt|=b
        for _ in range(3):
            pool=r.sample([b'x',b'y',b'a',b'b',b'1',b',',b'xa',b'z',b'aa','é'.encode()],r.randint(2,5))
            sub=b''.join(r.choice(pool) for _ in range(r.randint(0,10)))+r.choice([b'',b'',b'',b'z',b'\n'])
            yield r.choice(['utf8']*4+['ascii']),copt,0,r.choice([5000]*12+[60]),0,r.choice([0]*9+[81,160]),r.choice([0]*9+[1,3]),pat.encode(),sub


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
