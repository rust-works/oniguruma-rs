#!/usr/bin/env python3
"""As search_diff.py, for loops whose rounds are told apart by the next byte, as `exec::one_pass` needs for
`Mode::SOME`, with ways left open where a count, a group or a mark changes.

    tools/ways_diff.py [--count N] [--seed S] [--shared] [--show N]
"""
import random
import search_diff as sd
HEAD = ['x','x','y','xy','[xy]','\\d',',','é']
OPEN = ['a*?','a+?','a??','[ab]*?','(?:a|b)*?','(?:ab)*?','a*','a?','(a)*?','(a*?)','(a)??','(?:a|)','(|a)','(?:|a)','a*?()','()a*?','(?:a*?|b)','\\w*?','[^x]*?','a{0,2}?','a{1,3}?','(?=a)a*?','(?>a*?)','(?:(?=a)a|b)*?','']
CNT = ['{0,3}','{1,3}','{3}','{2,3}','{0,2}','{4,6}','{2,}','{1,2}','*','+','?','{0,3}?','{2,4}?','*?']
END = ['$','\\z','\\Z','z','(?=z)','(?:z|$)','\\b','(z)','()$','(?!a)','','x','\\1$','(?<=a)$']
def round_(r,d=1):
    s=r.choice(HEAD)+r.choice(OPEN)
    if d and r.random()<.3: s+=r.choice(['(?:%s)','(%s)'])%round_(r,d-1)+r.choice(CNT)
    if r.random()<.25: s+=r.choice([',','b','\\b','()','(?=[xy]|$)',','+r.choice(OPEN)])
    return s
def cases(n,s):
    r=random.Random(s)
    for _ in range(n):
        pat=r.choice(['']*7+['^','\\A','\\G','(z)?'])+r.choice(['(?:%s)','(?:%s)','(%s)'])%round_(r)+r.choice(CNT)+r.choice(END)
        copt=256
        for b in (1,4,8,16,32):
            if r.random()<.04: copt|=b
        for _ in range(3):
            u=r.choice([[b'xa'],[b'x',b'xa',b'xaa'],[b'xab',b'xa'],[b'x',b'y',b'a'],[b'xya',b'xa'],[b'1a',b'2',b'3aa'],[b',a',b',',b'xa'],['éa'.encode(),'é'.encode()],[b'xa,',b'xb']])
            sub=r.choice([b'',b'',b' ',b'z',b'a'])+b''.join(r.choice(u) for _ in range(r.randint(0,9)))+r.choice([b'',b'',b'',b'z',b'\n',b'b'])
            yield r.choice(['utf8']*4+['ascii']),copt,0,r.choice([5000]*9+[30,100]),r.choice([0]*12+[500]),r.choice([0]*9+[81,160,200]),r.choice([0]*9+[1,3]),pat.encode(),sub


if __name__ == '__main__':
    sd.cases = cases
    sd.main()
