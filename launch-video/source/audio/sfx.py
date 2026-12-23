"""Sound effects. Every one is built here from noise, strings and drum recordings and placed on a picture event."""
import sys,time;from lib import *;from beat import ks,kick,subdrop,pluck,riser
G=np.random.default_rng(77)
def T(d): return np.arange(int(d*SR))/SR
def nm(x,p): return x*(p/max(1e-9,abs(x).max()))
def ex(t,a,d): return np.minimum(1,t/a)*np.exp(-np.maximum(0,t-a)/d)
def st(x): return np.stack([x,x],1) if x.ndim==1 else x
def modes(d,L,v=1): t=T(d);y=sum(a*np.sin(2*np.pi*f*t+G.uniform(0,6))*np.exp(-t/q) for f,a,q in L);return nm(y*np.minimum(1,t/.0006),v).astype('float32')
_B={}
def drum(k):
    if k not in _B:_B[k]=raw(k)
    return _B[k]
def pitch(x,r): i=np.arange(int((len(x)-2)/r))*r;return np.stack([np.interp(i,np.arange(len(x)),x[:,c]) for c in(0,1)],1).astype('float32')
def hoof(v=1,heavy=.5,dry=1.):
    """Earth, weight and dirt."""
    r=.72+.12*G.random()-.1*heavy;a=lp(pitch(drum(BN+f'v{5+int(G.integers(3))}_rr{1+int(G.integers(2))}_Sum.wav')[:int(.9*SR)],r),1500)*(.8+.3*heavy);m=max(len(a),int(.5*SR));o=np.zeros((m,2),'float32');o[:len(a)]+=a
    t=T(.32);d=bp(noise(.32),180,2400)*ex(t,.004,.034)[:,None]*1.1;g=bp(noise(.32),1800,6500)*(ex(t,.012,.05)*(G.random(len(t))>.86))[:,None]*1.3;i=int(.021*SR);o[i:i+len(d)]+=(d+g*dry).astype('float32')
    t=T(.45);s=np.sin(2*np.pi*np.cumsum(44+38*np.exp(-t/.03))/SR)*ex(t,.003,.10)*.75*(.6+.6*heavy);o[i:i+len(s)]+=st(s).astype('float32');return o*v*.62
def whoosh(d,pk=.5,f0=250,f1=2600,v=.5,q=1.4,pan0=0,pan1=0,k=2.,seed=None):
    """Air past the ear: a band of noise whose centre and level both rise to pk and fall away."""
    t=T(d);u=t/d;e=np.where(u<pk,(u/pk)**k,np.clip((1-u)/(1-pk),0,1)**1.6);fc=f0*(f1/f0)**e;x=noise(d,2,seed);y=tv_lp(x,fc*q);y=y-tv_lp(y,fc/q/1.6);p=(np.clip(pan0+(pan1-pan0)*u,-1,1)+1)*np.pi/4;return nm(y*e[:,None],v)*np.stack([np.cos(p),np.sin(p)],1).astype('float32')*1.2
def key(v=1,deep=0):
    """One mechanical key: stem, bottom-out, return."""
    d=.13;t=T(d);r=1+.12*G.normal();y=np.zeros(len(t))
    for o,a,f,q in((0,.55,3100*r,.0022),(.011+.004*G.random(),1,1450*r-300*deep,.0045),(.062+.02*G.random(),.28,3900*r,.0018)):i=int(o*SR);w=t[:len(t)-i];y[i:]+=a*(np.sin(2*np.pi*f*w)*.45+G.standard_normal(len(w))*.55)*np.exp(-w/q)
    y+=.55*(1+deep)*np.sin(2*np.pi*(190-60*deep)*t)*ex(np.maximum(0,t-.011),.001,.018)*(t>.011);return nm(lp(y.astype('float32'),7800),v)
