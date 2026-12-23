"""The 4Harness score. Three harnesses are three notes, D A G. The fourth is F sharp: it is withheld until the 4 closes, and it is what turns the piece from D minor to D major."""
import sys,time;from lib import *
J=lambda s=.007:float(np.clip(rng.normal(0,s),-2*s,2*s))      # human timing
PAN=dict(vln=-.42,vln2=-.12,vla=.18,vcl=.38,cb=.45,hn=-.24,tbn=.24,tba=.3,timp=.05)
def sw(*p): return list(p)
# ---------------------------------------------------------------- strings
def strings():
    s=Stem()
    def h(f,notes,t0,t1,v=.45,shape=None,att=.12,rel=.6,hall=.42,pan=None,g=1):
        if away(t0,t1):return
        for i,k in enumerate(notes.split()):
            fam=f;p=PAN[f[:3] if f[:2]!='cb' else 'cb'] if pan is None else pan
            if f[:3]=='vln' and i%2: p=PAN['vln2']
            y=held(fam,n(k),t1-t0,v*(1+J(.03)),att,rel,shape);s.add(t0+J(.006),y,g,p,hall,.12)
    def sp(f,notes,t0,step,v=.5,acc=4,hall=.25,g=1,sh=None):
        """Spiccato figure: '.' rests; accents every acc notes."""
        L=notes.split()
        if away(t0,t0+len(L)*step):return
        for i,k in enumerate(L):
            if k=='.':continue
            u=v*(1.18 if i%acc==0 else .86+.05*(i%2))*(sh(i/len(L)) if sh else 1)*(1+J(.04));s.add(t0+i*step+J(.004),sample(f,n(k),.26,min(u,1),.002,.22,rr=i),g,PAN[f[:3]],hall,.16)
    # horse: open fifth, no third yet
    h('cb','D2',.15,5.5,.34,sw((0,.2),(3.2,1),(3.6,.6),(5.4,.5)),att=1.2);h('vclT','A2 D3',1.33,5.5,.36,sw((0,0),(1.9,1),(2.3,.35),(4.2,.25)),att=.8);h('vln','A5',1.9,5.3,.2,sw((0,0),(1.4,1),(1.8,.5),(3.3,0)),att=1,hall=.8)
    # river: B flat major seventh over D
    h('cb','D2',5.33,9.4,.36,sw((0,.6),(1.9,1),(3.2,.5),(4,.4)),att=.5);h('vcl','Bb2 F3',5.33,9.3,.4,sw((0,.35),(1.9,1),(3.1,.45),(3.9,.3)),att=.8);h('vla','A3 D4',5.6,9.3,.4,sw((0,.3),(1.7,1),(2.9,.45),(3.7,.3)),att=.9);h('vln','F4 A4',6.2,9.25,.34,sw((0,0),(1.2,1),(2.3,.4),(3,.2)),att=.7,hall=.6)
    # lightning: G minor, then the city lights open into E flat lydian, which holds all three notes
    H=sw((0,1.15),(.5,.42),(1.24,.36),(1.3,1.05),(1.9,.4),(2.6,.2))
    h('cb','G1',9.333,11.95,.6,H,att=.01);h('vclT','G2 D3',9.333,11.95,.62,H,att=.01);h('vlaT','Bb3 D4',9.333,11.95,.6,H,att=.01);h('vlnT','G4 A4 D5',9.333,11.95,.58,H,att=.01)
    C=sw((0,.3),(1.0,1),(1.35,1.1),(1.5,0));h('cb','Eb2',11.9,13.35,.45,C,att=.3,rel=.12);h('vcl','Eb3 Bb3',11.9,13.35,.46,C,att=.3,rel=.12);h('vla','G4 D4',11.9,13.35,.42,C,att=.3,rel=.12);h('vlnT','A5 D5 G5',11.95,13.35,.36,C,att=.3,rel=.12,hall=.7)
    # the mind: D minor add nine over A, then B flat with a sharp eleventh, then the dominant
    h('cb','A1',13.4,16.75,.3,att=1);h('vcl','A2 F3',13.6,16.75,.27,att=1.2);h('vlaT','D4',14,16.75,.26,att=1.2);h('vlnT','E5 A4',14.3,16.75,.22,att=1.3,hall=.75)
    h('cb','Bb1',16.67,18.55,.32,att=.7);h('vcl','Bb2 F3',16.67,18.55,.3,att=.7);h('vlaT','D4',16.67,18.55,.29,att=.6);h('vlnT','E5 A4',16.67,18.55,.26,att=.6,hall=.75)
    R=sw((0,.25),(1.0,.75),(1.45,1.5));h('cb','A1',18.5,19.96,.5,R,att=.2,rel=.08);h('vclT','A2 G3',18.5,19.96,.5,R,att=.2,rel=.08);h('vlaT','C#4 Bb3',18.5,19.96,.48,R,att=.2,rel=.08);h('vlnT','E5 G5 Bb5',18.5,19.96,.44,R,att=.2,rel=.08)
    # inside: a machine that never sleeps
    q=BEAT/4
    F1='D3 D3 A3 D3 F3 D3 A3 D3 E3 D3 A3 D3';F2='D3 D3 Bb3 D3 F3 D3 Bb3 D3 F3 D3 Bb3 D3';F3='D3 D3 A3 D3 G3 D3 A3 D3 E3 D3 C#4 D3';up=lambda f,o=1:' '.join(k if k=='.' else k[:-1]+str(int(k[-1])+o) for k in f.split())
    SPI=OPT.get('spin',1.)                                                       # how much of the machine is bows, how much is wires (see beat.py)
    for i,f in enumerate((F1,F2,F3)):
        t=20+2*i;SPI and sp('vclS',f,t,q,.62*SPI);SPI and sp('vclS',up(f,-1).replace('A2','D2').replace('F2','D2').replace('E2','D2').replace('Bb2','D2').replace('G2','D2').replace('C#3','D2'),t,q,.5*SPI)
        if i and SPI:sp('vlaS',up(f),t,q,(.46+.05*i)*SPI)
        if i>1 and SPI:sp('vlnS',up(f,2),t,q,.5*SPI)
    if SPI:sp('vclS','D3 D3 A3 D3 F3 D3 A3 D3 E3 D3',26,q,.6*SPI,sh=lambda u:1-.8*u);sp('vlaS','D4 D4 A4 D4 F4 D4',26,q,.5*SPI,sh=lambda u:1-.7*u);sp('vlnS','D5 D5 A5',26,q,.5*SPI)
    for t,k,k2 in((20,'A4','D4'),(22,'Bb4','F4'),(24,'C#5','G4')):h('vlnT',k+' '+k2,t,t+2.02,.36+.05*(t-20)/2,sw((0,.5),(2,1)),att=.05,rel=.1,hall=.6);h('cb','D2',t,t+2,.55,sw((0,1),(.4,.5),(2,.6)),att=.01,rel=.15)
    h('vlnT','D5 Eb5',26,28.62,.3,sw((0,1),(.5,.6),(2.6,.32)),att=.02,rel=.03,hall=.5);h('vclT','D2 Eb2',26.3,28.62,.34,sw((0,.2),(1.2,.8),(2.3,.5)),att=.5,rel=.03);h('cb','D2',26,28.62,.42,sw((0,1),(1,.5),(2.6,.4)),att=.02,rel=.03)
    # four questions, a semitone at a time
    for i,k in enumerate(('D','Eb','E','F')):
        t=29.333+i*BEAT;v=.8+.06*i;L=.13 if i<3 else .3
        for f,o,g in(('cb','2',1.1),('vcl','2',1),('vcl','3',1),('vla','3',1),('vla','4',.9),('vln','4',1),('vln','5',.9)):s.add(t+J(.003),sample(f,n(k+o),L,min(1,v),.004,.12,off=.05),g*1.35,PAN[f],.55,.25)
        for f,o in(('vclS','3'),('vlaS','4'),('vlnS','5')):s.add(t,sample(f,n(k+o),.3,min(1,v),.001,.2,rr=i),1,PAN[f[:3]],.5,.25)
    # two choices: D, C, B flat, A
    h('vcl','D3',32.95,34.75,.24,att=.6,rel=.5);h('cb','D2',32.95,34.75,.22,att=.6,rel=.5);h('vcl','C3',34.667,36.05,.26,att=.4,rel=.4);h('cb','C2',34.667,36.05,.24,att=.4,rel=.4)
    h('vcl','Bb2 F3',36,37.55,.3,sw((0,1),(1.5,.4)),att=.1,rel=.3);h('cb','Bb1',36,37.55,.36,att=.05,rel=.3)
    R=sw((0,.18),(1.3,.5),(2.4,1.35));h('cb','A1',37.5,39.93,.62,R,att=.2,rel=.05);h('vclT','A2 E3',37.5,39.93,.6,R,att=.2,rel=.05);h('vlaT','C#4 G3',37.5,39.93,.58,R,att=.2,rel=.05)
    for t,k in((37.5,'A4 E4'),(38.333,'Bb4 G4'),(38.833,'C#5 A4'),(39.333,'E5 C#5'),(39.667,'G5 E5')):h('vlnT',k,t,(38.35 if t<38 else 38.85 if t<38.5 else 39.35 if t<39 else 39.68 if t<39.5 else 39.94),.3+.42*(t-37.5)/2.4,att=.04,rel=.05,hall=.5)
    sp('vclS',' '.join(['A2']*15),37.5,q,.62,sh=lambda u:.35+.9*u);sp('vlaS',' '.join(['A3']*8),38.667,q,.6,sh=lambda u:.4+.8*u)
    # three times: D, A, G in full voice
    for t0,t1,b_,c,a,v in((40,41.5,'D2','D3 A3','F4 A4','D5 D6'),(41.46,42.24,'F1','F2 C3','A3 C4','A5 A4'),(42.2,43.5,'G1','G2 D3','Bb3 D4','G5 G4')):
        D=sw((0,1.12),(.35,.85),(t1-t0,.9)) if t0<42 else sw((0,1.1),(.38,.8),(.42,1.15),(.9,.8),(1.3,.3))
        h('cb',b_,t0,t1,.82,D,att=.015,rel=.25);h('vcl',c,t0,t1,.8,D,att=.015,rel=.25);h('vla',a,t0,t1,.78,D,att=.015,rel=.25);h('vln',v,t0,t1,.84,D,att=.015,rel=.25);h('vlnT',v.split()[0],t0,t1,.6,D,att=.015,rel=.25)
    h('cb','D2',43.55,50.2,.24,sw((0,.4),(1.5,1),(4.5,1),(5.4,.5),(6.6,.2)),att=1);h('vcl','D3 A2',43.6,49.9,.25,sw((0,.3),(2,1),(4.5,1.1),(5.6,.45),(6.3,.1)),att=1.2,rel=.8);h('vlaT','A3 D4',43.8,48.1,.24,sw((0,.2),(2,1),(4.2,1.1)),att=1,rel=.8,hall=.6)
    h('vlnT','G4',45.3,48.06,.25,sw((0,.3),(1.6,1),(2.7,1.2)),att=.6,rel=.3,hall=.6)
    # the fourth: G falls to F sharp
    G=sw((0,.5),(.5,1.25),(1.2,.7),(2.0,.12));h('vln','F#4 A4',48.04,50.1,.42,G,att=.12,rel=.6,hall=.7);h('vla','D4 A3',48.04,50.1,.4,G,att=.15,rel=.6,hall=.6);h('vcl','F#3',48.04,50.1,.36,G,att=.2,rel=.6,hall=.6)
    R=sw((0,.06),(.8,.45),(1.3,1.35));h('vclT','A2 E3',49.33,50.64,.62,R,att=.3,rel=.04);h('vlaT','A3 D4',49.33,50.64,.6,R,att=.3,rel=.04);h('vlnT','E5 A4 D5',49.33,50.64,.58,R,att=.3,rel=.04,hall=.6);h('cb','A1',49.33,50.64,.6,R,att=.3,rel=.04)
    # ---- act two: D major
    def bed(b0,b1,cb,vc,va,vn,v=.44,sh=None,att=.1,rel=.35):
        t0,t1=b(b0),b(b1);h('cb',cb,t0,t1,v+.05,sh,att,rel,hall=.3);h('vcl',vc,t0,t1,v,sh,att,rel,hall=.35);h('vla',va,t0,t1,v*.95,sh,att,rel);h('vln',vn,t0,t1,v*.95,sh,att,rel,hall=.5)
    bed(76,80.05,'D2','D3 A3','F#4 A4','D5 F#5',.6,sw((0,1.15),(.5,.8),(2.6,.7)),att=.03);bed(80,84.05,'C#2','E3 A3','E4 A4','C#5 E5',.5,sw((0,.8),(1.4,.9),(2.6,.75)))
    bed(84,88.05,'B1','F#3 B3','D4 F#4','A4 D5',.44,sw((0,.7),(1.6,.8),(2.6,1.1)));bed(88,91.95,'G1','D3 B3','D4 F#4','B4 F#5',.52,sw((0,1),(1.2,.95),(2.2,1.0),(2.6,.7)));h('vln','A5',b(88),b(92),.46,sw((0,.5),(1.2,1),(2.6,.8)),att=.2,hall=.65)
    A8=BEAT/2
    def arp(b0,nb,cells,fam='vlaS',v=.4,step=.25,sh=None):
        k=int(round(nb/step));L=cells.split();sp(fam,' '.join(L[i%len(L)] for i in range(k)),b(b0),step*BEAT,v,sh=sh)
    arp(80,4,'E4 A4 C#5 A4','vlaS',.34,.25,lambda u:.5+.5*u);arp(84,4,'D4 F#4 B4 F#4','vlaS',.42);arp(84,4,'B2 B2 F#3 B2','vclS',.48,.5);arp(87,1,'F#5 A5 B5 D6','vlnS',.5);arp(88,4,'D4 G4 B4 G4','vlaS',.45);arp(88,4,'F#5 D5 B5 D5','vlnS',.44);arp(88,4,'G2 G2 D3 G2','vclS',.52,.5)
    bed(92,95.02,'F#1','A2 D3','A3 D4','F#4 A4',.36,att=.06);bed(95,98.05,'G1','G2 D3','B3 D4','G4 B4',.38,att=.06);arp(92,3,'D4 F#4 A4 F#4','vlaS',.42);arp(92,3,'F#2 F#2 A2 F#2','vclS',.5,.5);arp(95,3,'D4 G4 B4 G4','vlaS',.42);arp(95,3,'G2 G2 B2 G2','vclS',.5,.5)
    K=sw((0,.55),(1.33,1),(2.6,1.7));T0,T1=b(98),b(101.97);h('cb','E2',T0,b(100),.42,att=.1,rel=.2);h('cb','A1',b(100),T1,.5,sw((0,.7),(1.3,1.4)),att=.1,rel=.03);h('vclT','E3 G3',T0,b(100.02),.36,att=.15,rel=.2);h('vclT','A2 G3',b(100),T1,.48,sw((0,.7),(1.3,1.5)),att=.1,rel=.03)
    h('vlaT','B3 D4',T0,b(100.02),.36,att=.15,rel=.2);h('vlaT','D4 E4',b(100),T1,.46,sw((0,.7),(1.3,1.5)),att=.1,rel=.03);h('vlnT','D5 G4',T0,b(100.02),.36,att=.15,rel=.2,hall=.6);h('vlnT','E5 G5 D5',b(100),T1,.46,sw((0,.6),(1.3,1.6)),att=.1,rel=.03,hall=.6);sp('vclS',' '.join(['E3','E3','B3','E3']*2+['A2','A2','E3','A2']*2),T0,q,.5,sh=lambda u:.7+.5*u);sp('vlaS',' '.join(['B3','D4']*4+['D4','E4']*4),T0,q,.4,sh=lambda u:.6+.6*u)
    # it waits: B flat, night, one thin held A
    h('cb','Bb1',68.02,70.75,.42,sw((0,1.2),(.8,.5),(2.6,.5)),att=.02,rel=.4);h('vln','A5',68.3,70.8,.17,att=.9,rel=.6,hall=1.);h('vcl','F3 Bb2',68.4,70.75,.2,att=1,rel=.4,hall=.6)
    # sunrise: flat six, flat seven, one
    U=lambda a,z:sw((0,a),(1,z));h('cb','C2',b(106),72.02,.5,U(.55,1),att=.15,rel=.2);h('vcl','G2 E3',b(106),72.02,.46,U(.5,1.1),att=.2,rel=.2);h('vla','C4 G4',b(106),72.02,.46,U(.4,1.2),att=.25,rel=.2);h('vln','D5 G5',b(106),72.02,.46,U(.35,1.3),att=.3,rel=.2,hall=.6);h('vlnT','C6 G5',b(106.5),72.0,.4,U(.3,1.4),att=.3,rel=.1,hall=.6)
    W=sw((0,1.15),(.3,.95),(.75,.4),(1.35,.3));bed(108,110,'D2','D3 A3','F#4 A4','D5 F#5',.68,W,att=.05);h('vln','D6 A5',72,73.33,.5,W,att=.05,hall=.7)
    # proof, verify, model, walls, rules
    bed(110,112.05,'D2','D3 A3','A3 F#4','D5 A4',.42);bed(112,114.55,'C#2','E3 A3','C#4 E4','C#5 A4',.42);bed(114.5,117.05,'B1','F#3 B3','D4 F#4','D5 A4',.42);bed(117,120.02,'G1','D3 B3','D4 F#4','B4 A5',.48,sw((0,1.1),(.6,.8),(2,1)));bed(120,122.55,'F#1','A2 D3','A3 F#4','D5 A5',.46);bed(122.5,125.05,'E2','G3 B3','D4 F#4','B4 G5',.52,sw((0,1.15),(.5,.85),(1.6,.95)));bed(125,127.94,'A1','A2 E3','D4 E4','A4 D5',.48,sw((0,.8),(1,.9),(1.9,1.35)),rel=.06);h('vlnT','E5 A5',b(126),b(127.94),.4,U(.4,1.5),att=.3,rel=.05,hall=.6)
    for b0,nb,va,vc in((110,2,'D4 F#4 A4 F#4','D3 D3 A2 D3'),(112,2.5,'C#4 E4 A4 E4','C#3 C#3 A2 C#3'),(114.5,2.5,'D4 F#4 B4 F#4','B2 B2 F#2 B2'),(117,3,'D4 G4 B4 G4','G2 G2 D3 G2'),(120,2.5,'D4 F#4 A4 F#4','F#2 F#2 A2 F#2'),(122.5,2.5,'E4 G4 B4 G4','E3 E3 B2 E3'),(125,3,'D4 E4 A4 E4','A2 A2 E3 A2')):arp(b0,nb,va,'vlaS',.45);arp(b0,nb,vc,'vclS',.52,.5)
    arp(117,3,'F#5 D5 B5 D5','vlnS',.42);arp(120,2.5,'F#5 D5 A5 D5','vlnS',.44);arp(122.5,2.5,'G5 E5 B5 E5','vlnS',.46);arp(125,3,'D5 A4 E5 A4','vlnS',.48,sh=lambda u:.8+.5*u)
    # ---- act three
    h('cb','D2',85.5,88.75,.22,att=.8,rel=.5);h('vcl','A2 D3',85.5,88.75,.22,att=.9,rel=.6);h('vla','A3 E4',85.7,87.6,.2,att=.8,rel=.5,hall=.6);G=sw((0,.4),(.35,1.1),(1.2,.75));h('vln','F#4 A4',87.55,88.8,.36,G,att=.12,rel=.5,hall=.7);h('vla','D4 F#4',87.55,88.8,.34,G,att=.15,rel=.5,hall=.6)
    h('cb','G1',b(133),b(134.03),.34,att=.3,rel=.2);h('vcl','D3 B2',b(133),b(134.03),.32,att=.3,rel=.2);h('vla','B3 D4',b(133),b(134.03),.32,att=.3,rel=.2);h('vln','F#4 A4',b(133),b(134.03),.32,att=.3,rel=.2,hall=.6)
    R=sw((0,.2),(.7,.6),(1.28,1.5));T0,T1=b(134),b(135.95);h('cb','A1',T0,T1,.7,R,att=.15,rel=.04);h('vclT','A2 E3',T0,T1,.66,R,att=.15,rel=.04);h('vlaT','A3 D4',T0,T1,.64,R,att=.15,rel=.04);h('vlnT','E4 A4 D5',T0,T1,.62,R,att=.15,rel=.04)
    for i,k in enumerate('A4 B4 C#5 D5 E5 F#5 G5 A5 B5 C#6'.split()):s.add(b(134.9)+i*.0727,sample('vlnS',n(k),.12,.42+.05*i,.002,.1,rr=i),1,-.35,.35,.15);s.add(b(134.9)+i*.0727,sample('vlaS',n(k)-12,.12,.4+.05*i,.002,.1,rr=i),1,.2,.35,.15)
    # run: the theme with everything, and its last note is the fourth
    for b0,b1,cb,vc,va in((136,138,'D2','D3 A3','F#4 A4'),(138,140,'A1','E3 A3','E4 C#4'),(140,141,'B1','F#3 B3','D4 F#4'),(141,143,'G1','D3 G3','B3 D4'),(143,143.5,'A1','A2 E3','D4 E4'),(143.5,144,'A1','A2 E3','C#4 E4')):
        t0,t1=b(b0),b(b1)+.03;D=sw((0,1.1),(.3,.92),(t1-t0,1));h('cb',cb,t0,t1,.86,D,att=.012,rel=.14);h('vcl',vc,t0,t1,.8,D,att=.012,rel=.14);h('vla',va,t0,t1,.78,D,att=.012,rel=.14)
    for b0,b1,k in((136,137,'D5'),(137,139,'A5'),(139,140,'G5'),(140,141,'F#5'),(141,142,'B5'),(142,143,'D6'),(143,143.5,'C#6'),(143.5,144,'E6')):
        D=sw((0,1),(.2,1),(b(b1-b0),1.08));h('vln',k,b(b0),b(b1)+.05,.96,D,att=.02,rel=.1,pan=-.45,g=1.15);h('vln',k[:-1]+str(int(k[-1])-1),b(b0),b(b1)+.05,.9,D,att=.02,rel=.1,pan=-.1);OPT.get('trem',0) and h('vlnT',k,b(b0),b(b1)+.05,.55,D,att=.02,rel=.1,pan=-.3)
    if OPT.get('low8',0):                                                      # the theme again an octave down, where it is warm
        for b0,b1,k in((136,137,'D4'),(137,139,'A4'),(139,140,'G4'),(140,141,'F#4'),(141,142,'B4'),(142,143,'D5'),(143,143.5,'C#5'),(143.5,144,'E5')):D=sw((0,1),(.2,1),(b(b1-b0),1.08));h('vcl',k,b(b0),b(b1)+.06,.92,D,att=.03,rel=.12,pan=.2,g=OPT['low8']);h('vla',k,b(b0),b(b1)+.06,.88,D,att=.03,rel=.12,pan=.05,g=OPT['low8'])
    for b0,nb,va,vc,vn in((136,2,'D4 A4 F#4 A4','D3 D3 D2 D3','A4 D5 F#5 D5'),(138,2,'C#4 A4 E4 A4','A2 A2 E3 A2','A4 C#5 E5 C#5'),(140,1,'D4 B4 F#4 B4','B2 B2 B2 B2','B4 D5 F#5 D5'),(141,2,'D4 B4 G4 B4','G2 G2 G2 G2','B4 D5 G5 D5'),(143,1,'E4 A4 D5 A4','A2 A2 A2 A2','A4 D5 E5 C#5')):q_=OPT.get('sp',(0,.6,0));q_[0] and arp(b0,nb,va,'vlaS',q_[0]);q_[1] and arp(b0,nb,vc,'vclS',q_[1]);q_[2] and arp(b0,nb,vn,'vlnS',q_[2])
    E=sw((0,1.15),(.5,.95),(1.3,.55),(2.3,.22),(3.2,.05));T=96.0
    for f,k,v in(('cb','D2',.95),('vcl','D2 A2 D3',.88),('vla','A3 D4 F#4',.84),('vln','A4 D5 F#5 A5 F#6',.86)):h(f,k,T,99.0,v,E,att=.012,rel=1.0,hall=.6)
    h('vlnT','F#5 D6',T,97.6,.55,sw((0,1),(1.6,.2)),att=.02,rel=.6,hall=.6);h('vcl','D3 A2',98.6,100.9,.17,att=.7,rel=.6,hall=.7);h('vla','A3 D4',98.8,100.9,.15,att=.8,rel=.6,hall=.7);h('vln','A4',99.6,100.9,.14,att=.6,rel=.6,hall=.8)
    return s
