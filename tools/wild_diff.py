#!/usr/bin/env python3
"""As search_diff.py, for patterns made of everything that there is, nested, on short subjects.

    tools/wild_diff.py [--count N] [--seed S] [--shared] [--state] [--show N]
"""
import random

import search_diff as sd

def Q(r): return r.choice(['*','+','?','*?','+?','??','*+','++','?+','{2}','{2,}','{1,3}','{0,2}','{,2}','{3,5}?','{2,3}+','{0,2}?','{1,2}?','{3}','{0,40}','{2,2}?','{0,1}','{1,}?','{4,9}'])
class G:
    def __init__(s,r,alpha): s.r=r; s.a=alpha; s.n=0; s.names=[]; s.open=[]
    def lit(s): return s.r.choice(s.a)
    def lits(s): return ''.join(s.lit() for _ in range(s.r.choice([1,1,1,2,2,3,5])))
    def one(s):
        r=s.r; x=s.lit(); y=s.lit()
        return r.choice([x,x,x,x,'.','\\w','\\W','\\d','\\D','\\s','[%s%s]'%(x,y),'[^%s]'%x,'[^%s%s]'%(x,y),'[%s\\x80]'%x,'[%s\\xff]'%x,'[\\x80-\\xff]','[^\\x00-\\x7f]','(?s:.)','\\N','\\O','\\h','\\R','\\X','[[:alpha:]]','[^\\d%s]'%y,'(?i:%s)'%x,'(?i:%s%s)'%(x,y),'(?i:[%s])'%x,'(?W:\\w)','(?D:\\d)','\\xff','[é-ü]','\\p{Hiragana}'])
    def zero(s):
        r=s.r
        return r.choice(['^','$','\\A','\\z','\\Z','\\b','\\B','\\G','\\y','\\Y','\\K','(?-m:^)','(?:)','()','(?W:\\b)','(?W:\\B)','(?m:$)','(?y{w}:\\y)'])
    def ref(s):
        r=s.r
        if s.names and r.random()<.4:
            n=r.choice(s.names); return r.choice(['\\k<%s>','\\g<%s>','(?(<%s>)a|b)','\\k<%s+0>','\\k<%s-1>','(?(<%s>)|x)','\\g<%s>?'])%n
        k=r.randint(1,s.n) if s.n else 1
        return r.choice(['\\%d','\\%d*','\\%d+','\\%d*?','(?(%d)a|b)','(?(%d)b)','(?(%d)|b)','(?i:\\%d)','\\g<%d>','\\k<%d>','(?(%d)$|a)','\\%d{0,2}','\\g<%d>?'])%k
    def look(s,d):
        r=s.r;x=r.random()
        if x<.5: return r.choice(['(?=%s)','(?!%s)'])%s.expr(d-1)
        b=r.choice(['%s','%s%s','%s|%s','^|%s','\\G|%s','%s|%s%s','%s?','[^%s]','%s+','%s*','(%s)','\\b%s','(?:%s|%s)%s','%s{1,3}','\\A|%s','(?=%s)','(?<=%s)%s','(?!%s)','.%s','%s|$'])
        c=b.count('%s')
        if '(%s)' in b and '?' not in b: s.n+=1
        return r.choice(['(?<=%s)','(?<!%s)'])%(b%tuple(s.lit() for _ in range(c)))
    def odd(s,d):
        r=s.r
        return r.choice(['(?~%s)'%s.lits(),'(?~|%s|%s)'%(s.lits(),s.expr(d-1)),'(?~|%s)'%s.lit(),'(?~|)','(*FAIL)','(*MAX{2})','(*COUNT[t]{X})','(*TOTAL_COUNT[u])','(*MISMATCH)','(*ERROR{-3})','(?R)?','\\g<0>?','(?(?=%s)%s|%s)'%(s.lit(),s.lit(),s.expr(d-1)),'(?(%s)%s|%s)'%(s.lit()+'x',s.lit(),s.lit())])
    def atom(s,d):
        r=s.r;x=r.random()
        if d<=0 or x<.42: return s.one() if r.random()<.6 else s.lits()
        if x<.52: return s.zero()
        if x<.60 and s.n: return s.ref()
        if x<.67: return s.look(d)
        if x<.69: return s.odd(d)
        k=r.choice(['(','(','(?:','(?:','(?:','(?>','(?<n>','(?i:','(?s:','(?-s:'])
        if k=='(': s.n+=1
        if k=='(?<n>': 
            k='(?<%s>'%r.choice('nm'); s.names.append(k[3])
        return k+s.expr(d-1)+')'
    def term(s,d):
        a=s.atom(d)
        return a+(Q(s.r) if s.r.random()<.38 else '')
    def seq(s,d): return ''.join(s.term(d) for _ in range(s.r.choice([0,1,1,2,2,3])))
    def expr(s,d): return '|'.join(s.seq(d) for _ in range(s.r.choice([1,1,1,2,2,3,4])))
