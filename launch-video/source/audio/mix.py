"""Voice, space, ducking and master. python mix.py [--novoice]  ->  out/mix.wav (and out/voice.wav, out/bed.wav for measurement)"""
import sys,time,json;from lib import *;import soundfile as sf
from scipy.ndimage import minimum_filter1d,maximum_filter1d,uniform_filter1d
from scipy.signal import lfilter
from concurrent.futures import ThreadPoolExecutor
OUT=ROOT+'/out';os.makedirs(OUT,exist_ok=True);L_=N+TAIL
# ---- measuring: ITU-R BS.1770 loudness
KW=(np.array([[1.53512485958697,-2.69169618940638,1.19839281085285,1.0,-1.69065929318241,0.73248077421585],[1.0,-2.0,1.0,1.0,-1.99004745483398,0.99007225036621]]))
def kw(x): return sosfilt(KW,x,axis=0)
def blocks(x,win=.4,hop=.1): p=(kw(x)**2).sum(1);c=np.concatenate([[0],np.cumsum(p)]);w,h=int(win*SR),int(hop*SR);i=np.arange(0,len(p)-w+1,h);return (c[i+w]-c[i])/w,i/SR
def lufs(x):
    m,_=blocks(x);l=-.691+10*np.log10(m+1e-12);a=m[l>-70]
    if not len(a):return -99.
    r=-.691+10*np.log10(a.mean())-10;return float(-.691+10*np.log10(m[(l>-70)&(l>r)].mean()))
def tp(x): return max(float(abs(resample_poly(x[i:i+SR*8],4,1,axis=0)).max()) for i in range(0,len(x),SR*8-2000))
# ---- filters
def bq(x,kind,f,g=0,q=.8):
    A=10**(g/40);w=2*np.pi*f/SR;c,s=np.cos(w),np.sin(w);al=s/(2*q)
    if kind=='pk':b_=[1+al*A,-2*c,1-al*A];a=[1+al/A,-2*c,1-al/A]
    elif kind=='ls':r=2*np.sqrt(A)*al;b_=[A*((A+1)-(A-1)*c+r),2*A*((A-1)-(A+1)*c),A*((A+1)-(A-1)*c-r)];a=[(A+1)+(A-1)*c+r,-2*((A-1)+(A+1)*c),(A+1)+(A-1)*c-r]
    else:r=2*np.sqrt(A)*al;b_=[A*((A+1)+(A-1)*c+r),-2*A*((A-1)+(A+1)*c),A*((A+1)+(A-1)*c-r)];a=[(A+1)-(A-1)*c+r,2*((A-1)-(A+1)*c),(A+1)-(A-1)*c-r]
    return lfilter(np.array(b_)/a[0],np.array(a)/a[0],x,axis=0).astype('float32')
def follow(p,att,rel):
    """Smoothed level: fast up, slow down (computed at 1 kHz)."""
    k=SR//1000;q=maximum_filter1d(p,k)[::k];o=np.zeros(len(q));a,r=np.exp(-1/(att*1000)),np.exp(-1/(rel*1000));y=0.
    for i,v in enumerate(q):c=a if v>y else r;y=c*y+(1-c)*v;o[i]=y
    return np.interp(np.arange(len(p)),np.arange(len(q))*k,o)
def comp(x,thr,ratio,att=.008,rel=.12,knee=6):
    e=20*np.log10(follow(abs(x).max(1) if x.ndim>1 else abs(x),att,rel)+1e-6);o=e-thr;g=np.where(o<-knee/2,0,np.where(o>knee/2,o,(o+knee/2)**2/(2*knee)))*(1/ratio-1);G=10**(g/20);return x*(G[:,None] if x.ndim>1 else G).astype('float32'),g
