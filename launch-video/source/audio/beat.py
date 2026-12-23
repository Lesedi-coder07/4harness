"""Percussion and synthesis: groove, impacts, pads, sub, risers and the glassy pluck that stands for an agent at work."""
import sys,time;from lib import *
def kick(v=1,f0=118,f1=47,d=.24): m=int(.5*SR);t=np.arange(m)/SR;f=f1+(f0-f1)*np.exp(-t/.022);y=np.sin(2*np.pi*np.cumsum(f)/SR)*np.exp(-t/(d*.55))*np.minimum(1,t/.0012);c=lp(noise(.5,1)[:,0],5200)*np.exp(-t/.0035)*.35;return ((y+c)*v).astype('float32')
def clap(v=1):
    x=noise(.42);t=np.arange(len(x))/SR;e=sum(np.where(t>=o,np.exp(-(t-o)/.0055),0) for o in(0,.0105,.0215))+np.where(t>=.031,np.exp(-(t-.031)/.075),0)*.8;return bp(x,900,4200)*(e*v*2.4)[:,None].astype('float32')
def shk(v=1,d=.028): x=noise(.14);t=np.arange(len(x))/SR;return hp(x,6500)*(np.minimum(1,t/.006)*np.exp(-t/d)*v*1.6)[:,None].astype('float32')
def subdrop(v=1,f0=82,f1=31,d=1.5): m=int((d*2)*SR);t=np.arange(m)/SR;f=f1+(f0-f1)*np.exp(-t/.09);y=np.sin(2*np.pi*np.cumsum(f)/SR);y=np.tanh(y*1.6)/1.1;return (y*np.exp(-t/(d*.5))*np.minimum(1,t/.004)*np.minimum(1,(2*d-t)/.2)*v).astype('float32')
def pluck(m,v=.5,d=.34,bright=1.):
    """Two-operator FM: a small glass bell with a soft edge."""
    L=int((d*4.2)*SR);t=np.arange(L)/SR;f=hz(m);out=[]
    for c in(-1.,1.):g=f*(1+c*.0011);I=1.7*bright*np.exp(-t/.05)+.22;out.append(np.sin(2*np.pi*g*t+I*np.sin(2*np.pi*g*3.0*t))*.8+.25*np.sin(2*np.pi*g*2*t)*np.exp(-t/.09))
    e=np.minimum(1,t/.0018)*np.exp(-t/d)*np.minimum(1,(L/SR-t)/.05);return (np.stack(out,1)*(e*v*.32)[:,None]).astype('float32')
def pad(notes,dur,v=.4,cut=900,a=1.2,r=1.2,shape=None,wid=.8,cut2=None):
    """Seven detuned saws a note, darkened by a moving filter."""
    m=int((dur+r)*SR);t=np.arange(m)/SR;o=np.zeros((m,2));g=np.random.default_rng(int(sum(n(k) for k in notes.split())*7+dur*10))
    for k in notes.split():
        f=hz(n(k));H=int(min(28,7000/f))
        for d in(-9,-5,-2,1,4,7,11):
            ph=g.uniform(0,2*np.pi);w=2*np.pi*f*2**((d+1.2*np.sin(g.uniform(0,6)))/1200);y=np.zeros(m);p=(w*t+ph)
            for h in range(1,H+1):
                if f*h>cut*3.2 and h>1:break
                y+=np.sin(h*p+h*ph)/h
            q=.5+.5*wid*np.clip(d/9,-1,1);o[:,0]+=y*np.sqrt(1-q);o[:,1]+=y*np.sqrt(q)
    o/=np.sqrt(len(notes.split()))*7;e=np.clip(t/a,0,1);e=e*e*(3-2*e)*np.where(t>dur,np.cos(np.clip((t-dur)/r,0,1)*np.pi/2)**2,1)
    if shape:e=e*np.interp(t,[x for x,_ in shape],[y for _,y in shape])
    fc=np.interp(t,[0,dur*.6,dur],[cut*.7,cut,cut2 or cut*.8]);return tv_lp((o*e[:,None]*v*.55).astype('float32'),fc)