# ---------------------------------------------------------------- brass
def brass():
    s=Stem()
    def h(f,notes,t0,t1,v=.5,shape=None,att=.05,rel=.35,hall=.5,g=1):
        if away(t0,t1):return
        for i,k in enumerate(notes.split()):s.add(t0+J(.006),held(f,n(k),t1-t0,min(1,v*(1+J(.03))),att,rel,shape),g,PAN[f]+(.1*(i%2)-.05),hall,.15)
    P=sw((0,1.2),(.25,.7),(.6,.3),(1,.1))
    h('tba','G1',9.333,10.3,.9,P,.01);h('tbn','G2 D3',9.333,10.3,.9,P,.01);h('hn','Bb3 D4',9.333,10.3,.85,P,.01);h('tba','G1',10.62,11.4,.7,P,.01);h('tbn','G2 D3',10.62,11.4,.72,P,.01)
    h('hn','G3 D4',11.95,13.33,.34,sw((0,.2),(1.1,1.1),(1.35,.9)),.3,.1);h('tbn','Eb3 Bb2',11.95,13.33,.32,sw((0,.2),(1.1,1.1),(1.35,.9)),.3,.1)
    h('hn','A3',18.6,19.96,.4,sw((0,.2),(1.3,1.4)),.3,.06);h('tba','A1',18.6,19.96,.4,sw((0,.2),(1.3,1.4)),.3,.06)
    for i,(t,hh) in enumerate(((20,'A3 D3'),(22,'Bb3 F3'),(24,'C#4 G3'))):
        P=sw((0,1.15),(.2,.75),(.45,.12));h('tba','D2',t,t+.42,.8+.05*i,P,.008,.15);h('tbn','D3 A2',t,t+.42,.8+.05*i,P,.008,.15);h('hn',hh,t,t+2,.42+.07*i,sw((0,.9),(.4,.6),(1.9,1.0)),.02,.12)
    h('tba','D2',26,26.6,.8,P,.008,.2);h('tbn','D3 A2',26,26.6,.7,P,.008,.2)
    for i,k in enumerate(('D','Eb','E','F')):
        t=29.333+i*BEAT;L=.16 if i<3 else .34;v=min(1,.84+.06*i);h('tba',k+'2',t,t+L,v,None,.004,.1,.6,1.2);h('tbn',k+'2 '+k+'3',t,t+L,v,None,.004,.1,.6,1.2);h('hn',k+'3 '+k+'4',t,t+L,v,None,.004,.1,.6,1.2)
    R=sw((0,.1),(1.1,.7),(1.5,1.4));h('tba','A1',38.4,39.94,.6,R,.2,.04);h('tbn','A2 E3',38.4,39.94,.6,R,.2,.04);h('hn','C#4 G3 A3',38.4,39.94,.6,R,.2,.04)
    for t0,t1,u,tb,hh in((40,41.5,'D2','D3 A2','D4 A3 F3'),(41.46,42.24,'F1','F2 C3','A4 F4 C4'),(42.2,43.5,'G1','G2 D3','G4 D4 Bb3')):
        D=sw((0,1.15),(.3,.85),(t1-t0,.95)) if t0<42 else sw((0,1.1),(.38,.8),(.42,1.15),(.9,.7),(1.3,.2));h('tba',u,t0,t1,.88,D,.012,.2);h('tbn',tb,t0,t1,.84,D,.012,.2);h('hn',hh,t0,t1,.92,D,.012,.2,g=1.1)
    G=sw((0,.3),(.6,1.2),(1.3,.6),(1.9,.1));h('hn','F#3 A3 D4',48.06,50,.34,G,.25,.6,.8)
    # act two theme
    def mel(L,v,o=0,fam='hn',g=1.,hall=.5):
        for b0,b1,k in L:
            if away(b(b0),b(b1)):continue
            y=held(fam,n(k)+12*o,b(b1-b0)+.05,v*(1+J(.02)),.045,.16,sw((0,.85),(min(.5,b(b1-b0)*.4),1.08),(b(b1-b0)+.05,.92)));s.add(b(b0)+J(.006),y,g,PAN[fam],hall,.15)
    T1=[(76,77.5,'D4'),(77.5,80,'A4'),(80,81.5,'G4'),(81.5,83,'F#4'),(83,84,'E4')];mel(T1,.72);mel(T1,.5,-1);D=sw((0,1.15),(.4,.7),(2.6,.55));h('tba','D2',b(76),b(80),.6,D,.015);h('tbn','D3 A2 F#3',b(76),b(80),.52,D,.015);h('tba','C#2',b(80),b(84),.4);h('tbn','A2 E3',b(80),b(84),.38)
    mel([(84,86,'F#4'),(86,87,'D4'),(87,88,'E4')],.42);mel([(88,90,'F#4'),(90,91,'A4'),(91,92,'B4')],.58);h('tbn','G2 D3 B3',b(88),b(91.9),.46,sw((0,.7),(1,1),(2.6,.7)),.08);h('tba','G1',b(88),b(91.9),.5,sw((0,1),(2.6,.7)),.04)
    h('tba','Bb1',68,69.2,.8,sw((0,1.1),(.3,.5),(1.2,.05)),.01,.4);h('tbn','Bb2 F3',68,69.0,.7,sw((0,1.1),(.3,.45),(1,.05)),.01,.4)
    h('hn','Bb3 F3',70.1,b(106.03),.3,sw((0,.2),(.55,1)),.25,.15);h('hn','C4 G3 E4',b(106),72.02,.48,sw((0,.5),(1.3,1.35)),.1,.1);h('tbn','C3 G2',b(106),72.02,.46,sw((0,.4),(1.3,1.35)),.12,.1);W=sw((0,1.15),(.3,.9),(.8,.35),(1.3,.12));h('hn','D4 A3 F#4',72,73.3,.72,W,.02,.3);h('tbn','D3 A2',72,73.3,.66,W,.02,.3);h('tba','D2',72,73.3,.7,W,.02,.3)
    mel([(110,112,'A3'),(112,114.5,'C#4'),(114.5,117,'D4'),(117,118.5,'D4'),(118.5,120,'E4')],.36);mel([(120,121,'F#4'),(121,122.5,'A4'),(122.5,124,'B4'),(124,125,'A4'),(125,127.9,'E4')],.56);D=sw((0,1.1),(.5,.75),(1.6,.8));h('tbn','E3 B2 G3',b(122.5),b(125),.5,D,.02);h('tba','E2',b(122.5),b(125),.56,D,.02);h('tbn','A2 D3',b(125),b(127.93),.48,sw((0,.7),(1.9,1.35)),.05,.05);h('tba','A1',b(125),b(127.93),.52,sw((0,.7),(1.9,1.35)),.05,.05)
    h('hn','D3 A3',87.6,88.8,.24,sw((0,.3),(.4,1),(1.2,.6)),.2,.4,.7);R=sw((0,.15),(.7,.6),(1.28,1.45));h('tba','A1',b(134),b(135.95),.7,R,.15,.04);h('tbn','A2 E3 A3',b(134),b(135.95),.68,R,.15,.04);h('hn','D4 E4 A3',b(134),b(135.95),.66,R,.15,.04)
    RUN=[(136,137,'D4'),(137,139,'A4'),(139,140,'G4'),(140,141,'F#4'),(141,142,'B4'),(142,143,'D5'),(143,143.5,'C#5'),(143.5,144,'E5')];bv=OPT.get('brv',.98);bg=(.98/bv)**1.35;mel(RUN,bv,0,g=1.25*bg);mel(RUN,bv*.92,-1,g=1.*bg)
    mel(RUN,bv*.86,-1,'tbn',.8*bg)
    for b0,b1,u,tb in((136,138,'D2','D3 A2'),(138,140,'A1','E3 A2'),(140,141,'B1','F#3 B2'),(141,143,'G1','D3 G2'),(143,144,'A1','E3 A2')):D=sw((0,1.15),(.25,.85),(b(b1-b0),.95));h('tba',u,b(b0),b(b1)+.03,.95,D,.01,.12,.45,1.1);h('tbn',tb,b(b0),b(b1)+.03,.86,D,.01,.12,.45)
    E=sw((0,1.15),(.5,.9),(1.3,.5),(2.2,.15),(2.8,.02));h('tba','D2 D1',96,98.6,.95,E,.01,.8,.6);h('tbn','D3 A3 A2',96,98.6,.92,E,.01,.8,.6);h('hn','D4 F#4 A4 D5',96,98.6,.94,E,.01,.8,.6)
    return s