def limiter(x,ceil=-1.,look=.004,rel=.09):
    c=db(ceil);up=np.concatenate([abs(resample_poly(x[i:i+SR*4+64],4,1,axis=0)).max(1)[:SR*4*4].reshape(-1,4).max(1) if len(x)-i>=SR*4+64 else (lambda z:np.pad(z,(0,(-len(z))%4)).reshape(-1,4).max(1)[:len(x)-i])(abs(resample_poly(x[i:],4,1,axis=0)).max(1)) for i in range(0,len(x),SR*4)])[:len(x)]
    w=int(look*SR)|1;g=np.minimum(1,c/np.maximum(up,1e-9));g=minimum_filter1d(g,2*w+1);d=-20*np.log10(g);k=16;q=maximum_filter1d(d,k)[::k];y=0.;a=np.exp(-k/SR/rel);o=np.zeros(len(q))
    for i,v in enumerate(q):y=max(v,a*y);o[i]=y
    d=np.interp(np.arange(len(x)),np.arange(len(q))*k,o);g=uniform_filter1d(uniform_filter1d(10**(-d/20),w),w);y=x*g[:,None].astype('float32');m=tp(y);return y*min(1,c/m),20*np.log10(g.min())
# ---- where every scene should sit, in LUFS. The voice is at about -16.5.
SEG=[(0,3.35,-29),(3.35,4.15,-28),(4.15,5.3,-25),(5.3,7.3,-28),(7.3,8.3,-28.5),(8.3,9.31,-26),(9.31,9.92,-12.5),(9.92,10.6,-24.5),(10.6,11.05,-16),(11.05,11.72,-26),(11.72,12.5,-25),(12.5,13.34,-19),(13.34,16.6,-28.5),(16.6,18.42,-27.5),(18.42,19.99,-18),(19.99,21.99,-22.5),(21.99,23.99,-22),(23.99,25.98,-21.5),(25.98,27,-23.5),(27,28.7,-29),(28.7,32.66,-13),(32.66,35.98,-31),(35.98,37.5,-24.5),(37.5,38.7,-24.5),(38.7,39.98,-15.5),(39.98,40.2,-12.5),(40.2,43.42,-20),(43.42,46.6,-29),(46.6,48.0,-30),(48.0,49.35,-21),(49.35,50.655,-18.5),(50.655,51.95,-13),(51.95,53.05,-22),(53.05,55.95,-16),(55.95,58.6,-23.5),(58.6,61.32,-13.5),(61.32,64.0,-23.5),(64.0,65.35,-18.5),(65.35,67.0,-25),(67.0,67.82,-22.5),(67.82,67.97,-15),(67.97,69.0,-13),(69.0,70.5,-31),(70.5,71.98,-18.5),(71.98,73.33,-14.5),(73.33,75.65,-23.5),(75.65,76.6,-18),(76.6,79.05,-24.5),(79.05,79.98,-17),(79.98,80.9,-22.5),(80.9,81.8,-17),(81.8,83.1,-23.5),(83.1,83.5,-17.5),(83.5,84.6,-25),(84.6,85.4,-14.5),(85.4,86.85,-31),(86.85,88.1,-28),(88.1,88.6,-26),(88.6,89.6,-28),(89.6,90.36,-24),(90.36,90.65,-14),(90.65,95.98,-10.3),(95.98,97.35,-9.8),(97.35,98.27,-26),(98.27,103.4,-23.5)]
def ride(x,seg,ramp=.14,lo=-30,hi=16):
    """Fader moves that put each segment of x on its target; what happens inside a segment is left alone."""
    k=kw(x);c=np.concatenate([[0],np.cumsum((k**2).sum(1),dtype='float64')]);g=np.zeros(L_,'float64');t=np.arange(L_)/SR;G=[]
    for a,z,T in seg:i,j=int(a*SR),min(L_,int(z*SR));l=-.691+10*np.log10((c[j]-c[i])/(j-i)+1e-12);G.append(float(np.clip(T-l,lo,hi)))
    g+=G[0]
    for (a,_,T),g0,g1 in zip(seg[1:],G,G[1:]):
        w=.02 if g1>g0 and T>-19 else ramp*(2.6 if g1<g0-6 else 1);u=np.clip((t-a+(w if T>-19 and g1>g0 else w*.35))/w,0,1);g+=(g1-g0)*(u*u*(3-2*u))
    return (10**(g/20)).astype('float32'),G
def auto(points):
    """Gain automation in dB from [(t,dB)...]"""
    t=np.arange(L_)/SR;return (10**(np.interp(t,[a for a,_ in points],[g for _,g in points])/20)).astype('float32')