def wire(m,d=.15,v=.5,fc=700,q=.9):
    """One pulse of the machine: two saws and a square, closed by its own filter envelope."""
    L=int((d+.12)*SR);t=np.arange(L)/SR;f=hz(m);y=np.zeros((L,2));H=int(min(40,6000/f))
    for c,p in((-6,0),(5,1)):
        w=2*np.pi*f*2**(c/1200)*t
        for h in range(1,H+1):
            g=1/np.sqrt(1+(h*f/(fc*(.35+1.5*np.exp(-t/.045))))**6);y[:,p]+=np.sin(h*w+h*.7*p)/h*g*(1 if h%2 else .7)
    e=np.minimum(1,t/.003)*np.where(t<d*.55,1,np.exp(-(t-d*.55)/.035))*np.minimum(1,(L/SR-t)/.01);return (y*(e*v*.42)[:,None]).astype('float32')
def riser(d,v=.5,f0=300,f1=7000,k=2.4,tone_=None,seed=3):
    """Noise that climbs and tightens until it is cut."""
    m=int(d*SR);u=np.arange(m)/m;x=noise(d,2,seed);fc=f0*(f1/f0)**(u**1.3);y=tv_lp(hp(x,140),fc)*(u**k*v*2.2)[:,None].astype('float32')
    if tone_:f=hz(n(tone_))*2**(u**1.6);p=2*np.pi*np.cumsum(f)/SR;z=sum(np.sin(p*h)/h for h in(1,2,3,4.01));y+=(z*u**k*v*.10)[:,None].astype('float32')
    y[-240:]*=np.linspace(1,0,240)[:,None].astype('float32');return y
def ks(f,d=3,v=.6,bright=.5,seed=1,damp=.9965):
    """Karplus-Strong string, tuned with a fractional delay."""
    N_=int(d*SR);P=SR/f-.5;L=int(P);fr=P-L;r=np.random.default_rng(seed);b0=lp(r.standard_normal(L+2).astype('float32')*.5,400+9000*bright,1);y=np.zeros(N_+L+2);y[:L+2]=b0
    i=L+2;D=damp
    while i<len(y):
        j=min(L-1,len(y)-i);a=y[i-L:i-L+j];c=y[i-L-1:i-L-1+j];e=y[i-L-2:i-L-2+j];x=(1-fr)*a+fr*c;x2=(1-fr)*c+fr*e;y[i:i+j]=D*(.5*x+.5*x2);i+=j
    y=y[L+2:];return (y/abs(y).max()*v).astype('float32')
def impact(s,t,v=1,sub=1,air=.5,bd=1,hall=.5,dark=False):
    if away(t,t+3):return
    s.add(t,subdrop(.62*v*sub),1,0,.05)
    h=raw(BD+'hit_ff.wav')[:int(3.5*SR)];s.add(t-.012,h*(.62*v*bd),1,0,hall*.5,.1);k=raw(BN+'v7_rr1_Sum.wav')[:int(1.2*SR)];s.add(t-.022,lp(k,700 if dark else 5000)*(.6*v*bd),1,0,hall,.2)
    x=noise(1.6);e=np.exp(-np.arange(len(x))/SR/.16)[:,None].astype('float32');s.add(t,lp(x,900 if dark else 3200)*e*(.5*v*air),1,0,hall,.1)
def cym(s,t,f,v,L=5,hall=.35,pan=0,pre=0,fade=1.2): x=raw(CY+f+'.wav')[:int((L+pre)*SR)].copy();q=int(fade*SR);x[-q:]*=np.linspace(1,0,q)[:,None].astype('float32')**2;s.add(t-pre,x*v,1,pan,hall,0)
def swell(s,t,v,which='cresc_2s',cut=.02):
    """A rolled cymbal whose peak lands on t and is choked there."""
    pk={'cresc_1.5s':1.23,'cresc_2s':1.53,'cresc_4s':3.55,'cresc_7.5s':7.18}[which];x=raw(CY+which+'.wav')[:int((pk+cut)*SR)].copy();q=int(cut*SR);x[-q:]*=np.linspace(1,0,q)[:,None].astype('float32');s.add(t-pk,x*v,1,0,.3)