# ---------------------------------------------------------------- keys, glass and the four lime notes
def keys():
    s=Stem()
    def p(t,ks,v=.4,L=3,hall=.45,pan=-.05,g=1):
        if away(t,t+L):return
        for i,k in enumerate(ks.split()):s.add(t+J(.004)+.004*i,sample('pno',n(k),L,v*(1+J(.03)),.001,.7),1.55*g,pan+(n(k)-60)/90,hall,.12)
    def lime(t,k,v=.6,L=4.5,o=0):
        """The sound of a harness closing: struck glass, bowed bronze, a pure tone inside it."""
        if away(t,t+L):return
        m=n(k)+12*o;f=hz(m);D=[(0,1),(.5,.8),(1.6,.35),(L,.1)];s.add(t-.004,sample('glk',m+12,2.2,.62*v+.1,.0005,1.),.42,.1,.9,.1);s.add(t-.05,sample('vib',m,L,.62*v,.09,1.8,D),.50,-.25,.9);s.add(t-.06,sample('wine',m,L,.6*v,.12,2,D),.36,.3,1.)
        d=L+1.5;tt=np.arange(int(d*SR))/SR;y=sum(a*np.sin(2*np.pi*f*h*tt*(1+c))*np.exp(-tt/q) for h,a,q,c in((1,.5,1.0,0),(1,.35,.9,.0011),(2,.26,.7,0),(3,.09,.55,0),(4.01,.05,.3,0),(6.02,.03,.12,0)))*np.minimum(1,tt/.004)*np.minimum(1,(d-tt)/.4);s.add(t,y*.050*v,1,0,.9,.1);p(t,k+' '+k[:-1]+str(int(k[-1])-1),.40*v+.06,3,.6,g=.8)
    # act one
    p(.02,'D2 D1',.5,5,.6);p(b(2),'A3',.3);p(b(3),'D4',.32);p(b(4),'E4',.3);lime(3.44,'D5',.85)
    p(b(8),'Bb2 F3',.34,4);p(b(9),'A3',.28);p(b(10),'D4',.3);lime(7.42,'A5',.8)
    p(9.333,'G1 G2',.85,4,.6);lime(11.86,'G5',.85)
    r=np.random.default_rng(9)
    for i in range(26):
        t=11.98+1.3*(i/26)**.8;k=r.choice(['D6','G6','A6','Bb6','D7','G5','A5']);s.add(t+.02*r.random(),sample('glk',n(k)+12*(n(k)<84),1.2,.16+.012*i,.0005,.8),.5,r.uniform(-.85,.85),1.)
    for i,bb in enumerate((21,23,25,27,29)):p(b(bb),'E5',.26+.02*i,3,.9,.1)
    p(b(20),'A1',.42,5,.6);p(b(25),'Bb1',.42,4,.6);p(18.45,'A1 A0',.62,3,.6)
    for i,k in enumerate('D6 A5 E6 F6 A6 D7 E6 A6 F6 D7 A6 E7'.split()):s.add(18.5+i*.066,sample('glk',n(k) if n(k)>78 else n(k)+12,.8,.3,.0005,.5),.55,-.6+i*.11,.8)
    for t in(20,22,24):p(t,'D1 D2',.8,1.9,.35)
    for i in range(12):p(20+i*BEAT/1,'D5' if i%3 else 'A5',.16 if i<9 else 0,.6,.7,.35) if i<9 else None
    p(26,'D1 D2',.7,2.6,.4)
    for i,k in enumerate(('D','Eb','E','F')):p(29.333+i*BEAT,k+'1 '+k+'2 '+k+'3',.95,.5 if i<3 else 1.2,.6)
    p(b(50),'D4 D3',.3,2.4,.7);p(b(52),'C4 C3',.3,2.2,.7);p(36,'Bb1 Bb0',.5,2,.6);p(37.5,'A1 A0',.5,2.4,.5)
    p(40,'D1 D2 D3',.92,1.6,.5);p(41.46,'F1 F2 A3',.9,.9,.5);p(42.2,'G1 G2 D3',.92,1.3,.5);p(42.6,'G1 G0',.85,1.3,.5)
    lime(43.67,'D5',.6);lime(44.97,'A5',.55);lime(45.28,'G5',.6);p(46.68,'D3 A2',.26,3,.8)
    lime(48.04,'F#5',1.0,5);p(48.04,'D2 D3 A3',.42,4,.8);s.add(48.1,sample('wine',n('F#6'),3.6,.34,.5,1.6),1,.45,1.);s.add(48.12,sample('wine',n('D6'),3.6,.26,.7,1.6),1,-.45,1.)
    # act two: piano pulse in eighths
    def pulse(b0,nb,cells,v=.34,step=.5,L=.9,hall=.3):
        C=cells.split('|');k=int(round(nb/step))
        if away(b(b0),b(b0+nb)):return
        for i in range(k):
            c=C[i%len(C)].split()
            for q in c:
                if q!='.':s.add(b(b0+i*step)+J(.004),sample('pno',n(q),L,v*(1.15 if i%4==0 else .9)*(1+J(.04)),.001,.35),2.1,(n(q)-66)/40,hall,.15)
    p(b(76),'D1 D2 A2 D3',.8,5,.45);p(b(80),'C#2 A2',.55,4,.4);p(b(84),'B1 B2',.55,4,.4);p(b(88),'G1 G2',.62,4,.4)
    pulse(76,4,'D5 F#5|A4|D5|A4|E5|A4|D5|A4',.42);pulse(80,4,'C#5 E5|A4|C#5|A4|E5|A4|C#5|A4',.4);pulse(84,4,'D5 F#5|A4|D5|B4|E5|A4|D5|B4',.4);pulse(88,4,'D5 F#5|B4|D5|A4|F#5|B4|D5|A4',.44)
    p(b(92),'F#1 F#2',.5,3,.35);p(b(95),'G1 G2',.5,3,.35);p(b(98),'E1 E2',.5,2.4,.35);p(b(100),'A1 A2',.55,1.3,.35);pulse(92,3,'D5 F#5|A4|D5|A4|F#5|A4',.38);pulse(95,3,'D5 G5|B4|D5|B4|G5|B4',.38);pulse(98,2,'D5 G5|B4|E5|B4',.38);pulse(100,1.95,'D5 G5|A4|E5 G5|A4',.44)
    W=[(64.10,'D6'),(64.19,'E6'),(64.28,'F#6'),(64.37,'A6')]
    for t,k in W:s.add(t,sample('glk',n(k)+12,1.4,.5,.0005,.8),.6,-.3+.2*W.index((t,k)),.8);s.add(t,sample('pno',n(k),1,.34,.001,.5),1,.2,.6)
    p(68.0,'Bb0 Bb1',.9,5,.6);s.add(68.28,sample('bell',n('A5'),4,.36,.001,1.5),.8,.2,.9);s.add(68.28,sample('vib',n('A5'),3,.3,.05,1.5),1,.2,.9);s.add(68.50,sample('bell',n('E5'),4,.32,.001,1.5),.8,-.15,.9);p(b(105),'A4',.24,2,.9)
    p(b(108),'D1 D2 A2 F#3 D4',.72,2.6,.5);p(b(108),'A5 D6 F#6',.4,2,.8)
    for b0,nb,bass,c in((110,2,'D2 D1','D5 F#5|A4|D5|A4'),(112,2.5,'C#2','C#5 E5|A4|E5|A4|C#5'),(114.5,2.5,'B1 B0','D5 F#5|B4|D5|A4|F#5'),(117,3,'G1 G2','D5 F#5|B4|D5|A4|F#5|B4'),(120,2.5,'F#1 F#2','F#5|A4|D5|A4|F#5'),(122.5,2.5,'E1 E2','D5 G5|B4|F#5|B4|G5'),(125,3,'A1 A2','D5 E5|A4|E5|A4|D5 E5|A4')):p(b(b0),bass,.52,b(nb),.3);pulse(b0,nb,c,.4)
    for i,k in enumerate('D5 E5 F#5 A5 B5 C#6 D6 E6 F#6 A6'.split()):s.add(78.10+.05*i,sample('glk',n(k)+12,1.6,.36+.025*i,.0005,.9),.55,-.7+.15*i,.9);s.add(78.10+.05*i,sample('pno',n(k),.9,.3,.001,.5),1,-.4+.09*i,.5)
    lime(78.62,'D6',.5,3)
    for i,k in enumerate('D5 E5 F#5 A5 B5 D6'.split()):t=80+.262*i;p(t,k+' '+k[:-1]+str(int(k[-1])-1),.55,.7,.35,-.3+.12*i);s.add(t,sample('glk',n(k)+12,.8,.42,.0005,.4),.5,-.3+.12*i,.6)
    # act three
    p(b(128.3),'D4 A3',.24,3,.9);p(b(129.5),'E5',.24,3,.9);lime(86.95,'D5',.62,3);lime(87.2,'A5',.6,3);lime(87.4,'G5',.6,1.2);lime(87.55,'F#5',.9,3.5);p(87.55,'D2 D3',.4,2.5,.7);p(b(133),'G2 D3 A3',.34,1.6,.6);p(b(134),'A1 A2',.42,1.6,.5)
    p(b(136),'D1 D2 D3 A3',1,1.4,.35);p(b(138),'A1 A0 E2',.9,1.3,.35);p(b(140),'B1 B0 F#2',.9,.7,.35);p(b(141),'G1 G0 D2',.95,1.4,.35);p(b(143),'A1 A0 E2',.95,.7,.35)
    for i,(b0,k) in enumerate(((136,'D5 A5 D6'),(137,'A5 D6 F#6'),(138,'A5 C#6 E6'),(139,'G5 C#6 E6'),(140,'F#5 B5 D6'),(141,'B5 D6 G6'),(142,'D6 G6 B6'),(143,'C#6 E6 A6'))):p(b(b0),k,.66,.7,.4);p(b(b0+.5),k,.46,.4,.4)
    if OPT.get('pulse',1):
        for b0,nb,c in((136,2,'D5 F#5|A4|D5|A4'),(138,2,'C#5 E5|A4|C#5|A4'),(140,1,'D5 F#5|B4'),(141,2,'D5 G5|B4|D5|B4'),(143,1,'D5 E5|C#5 E5')):pulse(b0,nb,c,.62)
    p(96,'D1 D2 A2 D3 F#3 A3',1,4.5,.6);p(96,'D5 F#5 A5 D6 F#6',.8,4,.7);lime(96.0,'F#5',1.,4);s.add(96,sample('bell',n('D5'),4,.7,.001,2),1,.2,.9);s.add(96,sample('bell',n('F#5'),4,.5,.001,2),1,-.2,.9)
    # the last word: D, A, G, F sharp, alone
    for t,k,v in((98.333,'D5',.46),(98.667,'A5',.46),(99.0,'G5',.46),(99.667,'F#5',.56)):p(t,k,v,2.4,.8);s.add(t-.05,sample('vib',n(k),2.2,.26,.08,1.4),1.2,-.2,.9);s.add(t,sample('glk',n(k)+12,1.6,.24,.0005,1),.5,.2,.9)
    p(99.667,'D2 A2 D3',.36,2.4,.8);s.add(99.7,sample('wine',n('F#6'),1.4,.2,.4,.8),1,.3,1.)
    return s
if __name__=='__main__':
    for k in sys.argv[1:]:
        t=time.time();x=globals()[k]();x.save(k);print(f'{k}: {time.time()-t:.0f}s peak dry {abs(x.dry).max():.2f} rms {20*np.log10(np.sqrt((x.dry**2).mean())):.1f} dB')