FX=[(0,-9.5),(3.3,-9.5),(3.42,-11),(4.1,-12),(4.3,-8),(5,-9),(5.3,-11),(7.3,-11),(7.36,-9),(8.3,-10),(9.0,-6),(9.3,-1.5),(9.8,-2.5),(10.0,-7),(10.55,-5),(11.2,-7),(11.6,-8),(12.5,-7),(13.3,-6),(13.6,0),(18.4,0),(19.9,-1),(20,-3),(26,-3),(26.4,-8.5),(28.3,-8.5),(28.6,-6),(29.4,0),(37.4,-2),(39.9,-3),(40,-7.5),(43.4,-7.5),(43.6,-1),(47.9,-2),(50.6,-2),(50.8,0),(61.2,-2),(61.4,-3),(63.3,-5.5),(64.4,-5.5),(65,-1),(67.9,-1),(67.98,-5),(68.5,-8),(69,-12),(70.3,-10),(70.45,-5),(72.2,-2),(73.3,-4),(75.2,-4),(76,-2),(78,-2),(81.5,-11),(83.2,-11),(83.4,-5.5),(85.3,-5),(86,-3),(86.8,-5),(88.5,-5),(89,-3),(89.6,-3.5),(90.6,-4),(90.655,-9.5),(95.9,-9.5),(96.3,0),(98,8),(104,8)]
# ---- the voice
def voice():
    x,r=sf.read(ROOT+'/../../vo/takes/full_21.wav',dtype='float32');x=x if x.ndim==1 else x.mean(1);x=resample_poly(x,2,1).astype('float32');y=np.zeros(L_,'float32');P=VO if isinstance(VO,list) else list(VO.values())
    for p in P:
        a,z=p['src'];i0=int(max(0,a-.045)*SR);i1=min(len(x),int((z+.16)*SR));s=x[i0:i1].copy();f=int(.02*SR);g=int(.12*SR);s[:f]*=np.linspace(0,1,f);s[-g:]*=np.cos(np.linspace(0,np.pi/2,g))**2
        s-=0;l=lufs(np.stack([s,s],1)) if len(s)>.45*SR else lufs(np.stack([np.pad(s,(0,int(.45*SR)))]*2,1));s*=db(np.clip(-21-l,-9,9)*.75);i=int((p['t']-(a-i0/SR))*SR);y[i:i+len(s)]+=s
    y=hp(y,70,3);y=bq(y,'pk',118,-1.4,.9);y=bq(y,'pk',300,-2.2,.9);y=bq(y,'pk',3300,1.6,.8);y=bq(y,'hs',7800,-1.2)
    e=bp(y,5000,10500);d=follow(abs(e),.001,.05);thr=.014;red=np.minimum(1,(thr/np.maximum(d,1e-6))**.55);y=y-e*(1-red).astype('float32')      # de-ess
    y,g1=comp(y,-26,2.6,.004,.11);y,g2=comp(y,-14,2.,.02,.25);a=hp(np.tanh(hp(y,4200)*6)/6,8500)*.22;y=y+a                                    # density, then a little air above the model's 12 kHz
    y*=db(-17.0-lufs(np.stack([y,y],1)));lift=auto([(0,0),(39.9,0),(40.1,2.2),(43.3,2.2),(43.6,0),(51.8,0),(51.9,1.6),(53,1.6),(53.2,0),(104,0)]);y=y*lift;print(f'voice: comp max {g1.min():.1f}/{g2.min():.1f} dB, de-ess min {20*np.log10(red.min()):.1f} dB');return y
LV=dict(strings=(0.,.70),brass=(-1.5,.70),keys=(0.,.62),perc=(-.5,.42),synth=(3.0,.50),sfx=(0,.55))    # dry dB, hall return
# balance between the players, scene by scene, in dB: [(t,dB)...] per stem
_r=lambda d:[(0,0),(90.6,0),(90.655,d),(96,d),(96.6,0),(104,0)]
BAL=dict(strings=_r(2.5),brass=[],keys=[],perc=_r(-3),synth=_r(4))
def buses(names=tuple(LV)):
    HALL=ir();ROOM=ir((.7,.6,.5,.4,.28),.006,23,.8,.9)
    def bus(k):
        z=np.load(f'{ROOT}/stems/{k}.npz');g,h=LV[k];hall=hp(z['hall'],110);return k,((z['dry']+convolve(hall,HALL)*h+convolve(z['room'],ROOM)*.22)*db(g)).astype('float32')
    with ThreadPoolExecutor(3) as ex:B=dict(ex.map(bus,names))
    B['strings']=bq(bq(bq(B['strings'],'pk',520,-2.4,.7),'pk',1100,-1.4,.9),'hs',4800,4.5);B['brass']=bq(bq(B['brass'],'pk',420,-2.4,.8),'hs',3500,3.5);B['synth']=bq(B['synth'],'pk',260,-1.5,.8);B['keys']=bq(bq(B['keys'],'pk',300,-1.5,.8),'hs',5000,2);B['perc']=bq(B['perc'],'hs',5000,2.5);return B