def click(v=1): t=T(.06);y=np.zeros(len(t));[y.__setitem__(slice(int(o*SR),None),y[int(o*SR):]+a*(np.sin(2*np.pi*f*t[:len(t)-int(o*SR)])*.6+.4*G.standard_normal(len(t)-int(o*SR)))*np.exp(-t[:len(t)-int(o*SR)]/q)) for o,a,f,q in((0,1,2300,.0016),(.004,.7,900,.004))];return nm(lp(y.astype('float32'),9000),v)
def lock(v=1):
    """The satisfying one: a machined latch closing, felt in the chest."""
    d=1.5;t=T(d);y=np.zeros(len(t))
    for o,a in((0,.5),(.043,1)):
        i=int(o*SR);w=t[:len(t)-i];y[i:]+=a*(G.standard_normal(len(w))*.8*np.exp(-w/.0016)+sum(c*np.sin(2*np.pi*f*w)*np.exp(-w/q) for f,c,q in((2210,.30,.016),(3460,.18,.011),(1180,.26,.022),(5230,.10,.007),(640,.3,.03))))
    i=int(.043*SR);w=t[:len(t)-i];y[i:]+=1.15*np.sin(2*np.pi*np.cumsum(58+70*np.exp(-w/.014))/SR)*np.exp(-w/.13);return nm(y.astype('float32'),v)
def shutter(v=1): y=np.zeros(int(.16*SR));w=T(.05);[y.__setitem__(slice(int(o*SR),int(o*SR)+len(w)),y[int(o*SR):int(o*SR)+len(w)]+a*G.standard_normal(len(w))*np.exp(-w/q)) for o,a,q in((0,.8,.003),(.016,.35,.002),(.052,1,.0045),(.061,.4,.007))];y=bp(y.astype('float32'),700,8200)+.7*lp(y.astype('float32'),420);return nm(y,v)
def thunder(v=1,seed=1,near=1.):
    g=np.random.default_rng(seed);d=4.2;t=T(d);x=g.standard_normal((len(t),2)).astype('float32')
    e=np.zeros(len(t))
    for i in range(16):o=.0+.34*g.random()**1.6 if i else 0;a=(1 if i==0 else .75*g.random());e+=a*np.where(t>=o,np.exp(-(t-o)/(.010+.028*g.random())),0)
    crack=hp(lp(x,9500),350)*(e*near)[:,None]*.55
    xp=np.arange(0,d+.24,.12);s=np.interp(t,xp,np.clip(g.normal(.62,.32,len(xp)),.08,1.3));roll=lp(x,150,2)*(s*np.minimum(1,t/.02)*np.exp(-t/1.15))[:,None]*5.2;mid=bp(x,120,620)*(s*np.minimum(1,t/.01)*np.exp(-t/.5))[:,None]*1.25;return nm((crack+roll+mid).astype('float32'),v)
def water(d,v=.3,seed=5):
    """A running stream: hiss for the surface, thousands of small rising bubbles for the body."""
    g=np.random.default_rng(seed);t=T(d);x=g.standard_normal((len(t),2)).astype('float32');xp=np.arange(0,d+.5,.25);w=np.interp(t,xp,g.uniform(.6,1.1,len(xp)));y=bp(x,500,5200)*.16*w[:,None]+lp(x,260)*.30*w[:,None]
    for i in range(int(d*70)):
        f=g.uniform(420,2300);L=int(g.uniform(.012,.05)*SR);u=np.arange(L)/SR;o=int(g.uniform(0,len(t)-L-1));b_=np.sin(2*np.pi*(f*u+f*g.uniform(.5,3)*u*u*2))*np.exp(-u/(L/SR*.32))*g.uniform(.03,.17)*(700/f)**.35;p=g.random();y[o:o+L,0]+=b_*(1-p);y[o:o+L,1]+=b_*p
    return nm(y.astype('float32'),v)
def spark(d,v=.3,dens=90,seed=8):
    g=np.random.default_rng(seed);t=T(d);y=np.zeros((len(t),2),'float32')
    for i in range(int(d*dens)):o=int(g.uniform(0,len(t)-600));L=int(g.uniform(20,420));a=g.uniform(.2,1)**2;y[o:o+L]+=(g.standard_normal((L,2))*np.exp(-np.arange(L)/L*5)[:,None]*a*[1-.7*g.random(),1-.7*g.random()]).astype('float32')
    return nm(hp(y,1700),v)