def heart(s,t,v=.5): s.add(t,lp(kick(1,70,38,.3),180)*v,1,0,.05,.15);s.add(t+.19,lp(kick(1,62,36,.26),160)*v*.7,1,0,.05,.15)
def perc():
    s=Stem();tm=lambda t,k,v,p=.05,hall=.35:s.add(t-.006,sample('timp',n(k),2.4,v,.001,.8),1,p,hall,.15)
    def roll(t0,t1,k,v0,v1,step=.062):
        m=int((t1-t0)/step)
        for i in range(m):u=i/m;tm(t0+i*step+rng.normal(0,.003),k,v0+(v1-v0)*u**1.7,.05,.3)
    kk=lambda t,v=.5:s.add(t,kick(v),1.15,0,0,.06);cl=lambda t,v=.2:s.add(t,clap(v),1,.05,.18,.3)
    def tomh(t,v,p=0,low=1.): x=raw(TM+'Mallet/TomH_HitM_v4_rr%d_Mid.wav'%(1+int(t*7)%2))[:int(1.1*SR)];i=np.arange(int(len(x)*low)-2)/low;x=np.stack([np.interp(i,np.arange(len(x)),x[:,c]) for c in(0,1)],1).astype('float32');s.add(t-.008,x*v,1,p,.3,.25)
    # act one
    impact(s,9.333,1.05,1,.9,1,.7);tm(9.333,'G2',.85);swell(s,9.333,.4,'cresc_1.5s');impact(s,10.62,.7,.8,.7,.8,.7);tm(10.62,'G2',.65)
    impact(s,18.45,.4,1,.1,.5,.5,True);roll(18.9,19.95,'A2',.12,.6);swell(s,19.98,.55,'cresc_1.5s')
    for i,t in enumerate((20,22,24)):impact(s,t,.62+.1*i,.9,.35,1,.4,True);tm(t,'D2',.75+.05*i);tm(t+BEAT*2.5,'D2',.3+.06*i);tm(t+BEAT*2.75,'D2',.36+.06*i)
    for i in range(36):
        t=20+i*BEAT/4
        if i%4 in(2,3) and i%12>5:tomh(t,.10+.006*i,(-1)**i*.3,1.35)
    impact(s,26,.6,1,.2,.9,.5,True)
    for i in range(4):t=29.333+i*BEAT;v=.78+.08*i;impact(s,t,v,.9,.7,1,.75);tm(t,('D2','Eb2','E2','F2')[i],.85+.05*i,0,.6);tomh(t,.7,0,1.5);cym(s,t,'hit_stick_f1',.16+.05*i,2,.4,.2)
    impact(s,36,.62,1.1,0,.9,.4,True);heart(s,36.62,.34);heart(s,37.14,.26)
    roll(38.2,39.94,'A2',.1,.85);swell(s,39.98,.75,'cresc_2s');swell(s,39.98,.4,'cresc_4s')
    for t,k,v in((40,'D2',1.05),(41.46,'F2',.9),(42.2,'G2',.9),(42.6,'G2',.8)):impact(s,t,v,1,.8,1,.6);tm(t,k,.95);cym(s,t,'hit_fff1',.34*v,3.2,.35,-.15,.03)
    for i,o in enumerate((.5,.75,1,1.5,1.75,1.95)):tm(40+o*BEAT,'D2' if i<3 else 'F2',.5+.05*i);tomh(40+o*BEAT,.3,.2*(-1)**i,1.5)
    swell(s,50.655,.62,'cresc_2s');roll(49.7,50.6,'A2',.06,.6)
    # act two
    impact(s,50.667,.85,1,.7,.8,.6);cym(s,50.667,'hit_f1',.42,5,.4,.1);tm(50.667,'D2',.7)
    for x,v in((76,.5),(78,.34),(79.5,.3),(80,.46),(82,.36),(83.5,.34)):kk(b(x),v)
    for i in range(16):s.add(b(80+i*.25),shk(.05+.006*i),1,.35)
    def groove(b0,b1,v=.5,c=.2,h=.12,kp=(0,1.5,2,3.5)):
        x=b0
        while x<b1-1e-6:
            r=(x-b0)%4;hb=round(x*4)/4
            if any(abs(r-q)<1e-6 for q in kp):kk(b(x),v*(1 if r in(0,2) else .72))
            if abs((x%2)-1)<1e-6 and c:cl(b(x),c)
            i=int(round(x*4));s.add(b(x)+rng.normal(0,.002),shk(h*(1.2 if i%4==2 else .85 if i%2==0 else .5)),1,.35 if i%2 else .25);x+=.25
    groove(84,92,.52,.17,.13);swell(s,b(87.05)+.02,.18,'cresc_2s',.05);cym(s,b(88),'hit_f1',.36,4.5,.4,-.2);swell(s,61.31,.32,'cresc_1.5s');impact(s,b(88),.4,.9,.2,.6,.4)
    groove(92,98,.44,.12,.10,(0,2,3));groove(98,101.9,.42,0,.08,(0,1,2,3));roll(66.7,67.93,'A2',.06,.6);swell(s,67.97,.6,'cresc_2s');swell(s,67.97,.3,'cresc_4s');cym(s,61.333,'hit_mp1',.2,3,.4)
    impact(s,68,1.0,1.25,.55,1,.8,True);tm(68,'Bb2',.6,0,.6)
    for t,v in((68.98,.42),(69.95,.38),(70.72,.3)):heart(s,t,v)
    swell(s,71.99,.5,'cresc_2s',.12);roll(71,71.95,'G2',.05,.45);impact(s,72.0,.55,.9,.4,.7,.6);cym(s,72.0,'hit_f1',.42,5,.45,0);tm(72,'D2',.55)
    groove(110,114.5,.5,.16,.12);groove(114.5,120,.5,.16,.12,(0,1.5,2.5,3.5));groove(120,125,.54,.2,.15);groove(125,127.8,.54,0,.15,(0,1,2,2.5))
    impact(s,73.333,.4,.9,.25,.6,.4);impact(s,78.0,.45,.9,.25,.6,.4);cym(s,78.0,'hit_f1',.26,3.5,.4,.2);impact(s,80,.45,.9,.3,.7,.35);impact(s,82.48,.62,1.2,.3,.8,.5);cym(s,82.48,'hit_mp1',.3,3,.5);roll(84.2,85.22,'A2',.08,.5);swell(s,85.31,.5,'cresc_1.5s')
    # act three
    heart(s,85.75,.24);heart(s,88.87,.5);roll(89.5,90.6,'A2',.08,1);swell(s,90.655,.95,'cresc_2s');swell(s,90.655,.5,'cresc_4s');x=raw(BD+'cresc_short.wav');i=int(6.64*SR);y=x[i-int(1.6*SR):i].copy();y*=np.linspace(0,1,len(y))[:,None].astype('float32');s.add(90.64-1.6,y*.6,1,0,.2)
    P=OPT.get('perc',4);root=('D2','D2','A2','A2','B2','G2','G2','A2')
    if P==4:                                                                  # the groove of act two, given its head
        for i in range(8):
            t=b(136+i);kk(t,.72);i%2 and cl(t,.24)
            if i in(1,3,6):kk(t+.75*BEAT,.4)
            for j in range(4):s.add(t+j*BEAT/4+rng.normal(0,.002),shk((.17,.09,.20,.10)[j]),1,.3 if j%2 else .22)
            if i in(0,5):impact(s,t,.95,1.1,.3,.9,.5);tm(t,root[i],.9)
            elif i in(2,4,7):tm(t,root[i],.62)
            if i in(3,7):[tomh(t+o*BEAT,u,pp,1.5) for o,u,pp in((.5,.3,-.3),(.75,.42,.3))]
    for i in range(8 if P!=4 else 0):
        t=b(136+i);big=i in(0,2,4,5,7) if P<3 else i in(0,5);v=(1.05 if i in(0,5) else .8) if big else .5
        if big:impact(s,t,v,1,OPT.get('air',.22),.85,.45)
        else:s.add(t,subdrop(.34),1,0,0)
        tm(t,root[i],.85 if big else .6)
        if P==1:                                                             # a gallop, told by low skins only: da-da-DUM
            for o,u in((.5,.20),(.75,.34)):tomh(t+o*BEAT,u,.3*(-1)**int(o*4),1.6)
        if P==0:
            for o,u in((.25,.34),(.5,.42),(.75,.62)):tomh(t+o*BEAT,u,.35*(-1)**int(o*4),1.45);tm(t+o*BEAT,root[i],.3+u*.35)
            cl(t+BEAT*.5,.13)
        if P==1 and i%2 and i<7:tm(t+BEAT*.75,root[i],.4)
    cym(s,90.667,'hit_fff1',.72,4,.35,-.2,.05);cym(s,b(138),'hit_f1',.34,3,.35,.3);cym(s,b(141),'hit_fff1',.72,3.5,.35,.2,.05);swell(s,95.99,.85,'cresc_2s');roll(94.7,95.95,'A2',.2,1,.055)
    impact(s,96,1.25,1.2,.9,1.1,.8);cym(s,96,'hit_fff1',.9,5,.5,.1,.05,2.5);cym(s,96,'hit_bell_mf1',.12,4,.5,-.3);tm(96,'D2',1,0,.6);roll(96.06,97.3,'D2',.7,.1,.06)
    return s