def master(B,v,nov=False,bal=None,seg=None,fxa=None,quiet=False,cd=1.8):
    """Everything after the players: faders, ducking, breaths, space for the voice, loudness."""
    ROOM=ir((.7,.6,.5,.4,.28),.006,23,.8,.9);PLATE=ir((1.7,1.6,1.5,1.2,.8),.018,31,1.,2.0);say=(lambda *a:None) if quiet else print;bal=bal or BAL;t=np.arange(L_)/SR
    e=follow(abs(v),.012,.28);du=np.clip((20*np.log10(e+1e-6)+36)/14,0,1);du=uniform_filter1d(np.maximum(du,np.roll(du,-int(.09*SR))),int(.08*SR))        # 0..1 while the voice speaks
    mus=sum(B[k]*auto(bal[k])[:,None] if bal.get(k) else B[k] for k in('strings','brass','keys','perc','synth'));A,G=ride(mus,seg or SEG);mus=mus*A[:,None];mus,g=comp(mus,-9,cd,.02,.2);say(f'music glue max {g.min():.1f} dB; fader range {min(G):.0f}..{max(G):.0f}')
    fx=B['sfx']*auto(fxa or FX)[:,None]
    if not nov:
        d=du[:,None].astype('float32');mid=bp(mus,600,5000);mus=mus*(1-.24*d)-mid*(.30*d);fx=fx*(1-.42*d)                                    # the fader rides already; this only opens a window where words live
    bed=mus+fx
    # breaths: the instant before a blow is empty, so that it lands
    gate=np.ones(L_,'float32')
    for a_,z_,lo in ((9.262,9.326,.12),(28.655,29.322,0),(39.905,39.992,.08),(50.572,50.658,.05),(67.950,67.985,.02),(90.535,90.655,.04),(95.905,95.988,.06)):
        u=np.clip((t-a_)/.012,0,1)*np.clip((z_-t)/.004,0,1);gate*=(1-(1-lo)*u).astype('float32')
    bed*=gate[:,None];V=np.stack([v,v],1);vv=V+convolve(V*1.,ROOM)*.06+convolve(hp(V,220),PLATE)*.085;vv*=np.interp(t,[0,28.645,28.665,29.31,29.33,104],[1,1,0,0,1,1]).astype('float32')[:,None]
    x=bed+(0 if nov else vv);x=hp(x,24,2);x=bq(bq(x,'ls',85,1.5),'hs',9000,1.0);x,g=comp(x,-8,1.5,.03,.25);g0=-14.0-lufs(x[:N]);x*=db(g0);fade=np.interp(t[:N],[0,.01,100.55,DUR-.02,DUR],[0,1,1,0.0,0]).astype('float32');x=x[:N]*fade[:,None]**1.5
    y,gr=limiter(x,-1.);say(f'pre-limit gain {g0:.1f} dB, limiter max {gr:.1f} dB, integrated {lufs(y):.1f} LUFS, true peak {20*np.log10(tp(y)):.2f} dBTP');return y,(vv[:N]*db(g0)).astype('float32'),(bed[:N]*db(g0)).astype('float32')
if __name__=='__main__':
    t0=time.time();nov='--novoice' in sys.argv;B=buses();y,vv,bed=master(B,voice(),nov);nm='mix_music' if nov else 'mix';sf.write(f'{OUT}/{nm}.wav',y,SR,subtype='PCM_24')
    if not nov:sf.write(OUT+'/voice.wav',vv,SR,subtype='FLOAT');sf.write(OUT+'/bed.wav',bed,SR,subtype='FLOAT')
    print(f'{time.time()-t0:.0f}s')