BAD=[b'\x80',b'\xff',b'\xe3',b'\xe3\x81',b'\xc3',b'\xf0\x9f',b'\xf0',b'\n\x80',b'\xe0\x81\x81',b'\xf0\x80\x83\xa9',b'\xc1\x81',b'\xe3a',b'\xc3\n',b'\xf4a']
ALPH=[['a','b'],['a','b','c'],['a','é','b'],['a','あ','\\n'],['x',' ','1','a'],['a','s','ß','k'],['é','è','ê'],['a','A','\\n','_'],['needle','a','n','e']]
def deep(r):
    # much pushed before the first character
    a=[r.choice('abcxyz') for _ in range(40)]
    s=r.choice(a[:3])+r.choice(['','b','[ab]','\\d'])
    for i in range(r.choice([3,8,15,20,30,38,45])):
        k=r.choice(['(?:%s){0,2}','(?:%sq){1,2}','(%s)','(?:%s)?q','(?:%s|q)','(?:%s)*','(?:%s)+?','(?:%s|)','(?:%s){0,3}?','(%s)*','(%s)?']) if r.random()<.3 or not i else k
        s=k%s
        if r.random()<.2: s+=r.choice(['c','d','[cd]','x?','y{0,2}','(?:z1)?'])
    return s+r.choice(['','z','$','\\1','\\d'])
def lits_of(p):
    import re
    s=re.sub(r'\\[xpP]\{[^}]*\}|\\x..|\\.|\(\?<?[^)a-z]?|\{[^}]*\}','|',p)
    return [w.encode() for w in re.findall(r'\w+',s)] or [b'a']
def cases(n,seed):
    r=random.Random(seed*7919+13)
    for _ in range(n):
        al=r.choice(ALPH)
        if r.random()<.05: p=deep(r); al=['a','b','q','x']
        else:
            g=G(r,al); p=g.expr(r.choice([1,1,2,2,3]))
            x=r.random()
            if x<.1: p=r.choice(['^','\\A','\\G','.*','(?s).*','\\b','(?m)^'])+p
            elif x<.2: p=(p if '|' not in p else '(?:'+p+')')+r.choice(['$','\\z','\\Z','\\b'])
            elif x<.25: p=r.choice(['.?','\\w+','a?','.{0,3}','[ab]{1,2}'])+g.lits()+'(?:'+p+')'
        copt=256 if r.random()<.92 else 0
        if r.random()<.35:
            for o in (1,2,4,8,16,16,32,64,128,1<<9,1<<10,1<<22,1<<23,1<<24,1<<26,1<<16,1<<15,1<<19):
                if r.random()<.08: copt|=o
        sopt=0
        if r.random()<.05: sopt=r.choice([1<<9,1<<10,1<<12,1<<22,1<<23,1<<24,1<<26])
        enc='ascii' if r.random()<.12 else 'utf8'
        lits=lits_of(p); A=[('\n' if c=='\\n' else c).encode() for c in al]
        for _ in range(4):
            pool=A*3+lits*2+[b'\n',b' ',b'1',b'b',b'x']
            if r.random()<.3: pool+=BAD
            k=r.choice([0,1,2,3,3,4,5,6,8,12,20]+([70] if r.random()<.2 else []))
            t=b''.join(r.choice(pool) for _ in range(k))
            if r.random()<.1: t=b'z'*r.choice([7,15,16,17,31,33])+t
            if r.random()<.1: t+=r.choice([b'\n',b'\n\n',b'\x80',b'\xe3',b'\n\x80'])
            retm=r.choice([3000]*14+[0,1,2,5,17,40,79,80,81,82,100,160,200,500])
            rets=r.choice([0]*20+[1,10,100,1000])
            st=r.choice([0]*10+[1,2,17,50,79,80,81,82,83,85,90,100,120,159,160,161,162,200,320,321])
            yield enc,copt,sopt,retm,rets,st,r.choice([0]*10+[1,2,3]),p.encode(),t


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
