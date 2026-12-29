#!/usr/bin/env python3
"""As search_diff.py, for loops that fill the stack about as far as it goes before it has to grow, or as
the limit for it allows.

    tools/full_diff.py [--count N] [--seed S] [--shared] [--state] [--show N]
"""
import random

import search_diff as sd
import wild_diff as wild

BODY=['a','[ab]','.','\\w','(a)','(?:a|b)','(?:ab?)','(a|b)','(?:a(?=.))','[^,]','é','(?:é|a)','(?:a\\b|a)','(?:(a)|b)','(?>a)','(?:ab|a|b)','(?:a|é|b|c)','a?','(?:a?b?)','\\X','(?<n>a)','(?:(?<=a)a|a)','[a-é]','(?:a{1,3})','(?:a{0,2}b?)','(?:\\K?a)','(?:a|(?!c)b)']
QS=['*','+','*?','+?','*+','{0,70}','{3,}','{40}','{20,90}','{0,90}?','{2,50}?','{30,}?','{1,40}']
END=['','b','c','$','\\z','!','\\b,','(?=c)','c?$','\\d','(?<=b)','\\1','(?!a)','[bc]','\\w!','é','(?(1)c|d)','.!','a!']
# the first time that the stack grows the limit is not checked; an attempt after that, which needs
# only a few entries, can meet it
NEST=['a(?:(?:(?:x|y)c|z)d|w)','a(?:(?:x|y)c|z)','a(?:(?:(?:(?:x|y)c|z)d|w)e|v)','(?:(?:a|b)c|d)e']
def after_full(r):
    c=r.choice('mn')
    p=r.choice(['x[mnc]*[cd]','x[mn]*c','x(?:m|n)*c','x[mn]+[cd]'])+'|'+r.choice(NEST)
    k=r.choice([318,318,318,158,638])+r.randint(-3,3)
    return p,'x'+c*k+r.choice(['aq','aq','a','axq','azq','aqaq'])
def cases(n,seed):
    r=random.Random(seed*31337+3)
    for _ in range(n):
        if r.random()<.2:
            p,t=after_full(r)
            for st in r.sample([1,2,3,10,50,80,81,160,320],4):
                yield 'utf8',256,0,100000,0,st,0,p.encode(),t.encode()
            continue
        m=r.choice([1,1,1,2,2,3])
        p=''.join(r.choice(BODY)+r.choice(QS) if r.random()<.8 else r.choice(['x','a',',','(x)?','a|b']) for _ in range(m))+r.choice(END)
        x=r.random()
        if x<.2: p=r.choice(['(%s)','(?:%s)*','(?:%s,)+','(?>%s)','(?=%s)a','(?:%s|a)','(?:%s){1,3}','(?!%s)a','(?<q>%s|a\\g<q>)','x|%s','(?:%s)?c'])%p
        if r.random()<.15: p=r.choice(['^','\\A','\\G','x?','(x)?','\\b','.*?','.*'])+p
        copt=256|(r.choice([1,4,8,16,16,32,1<<26]) if r.random()<.15 else 0)
        enc=r.choice(['utf8']*6+['ascii'])
        for _ in range(4):
            u=r.choice([['a'],['a'],['a','b'],['a','a','a','a','b'],['é'],['a','é'],['ab'],['a']*20+[','],['a']*30+['c'],['a']*25+['\n'],['x','a'],['z']*30+['a']])
            k=r.choice([20,40,60,78,79,80,81,90,100,130,155,157,158,159,160,161,165,200,260,318,319,320,321,330,500,650])
            k+=r.randint(-2,2)
            t=''.join(r.choice(u) for _ in range(k))+r.choice(['','b','c','!',',','a!','\n','cb','x','aac'])
            b=t.encode()
            if r.random()<.12:
                i=r.randint(0,len(b)); b=b[:i]+r.choice(wild.BAD)+b[i:]
            retm=r.choice([6000,6000,3000,1000,500,300,200,161,160,120,100,85,82,81])
            st=r.choice([0,0,0,81,82,83,85,90,100,120,150,158,159,160,161,162,163,170,200,240,319,320,321,322,330,400,500,640,641,1000])
            yield enc,copt,0,retm,r.choice([0]*15+[3000]),st,r.choice([0]*12+[1,3]),p.encode(),b


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