def hum(d,f=49,v=.1): t=T(d);y=sum(a*np.sin(2*np.pi*f*h*t+h) for h,a in((1,.8),(2,1),(3,.35),(4,.5),(6,.28),(8,.16),(10,.10),(14,.05)));return nm(np.tanh(y*.8).astype('float32'),v)
def swipe(d=.13,v=.4,f0=900,f1=5200,pan0=-.4,pan1=.4): t=T(d+.03);u=np.clip(t/d,0,1);x=noise(d+.03);fc=f0*(f1/f0)**u;y=tv_lp(hp(x,500),fc);return nm(y*(np.sin(np.pi*np.clip(t/(d+.03),0,1)**.6)**1.2)[:,None],v)
def tick(v=.1,f=2600): t=T(.03);return nm((np.sin(2*np.pi*f*t)*np.exp(-t/.0028)+.35*G.standard_normal(len(t))*np.exp(-t/.0012)).astype('float32'),v)
def glass(v=.3,m=86): f=hz(m);return modes(1.6,[(f,1,.5),(f*2.32,.6,.28),(f*4.25,.35,.14),(f*6.63,.2,.07),(f*1.005,.6,.55)],v)
def sfx():
    s=Stem();A=lambda t,x,g=1,pan=0,h=.2,r=.15,d=1:s.add(t,x,g,pan,h,r,d)
    # ---- the horse, slowed so that each foot lands alone
    x=bp(noise(6.2,2,41),160,1100);t=T(6.2);A(0,x*(np.interp(t,[0,.6,3.4,4.4,5.6,6.2],[0,.5,.6,1,.3,0])*(1+.35*np.sin(2*np.pi*.75*t)))[:,None].astype('float32')*.16,1,0,.3,0)
    for m in range(0,4):
        for ph,hv,p in((.33,.35,-.14),(.51,.75,.10),(.63,.65,-.05),(.85,1,.12)):
            t=(ph+m-.30)/.75
            if t<3.6:A(t-.021,hoof(.60+.34*hv,hv),1,p,.34,.2)
    for m in range(3):A(.98+1.333*m,bp(noise(.5),500,2300)*(np.sin(np.pi*T(.5)/.5)**2)[:,None].astype('float32')*.07,1,.1,.3,.2)   # breath
    A(2.86,whoosh(.62,.92,500,3600,.16),1,0,.4);A(3.30,whoosh(.16,.9,1200,7000,.3,k=3),1,.2,.3);t=T(.09);A(3.44,nm(hp(noise(.09),2400)*ex(t,.0006,.009)[:,None],.62),1,.1,.5,.4)
    A(3.44,ks(hz(50),2.6,.42,.75,3),1,-.1,.5,.2);A(3.44,ks(hz(62),1.8,.26,.9,4),1,.15,.5,.2);A(3.62,whoosh(1.5,.62,180,3400,.52,pan0=-.5,pan1=.4),1,0,.3)
    v=ks(hz(38),3.2,.55,.55,6,.9975);t=T(len(v)/SR)[:len(v)];A(4.9,st(v)*np.stack([1+.35*np.sin(2*np.pi*5.2*t),1-.35*np.sin(2*np.pi*5.2*t)],1),1,0,.4,.1)
    # ---- the river
    w=water(4.0,.42);t=T(4.0)[:len(w)];A(5.05,w*np.interp(t,[0,.6,2.3,2.62,3.35,3.75],[0,.85,1.15,.8,.22,0]).astype('float32')[:,None],1,0,.12,.1);A(5.05,whoosh(.8,.4,150,900,.3),1,0,.3)
    A(7.30,whoosh(.12,.85,300,1500,.25,k=2.5),1,0,.2);A(7.39,modes(.7,[(96,1,.10),(183,.9,.075),(412,.5,.045),(655,.3,.03),(1090,.16,.015)],.72),1,0,.45,.35);A(7.41,nm(bp(noise(.7),350,4200)*ex(T(.7),.02,.15)[:,None],.36),1,0,.3,.2)
    for i in range(8):u=i/7;A(7.62+.125*i+.02*u*i,modes(.2,[(225-20*u,1,.035),(530,.45,.018),(1240,.2,.007)],.20*(1-.75*u)),1,(-1)**i*.25,.35,.3)
    A(8.33,whoosh(.62,.9,400,3000,.2,pan0=-.7,pan1=.7),1,0,.4);A(8.90,whoosh(.44,.97,120,1300,.4,k=2.6),1,0,.2);A(9.06,spark(.27,.34,240)*np.linspace(.1,1,int(.27*SR))[:,None].astype('float32'),1,0,.2)
    # ---- lightning
    A(9.333,thunder(1.05,1),1,0,.35,.1);A(10.62,thunder(.72,2,.8),1,.15,.4,.1);A(9.45,spark(1.7,.12,42,9)*np.linspace(1,.15,int(1.7*SR))[:,None].astype('float32'),1,0,.3);A(11.62,spark(.36,.3,170,10),1,0,.35)
    t=T(.42);A(11.62,nm((np.sin(2*np.pi*np.cumsum(180*(hz(79)/180)**np.clip(t/.34,0,1))/SR)*np.sin(np.pi*t/.42)**1.5).astype('float32'),.13),1,0,.6);h=hum(1.75,49,.13);t=T(1.75)[:len(h)];A(11.7,h*np.interp(t,[0,.3,1.1,1.63,1.65],[0,.8,1,1.3,0]).astype('float32'),1,0,.1)
    for i in range(34):t=11.98+1.25*(i/34)**.7;A(t,tick(.045+.03*G.random(),G.uniform(1600,5200)),1,G.uniform(-.9,.9),.5)
    A(12.5,whoosh(.86,.97,200,3800,.42,k=2.4),1,0,.25);A(13.35,whoosh(.42,.12,2600,5200,.15),1,0,.5)
    # ---- the mind, and what we typed into it
    A(13.8,whoosh(2.5,.72,220,1500,.15,k=1.4,seed=51),1,0,.8);A(16.55,modes(.12,[(620,1,.02),(930,.5,.014)],.14),1,0,.3,.2)
    for i in range(12):A(16.95+i*(18.12-16.95)/11-.011,key(.24+.05*G.random()),1,.12*G.normal(),.16,.35)
    A(18.439,key(.46,1),1,.05,.22,.4);A(18.5,whoosh(.85,.8,350,2600,.2),1,0,.5);A(19.12,whoosh(.88,.985,160,4600,.5,k=2.6,seed=52),1,0,.2)
    # ---- inside
    h=hum(6.6,55,.05);t=T(6.6)[:len(h)];A(19.95,h*np.interp(t,[0,.2,6.4,6.6],[0,1,1,0]).astype('float32'));x=lp(noise(6.6,2,61),700);A(19.95,x*.07*np.interp(T(6.6),[0,.2,6.4,6.6],[0,1,1,0])[:,None].astype('float32'))
    for i in range(70):A(20.1+5.9*G.random(),tick(.022+.03*G.random(),G.choice([1900,2500,3300,4100])),1,G.uniform(-.9,.9),.3)
    for t in(21.72,23.72):A(t-.05,whoosh(.42,.75,250,2800,.24,pan0=-.8,pan1=.8),1,0,.25)
    # ---- the lights go, row by row; then somebody, something, types
    for i in range(9):u=i/8;A(26.45+1.5*u**.85,nm(lp(np.concatenate([modes(.35,[(150-52*u,1,.05),(310-90*u,.5,.03),(880,.2,.008)],1),np.zeros(10,'float32')]),2600),.5*(1-.35*u)),1,(-1)**i*.35*(1-u),.55,.3)
    for i in range(30):A(27.05+1.1*i/29+.008*G.normal()-.011,key(.33+.09*G.random(),.2*(i%7==0)),1,.1*G.normal(),.03,.22)
    # ---- blind, behind
    x=lp(noise(1.6,2,62),240);A(36.0,x*.5*np.interp(T(1.6),[0,.05,1.3,1.5],[0,1,.5,0])[:,None].astype('float32'),1,0,.2)
    for i,(t,p) in enumerate(((37.55,1),(38.05,-1),(38.45,1),(38.78,-1),(39.05,1),(39.27,-1),(39.45,1),(39.60,-1),(39.73,1))):A(t-.17,whoosh(.42,.42,260,3300+250*i,.27+.035*i,pan0=-.95*p,pan1=.95*p,seed=70+i),1,0,.18)
    # ---- three times, remembered
    for i,(o,hv) in enumerate(((0,1),(.24,.5),(.44,.7),(.66,.5),(.92,1),(1.14,.5),(1.30,.7))):A(40+o-.021,hoof(.66*(.7+.4*hv),hv),1,.2*(-1)**i,.3,.2)
    w=water(.95,.5,6);A(41.40,w*np.interp(T(.95)[:len(w)],[0,.06,.72,.86],[0,1,.8,0]).astype('float32')[:,None],1,0,.2);A(42.2,thunder(.62,3,.8)[:int(1.9*SR)]*np.interp(T(1.9),[0,1.2,1.9],[1,.6,0])[:,None].astype('float32'),1,0,.3);A(42.6,thunder(.5,4,1.)[:int(1.6*SR)]*np.interp(T(1.6),[0,.9,1.6],[1,.4,0])[:,None].astype('float32'),1,.1,.3)
    for t,p0,p1 in((43.60,-.6,.5),(44.90,-.7,.7),(45.21,.2,.1)):A(t,whoosh(.34,.35,900,3800,.11,pan0=p0,pan1=p1),1,0,.6)
    A(47.66,whoosh(.40,.97,300,2200,.12,k=2.6),1,0,.4);A(47.997,lock(.62),1,0,.35,.3)
    # ---- act two
    A(50.66,nm(hp(noise(1.8,2,63),3000)*ex(T(1.8),.01,.42)[:,None],.17),1,0,.6);A(50.85,whoosh(1.2,.6,300,1800,.12,pan0=-.6,pan1=.6),1,0,.6);A(51.84,whoosh(.55,.6,900,6000,.24,pan0=-.8,pan1=.8,k=2.4),1,0,.4)
    A(52.72,modes(.22,[(587,1,.05),(1175,.4,.03),(2350,.12,.015)],.26),1,0,.4,.2)
    for i in range(8):A(52.98+.10*i,tick(.07,2100+140*i),1,-.3+.09*i,.3,.2)
    A(54.70,whoosh(.42,.55,400,2100,.14),1,0,.35);A(55.05,modes(.25,[(330,1,.045),(495,.5,.03),(990,.15,.012)],.2),1,0,.3,.3);A(55.2,whoosh(1.05,.45,180,1700,.2),1,0,.35)
    tk=lambda t0,t1,n_,v,lo=1800,hi=3600:[A(t0+(t1-t0)*(i+.5*G.random())/n_,tick(v*G.uniform(.6,1.1),G.uniform(lo,hi)),1,G.uniform(-.35,.35),.12,.15) for i in range(n_)]
    tk(55.95,57.4,22,.05);A(56.85,whoosh(.72,.5,140,620,.22),1,0,.35)
    for i in range(34):A(59.45+1.0*(i/33)**.62,tick(.055+.03*(i%5==0),2300+22*i),1,.25,.15,.15)
    A(60.46,modes(.8,[(1175,1,.16),(2350,.35,.1),(3525,.12,.05)],.13),1,.25,.5);A(60.95,whoosh(.385,.985,300,8000,.42,k=2.6),1,0,.2)
    tk(61.4,63.9,40,.045);A(63.31,swipe(.17,.42,700,4200),1,0,.15,.2);A(63.49,modes(.25,[(128,1,.05),(260,.6,.03),(610,.25,.012)],.46),1,.1,.2,.3)
    for i,t in enumerate((64.10,64.19,64.28,64.37)):A(t-.02,swipe(.085,.30,1100+150*i,5600),1,-.25+.15*i,.12,.2)
    tk(65.4,67.5,34,.05)
    # ---- it waits
    y=modes(3.6,[(116.5,1,.9),(233.6,.55,.7),(311,.35,.6),(466,.32,.42),(698,.22,.3),(1046,.14,.2),(1570,.07,.11)],.52);A(68.0,st(y),1,0,.7,.1);A(67.985,lock(.72),1,0,.35,.3)
    c=np.zeros(int(3.4*SR),'float32')
    for j in range(7):
        for z in range(3):i=int((.35+.46*j+.036*z)*SR);u=T(.024);c[i:i+len(u)]+=(np.sin(2*np.pi*4350*u)*np.sin(np.pi*u/.024)**2*(.6+.2*z)).astype('float32')
    A(68.35,nm(c,.020)*np.interp(T(3.4)[:len(c)],[0,.6,2.0,2.9],[0,1,1,0]).astype('float32'),1,-.7,.5);A(68.8,nm(np.roll(c,int(.19*SR)),.013)*np.interp(T(3.4)[:len(c)],[0,.6,1.5,2.4],[0,1,1,0]).astype('float32'),1,.75,.6)
    for i in range(46):u=i/45;t=70.45+1.3*(.5-np.arccos(np.clip(2*u-1,-1,1))/np.pi+.5) if 0 else 70.45+1.3*(np.arcsin(2*u-1)/np.pi+.5);A(t,key(.12+.10*np.sin(np.pi*u))[:int(.05*SR)],1,.15*(-1)**i,.12,.25)
    A(71.72,modes(.3,[(880,1,.03),(1760,.5,.02),(420,.6,.04)],.2),1,0,.3,.3);A(72.32,click(.62),1,.05,.12,.3);A(72.325,modes(.35,[(88,1,.07),(176,.4,.04)],.5),1,0,.1,.1);tk(72.56,73.1,9,.05)
    # ---- 1878, twelve cameras
    for i in range(12):A(73.353+.14*i-.052,shutter(.36+.02*i),1,-.62+.113*i,.22,.4);A(73.353+.14*i,modes(.14,[(294*2**(i/12*0),.8,.02),(1175,.25,.02)],.10),1,-.62+.113*i,.3)
    for i in range(26):A(75.28+i/15,tick(.055*(1-.5*i/26),900+300*(i%2)),1,.1*(-1)**i,.1,.3)
    A(76.15,whoosh(.4,.6,300,2000,.14),1,0,.3);A(78.0-.002,click(.6),1,.05,.12,.3);A(78.3,whoosh(.8,.8,220,2600,.2),1,0,.35)
    for i in range(6):t=80+.262*i;A(t-.004,modes(.16,[(1240+90*i,1,.012),(2480,.5,.007),(420,.8,.022)],.42),1,-.3+.12*i,.25,.45)
    # ---- walls of glass, and requests that stop at them
    A(81.70,whoosh(.78,.9,700,5200,.18,pan0=-.7,pan1=.7),1,0,.4);y=sum(np.sin(2*np.pi*f*T(1.7)*(1+d))*a for f,a,d in((82.4,1,0),(164.8,.7,.001),(329.6,.4,-.001),(659.3,.18,.0012)))*ex(T(1.7),.16,.42);A(82.40,nm(y.astype('float32'),.44),1,0,.6)
    for t,m,p in((82.30,88,-.5),(82.47,91,.4),(82.62,86,-.15),(82.80,93,.6),(82.98,88,.05)):A(t,glass(.15,m),1,p,.6);A(t,modes(.2,[(210,1,.03),(470,.4,.015)],.2),1,p,.2,.2)
    for i in range(18):A(83.375+.615*i/17+.006*G.normal()-.011,key(.24+.06*G.random()),1,.1*G.normal(),.05,.25)
    A(84.03,swipe(.27,.42,600,3600,-.5,.5),1,0,.15,.25);A(84.80,whoosh(.535,.985,200,5200,.46,k=2.4),1,0,.15)
    # ---- the fourth harness closes
    A(85.3,whoosh(1.3,.6,200,1400,.12,k=1.4),1,0,.8)
    for t,p in((86.90,-.7),(87.13,.7),(87.37,0)):A(t-.30,whoosh(.42,.72,260,3400,.3,pan0=p,pan1=p*.1,k=2.4),1,0,.35)
    A(87.505,lock(.72),1,0,.4,.3);A(88.7,bp(noise(.9),380,1700)*(np.sin(np.pi*np.clip(T(.9)/.9,0,1))**2)[:,None].astype('float32')*.11,1,0,.6)
    A(89.60,whoosh(1.06,.985,160,6800,.5,k=2.2,seed=81),1,0,.2);A(89.64,ks(hz(50),1.6,.3,.8,12),1,-.3,.5);A(89.72,ks(hz(57),1.6,.24,.8,13),1,.3,.5)
    # ---- run
    for m in range(-1,9):
        for ph,hv,p in((.33,.4,-.25),(.51,.8,.15),(.63,.7,-.1),(.85,1,.2)):
            t=90.667+(ph+m-.62)*BEAT
            if 90.6<t<95.98:A(t-.021,hoof(OPT.get('hoof',.40)*(.62+.42*hv),hv,OPT.get('dirt',.35)),1,p,.18,.22)
    for r_ in range(9):       # the herd joins at the sunrise
        o,rt=G.uniform(0,.66),BEAT*G.uniform(.92,1.06)
        for m in range(9):
            for ph,hv in((.33,.4),(.51,.8),(.63,.7),(.85,1)):
                t=93.6+o+(m+ph)*rt
                if t<95.9:A(t,lp(hoof(.13*(.7+.4*hv)*min(1,(t-93.6)/.8),hv,.2),1400),1,G.uniform(-.9,.9),.3,.2)
    x=bp(noise(5.4,2,83),220,1700);A(90.66,x*.13*np.interp(T(5.4),[0,.1,4.6,5.3,5.4],[0,1,1.5,1.7,0])[:,None].astype('float32'),1,0,.1)
    A(91.333,ks(hz(50),1.0,.36,.95,14),1,-.2,.3);w=water(.75,.6,16);A(91.98,w*np.interp(T(.75)[:len(w)],[0,.04,.55,.7],[0,1,.7,0]).astype('float32')[:,None],1,0,.15);A(92.667,spark(.5,.4,150,17),1,0,.3);A(92.667,thunder(.42,5,1.)[:int(.9*SR)]*np.linspace(1,0,int(.9*SR))[:,None].astype('float32')**.7,1,0,.3)
    for i in range(70):u=i/70;A(93.333+.9*u**.8,pluck(n(['D','F#','A','B'][int(G.integers(4))]+str(int(G.integers(5,8)))),.22,.16),1,G.uniform(-.9,.9),.4)
    for i in range(8):A(90.667+i*BEAT-.10,whoosh(.2,.5,500,4200,.18,pan0=-.6*(-1)**i,pan1=.6*(-1)**i),1,0,.1)
    A(95.62,whoosh(.38,.985,250,7000,.4,k=2.4),1,0,.1);A(96.40,whoosh(.75,.35,300,1500,.12,pan0=-.2,pan1=.4),1,0,.3)
    # ---- the small horse, going home
    t=98.15;st_=12/16.5;m=0
    while t<101.0:
        for ph,hv in((.0,.5),(.17,.8),(.30,.7),(.52,1)):
            q=t+ph*st_;u=(q-98.15)/3.15
            if q<101.05:A(q,modes(.10,[(820+80*hv,1,.013),(1460,.5,.008),(330,.7,.018)],.075*(.6+.4*hv)*(1 if u<.8 else max(0,(1.0-u)/.2))),1,-.85+1.7*u,.25,.4)
        t+=st_
    return s
if __name__=='__main__':
    t=time.time();x=sfx();x.save('sfx');print(f'sfx: {time.time()-t:.0f}s peak dry {abs(x.dry).max():.2f} rms {20*np.log10(np.sqrt((x.dry**2).mean())):.1f} dB')