def synth():
    s=Stem()
    # a bass note's phase runs on from the last one, so pulses do not smear the pitch; when the bass is the third of the chord it stays pure
    def sub(t0,t1,k,v=.3,a=.03,r=.12,sh=None,drive=1.2,hall=0):
        if away(t0,t1):return
        d=t1-t0;m=int((d+r)*SR);t=np.arange(m)/SR;f=hz(n(k));u=t+t0;third=k[:2] in('C#','F#');h3=0 if third else .10;q=.5 if third else drive;y=np.tanh(q*(np.sin(2*np.pi*f*u)+.28*np.sin(4*np.pi*f*u)+h3*np.sin(6*np.pi*f*u)))/np.tanh(q)*min(1,.62+.12*q);e=np.minimum(1,t/a)*np.where(t>d,np.cos(np.clip((t-d)/r,0,1)*np.pi/2)**2,1)
        if sh:e=e*np.interp(t,[x for x,_ in sh],[y_ for _,y_ in sh])
        s.add(t0,y*e*v,1,0,hall)
    P=lambda t0,t1,k,v,cut=900,a=1.2,r=1.2,sh=None,c2=None,hall=.35:None if away(t0,t1) else s.add(t0,pad(k,t1-t0,v,cut,a,r,sh,cut2=c2),1,0,hall)
    # act one: weight and weather
    sub(0,5.4,'D1',.2,1.4,.5,[(0,.3),(3.4,1),(3.7,.6),(5.4,.4)]);P(1,5.6,'D3 A3',.10,480,2.2,.8);P(5.3,9.35,'D3 F3 A3 Bb3',.17,640,1.2,.25);sub(5.4,9.3,'D1',.12,.8,.2)
    sub(9.34,13.3,'G1',.26,.01,.2,[(0,1),(1,.45),(2.5,.4)]);P(11.7,13.36,'Eb3 G3 Bb3 D4 A4',.26,1500,.9,.12,[(0,.2),(1.6,1.3)]);P(13.4,18.5,'D3 F3 A3 E4',.17,620,1.8,.6);sub(13.6,18.5,'A1',.12,1.5,.4);sub(18.45,19.97,'A0',.4,.02,.05,[(0,1),(1.5,1.1)])
    s.add(18.72,riser(1.26,.5,260,6500,2.2,'A3'),1,0,.25)
    for t,d in((20,2),(22,2),(24,2)):sub(t,t+d,'D1',.3,.01,.05,[(0,1.2),(.5,.6),(2,.7)])
    for i in range(24):sub(20+i*BEAT/2*.75 if 0 else 20+i*BEAT/2,20+i*BEAT/2+.16,'D2',.13,.004,.05,None,2.2) if i<18 else None
    WR=OPT.get('wire',0)
    if WR and not away(20,26.6):
        F=('D2 D2 A2 D2 F2 D2 A2 D2 E2 D2 A2 D2','D2 D2 Bb2 D2 F2 D2 Bb2 D2 F2 D2 Bb2 D2','D2 D2 A2 D2 G2 D2 A2 D2 E2 D2 C#3 D2','D2 D2 A2 D2 F2 D2 A2 D2 E2 D2')
        for j in range(46):
            sec,i=j//12,j%12;k=n(F[sec].split()[i]);t=20+j*BEAT/4;u=j/40;v=WR*(1.15 if i%4==0 else .85+.08*(i%2))*(1 if j<38 else max(0,1-(j-37)/9));fc=260*2**(2.6*min(u,1))*(1 if j<38 else .6)
            s.add(t,wire(k,.13,v,fc),1,.12*(-1)**j,.12,.10);s.add(t,wire(k+12,.11,v*.42*min(1,.4+u),fc*1.5),1,-.45*(-1)**j,.3,.1)
            if j%3==2:s.add(t+BEAT/4*.0,wire(k+24,.09,v*.16*min(1,u+.2),fc*2),1,.7*(-1)**(j//3),.5,.1)
    P(20,26.4,'D3 A3 D4',.16,700,.4,.4,[(0,.6),(6,1.4)],1300);m=int(2.2*SR);t=np.arange(m)/SR;f=110*2**(-1.75*np.clip(t/1.7,0,1)**1.4);y=np.tanh(1.8*sum(np.sin(2*np.pi*np.cumsum(f*h)/SR)/h for h in range(1,9)));s.add(26.4,lp(y.astype('float32')*np.interp(t,[0,.05,1.5,2.2],[0,1,.7,0]).astype('float32'),620)*.2,1,0,.3)
    sub(26,28.63,'D1',.3,.01,.02,[(0,1),(1,.55),(2.6,.4)])
    for i,k in enumerate(('D1','Eb1','E1','F1')):sub(29.333+i*BEAT,29.333+i*BEAT+.32,k,.5,.003,.12,[(0,1),(.32,.55)])
    sub(32.8,36,'D1',.13,.8,.3);P(32.9,36.05,'D3 A3',.08,360,1,.4);sub(36,37.45,'Bb0',.34,.02,.2,[(0,1.2),(1.4,.5)]);sub(37.5,39.95,'A0',.3,.1,.04,[(0,.4),(2.4,1.3)]);s.add(37.9,riser(2.07,.62,220,8500,2.4,'A3',5),1,0,.25)
    for t0,t1,k in((40,41.45,'D1'),(41.46,42.19,'F1'),(42.2,43.4,'G1')):sub(t0,t1,k,.4,.005,.08,[(0,1.2),(.3,.8),(1.3,.6)])
    P(40,43.4,'D4 A4 D5',.16,2200,.05,.3);P(43.6,48.1,'D3 G3 A3',.13,560,1.5,.5);P(48.02,50.2,'D3 F#3 A3 D4 F#4',.30,1500,.3,.9,[(0,.6),(.5,1.2),(1.3,.5),(2.1,.1)],700,.6);sub(48.04,49.6,'D1',.2,.2,.6,[(0,1),(1.5,.3)]);s.add(49.35,riser(1.312,.6,300,11000,2.6,'A3',7),1,0,.3)
    # act two: bass, pad, agents
    B=[(76,80,'D2'),(80,84,'C#2'),(84,88,'B1'),(88,91.95,'G1'),(92,95,'F#1'),(95,98,'G1'),(98,100,'E1'),(100,101.95,'A1'),(110,112,'D2'),(112,114.5,'C#2'),(114.5,117,'B1'),(117,120,'G1'),(120,122.5,'F#1'),(122.5,125,'E1'),(125,127.93,'A1')]
    for b0,b1,k in B:
        for i in range(int(round((b1-b0)*2))):
            t=b(b0+i/2);v=(.25 if b0<84 else .3)*(1 if i%2==0 else .82);sub(t+(.02 if i%2==0 else 0),t+BEAT/2*.86,k,v,.012,.05,[(0,.55 if i%2==0 else .9),(.1,1),(.3,.85)],1.8)
    for b0,b1,k,v,c in((76,80.1,'D3 A3 D4 F#4 A4',.30,1900),(80,84.1,'C#3 A3 C#4 E4 A4',.27,1700),(84,88.1,'B2 F#3 B3 D4 A4',.26,1500),(88,92.0,'G2 D3 B3 D4 F#4 A4',.32,2300),(92,95.1,'F#3 A3 D4',.2,1300),(95,98.1,'G3 B3 D4',.2,1300),(98,100.1,'E3 G3 B3 D4',.2,1100),(100,101.96,'E3 G3 A3 D4',.24,1600),(110,112.1,'D3 A3 D4 F#4',.24,1500),(112,114.6,'C#3 A3 C#4 E4',.24,1500),(114.5,117.1,'B2 F#3 B3 D4',.24,1500),(117,120.1,'G2 D3 B3 D4 F#4',.28,2100),(120,122.6,'F#3 A3 D4 F#4',.26,1900),(122.5,125.1,'E3 G3 B3 D4 F#4',.30,2200),(125,127.95,'A2 E3 A3 D4 E4',.28,2300)):P(b(b0),b(b1),k,v,c,.08 if b0 in(76,88,117,122.5) else .25,.12 if b0 in(100,125) else .3,None,c*(1.7 if b0 in(100,125) else .9))
    r=np.random.default_rng(12);CH={76:'D A F# E',80:'C# A E B',84:'B D F# A',88:'G B D F# A',92:'F# A D E',95:'G B D A',98:'E G B D',110:'D F# A E',112:'C# E A B',114.5:'B D F# A',117:'G B D F# A',120:'F# A D E',122.5:'E G B F#',125:'A D E B'};keys_=sorted(CH)
    def agents(b0,b1,v,dens=1,lo=5,hi=6,step=.25,sh=None):
        x=b0;j=0
        while x<b1-1e-6:
            c=CH[max(k for k in keys_ if k<=x+1e-6)].split();u=(x-b0)/(b1-b0)
            if r.random()<dens and not away(b(x),b(x)):o=int(r.integers(lo,hi+1));k=n(c[(j*2+j//3)%len(c)]+str(o));s.add(b(x)+r.normal(0,.003),pluck(k,v*(sh(u) if sh else 1)*r.uniform(.7,1.1),.22,.9),1,r.uniform(-.8,.8),.35,.1)
            x+=step;j+=1
    agents(80,84,.22,.6);agents(84,87,.30,.85);agents(92,98,.26,.8);agents(98,101.9,.26,.9,5,6,.25,lambda u:.6+.7*u);agents(110,117,.28,.8);agents(117,125,.32,.95);agents(125,127.9,.34,1,5,6,.25,lambda u:.8+.5*u)
    # the light wave: one agent, then everyone
    T=58.03;Q=[]
    for i in range(230):u=i/230;Q.append(T+1.55*u**.62)
    for i in range(110):Q.append(59.58+1.55*(i/110)**1.15)
    for i,t in enumerate(Q):
        if away(t,t):continue
        c='F# A B D'.split() if t<b(88) else 'G B D F# A'.split();o=int(np.clip(4+2.6*(t-T)/1.2+r.normal(0,.5),4,7));k=n(c[int(r.integers(len(c)))]+str(o));w=min(1,(t-T)/.9);s.add(t,pluck(k,.40*(.12+.16*w)*(1 if t<59.58 else 1-.6*(t-59.58)/1.55),.2+.1*r.random(),.8),1,float(np.clip(r.normal(0,.2+.6*w),-1,1)),.6)
    x=riser(1.25,.32,300,9000,1.5,None,21);s.add(58.03,x,1,0,.5)
    # the gate, the night, the morning
    sub(68,72,'Bb0',.42,.004,.3,[(0,1.25),(.8,.5),(2.6,.35),(4,.3)]);P(68.05,70.8,'Bb2 F3 A3',.15,420,.6,.5);P(70.1,72.05,'C3 G3 C4 E4 G4',.3,2600,1.2,.12,[(0,.2),(1.9,1.35)],4200);P(72,73.4,'D3 A3 D4 F#4 A4 D5',.36,2600,.04,.4,[(0,1.2),(.35,1),(.8,.45),(1.4,.3)],900);sub(72,73.3,'D1',.3,.02,.2,[(0,1.1),(.8,.5)])
    s.add(71.0,riser(1.0,.35,500,9000,2.0,None,31),1,0,.4);s.add(84.5,riser(.82,.4,400,9000,2.2,None,33),1,0,.2)
    # act three
    sub(85.6,89.3,'D1',.13,.8,.4);P(85.4,87.7,'D3 A3 E4',.13,520,.9,.4);P(87.53,88.8,'D3 A3 D4 F#4',.24,1300,.2,.4,[(0,.6),(.35,1.2),(1.2,.8)]);P(b(133),b(134.05),'G2 D3 B3 F#4',.22,1100,.25,.2);P(b(134),b(135.96),'A2 E3 A3 D4',.34,2600,.3,.05,[(0,.4),(1.28,1.5)],5000);sub(b(134),b(135.95),'A1',.3,.1,.04,[(0,.5),(1.28,1.3)]);s.add(89.35,riser(1.305,.75,300,12000,2.3,'A3',41),1,0,.3)
    for b0,b1,k,p in((136,138,'D2','D3 A3 D4 F#4 A4'),(138,140,'A1','A2 E3 A3 C#4 E4'),(140,141,'B1','B2 F#3 B3 D4'),(141,143,'G1','G2 D3 B3 D4 G4'),(143,144,'A1','A2 E3 A3 D4 E4')):
        for i in range(int((b1-b0)*4)):t=b(b0+i/4);sub(t+(.012 if i%4==0 else 0),t+BEAT/4*.8,k,.42 if i%4==0 else .3,.005,.03,None,2.4)
        P(b(b0),b(b1),p,.42,3400,.03,.08)
    agents(136,144,.30,1,5,7,.25)
    sub(96,99.4,'D1',.5,.003,.8,[(0,1.2),(.8,.7),(2.4,.2),(3.4,.05)]);P(96,98.4,'D3 A3 D4 F#4 A4 D5',.5,3600,.01,1.4,[(0,1.2),(.7,.8),(2,.3)],900,.5);P(97.6,100.7,'D3 A3 E4',.09,520,1,.6)
    return s
if __name__=='__main__':
    for k in sys.argv[1:]:
        t=time.time();x=globals()[k]();x.save(k);print(f'{k}: {time.time()-t:.0f}s peak dry {abs(x.dry).max():.2f} rms {20*np.log10(np.sqrt((x.dry**2).mean())):.1f} dB')
