"""Sampler, synths and space for the 4Harness score. Everything is seconds and MIDI notes; buffers are float32 stereo at 48 kHz."""
import os,json,numpy as np
from scipy.signal import butter,sosfilt,sosfiltfilt,fftconvolve,resample_poly
from scipy.ndimage import map_coordinates
SR=48000;BEAT=2/3;DUR=152*BEAT;N=int(round(DUR*SR));TAIL=2*SR
ROOT=os.path.dirname(os.path.abspath(__file__));BANK=os.path.join(ROOT,'../../samples/bank');_B=json.load(open(BANK+'/bank.json'))
hz=lambda m:440*2**((np.asarray(m,float)-69)/12)
NOTE={'C':0,'D':2,'E':4,'F':5,'G':7,'A':9,'B':11}
def n(s):
    """'F#4' -> 66"""
    p=NOTE[s[0]];s=s[1:]
    while s and s[0] in'#b': p+=1 if s[0]=='#' else -1;s=s[1:]
    return p+12*(int(s)+1)
db=lambda d:10**(d/20)
rng=np.random.default_rng(4);OPT=json.loads(os.environ.get('OPT','{}'))
def smooth(a,b,x): t=np.clip((x-a)/(b-a),0,1);return t*t*(3-2*t)
class Stem:
    """A dry bus plus sends to the hall and to the small room."""
    w0,w1=0.,(N+TAIL)/SR                                                    # a window, for trying things out on one passage
    def __init__(s): L=int((s.w1-s.w0)*SR);s.dry,s.hall,s.room=(np.zeros((L,2),'float32') for _ in range(3))
    def add(s,t,x,g=1,pan=0,hall=0,room=0,dry=1):
        x=np.asarray(x,'float32');x=np.stack([x,x],1) if x.ndim==1 else x
        i=int(round((t-s.w0)*SR));N_=len(s.dry)
        if i<0:
            if -i>=len(x):return s
            x=x[-i:];i=0
        L=min(len(x),N_-i)
        if L<=0:return s
        a=(np.clip(pan,-1,1)+1)*np.pi/4;w=np.array([np.cos(a),np.sin(a)],'float32')*1.4142*g;y=x[:L]*w
        if dry:s.dry[i:i+L]+=y*dry
        if hall:s.hall[i:i+L]+=y*hall
        if room:s.room[i:i+L]+=y*room
        return s
    def save(s,name): os.makedirs(ROOT+'/stems',exist_ok=True);np.savez(f'{ROOT}/stems/{name}.npz',dry=s.dry,hall=s.hall,room=s.room)
def away(t0,t1,tail=6): return t1+tail<Stem.w0 or t0>Stem.w1            # nothing of this falls inside the window
_c={}
def _load(f,b):
    k=(f,b)
    if k not in _c:_c[k]=np.load(f'{BANK}/{f}/{b}.npy').astype('float32')/32767
    return _c[k]
PERC={'vlnS','vlaS','vclS','pno','glk','timp','bell'}
def sample(fam,midi,dur,vel=.6,att=.01,rel=.35,shape=None,off=0,rr=0,tune=0):
    """One recorded note, retuned to pitch, levelled to a common loudness, with a soft start and release. shape=[(t,gain)...]"""
    L=_B[fam];lay=sorted({d['v'] for d in L});want=lay[min(len(lay)-1,int(vel*len(lay)))]
    c=sorted(L,key=lambda d:(round(abs(d['midi']-midi)+.9*abs(d['v']-want),1),d['f']));near=[d for d in c if abs(d['midi']-c[0]['midi'])<.6 and d['v']==c[0]['v']];d=near[rr%len(near)]
    x=_load(fam,d['f']);r=2**((midi+tune/100-d['midi'])/12);m=int((dur+rel)*SR);need=int(m*r)+int(off*SR)+4
    if need>len(x):m=max(1,int((len(x)-int(off*SR)-4)/r))
    p=np.arange(m,dtype='float64')*r+off*SR;a0=max(0,int(p[0])-8);seg=x[a0:int(p[-1])+12];same=abs(r-1)<1e-4
    y=np.stack([map_coordinates(seg[:,k],[p-a0],order=1 if same else 3,prefilter=not same,mode='constant') for k in(0,1)],1).astype('float32')
    t=np.arange(m)/SR;e=np.minimum(1,t/max(att,1e-4));e=e*e*(3-2*e) if att>.03 else e;end=m/SR-rel if need>len(x) else dur;q=np.clip((t-end)/rel,0,1);e=e*np.cos(q*np.pi/2)**2
    if shape:e=e*np.interp(t,[a for a,_ in shape],[g for _,g in shape])
    g=vel**1.6*.55 if fam in PERC else vel**1.35*.11/max(d['rms'],.02)
    return y*(e*g).astype('float32')[:,None]
def held(fam,midi,dur,vel=.6,att=.08,rel=.5,shape=None,seg=4.4,xf=1.1):
    """A sustained note of any length: re-bowed with long cross-fades when the recording runs out."""
    if dur<=seg+1.2: return sample(fam,midi,dur,vel,att,rel,shape)
    out=np.zeros((int((dur+rel)*SR)+SR,2),'float32');t=0;k=0
    while t<dur-.01:
        last=dur-t<=seg+1.2;L=dur-t if last else seg;y=sample(fam,midi,L,vel,att if k==0 else xf,rel if last else xf,off=0 if k==0 else .5+.17*(k%3),rr=k);i=int(t*SR);out[i:i+len(y)]+=y[:len(out)-i]
        if last:break
        t+=L;k+=1
    if shape:tt=np.arange(len(out))/SR;out*=np.interp(tt,[a for a,_ in shape],[g for _,g in shape]).astype('float32')[:,None]
    return out[:int((dur+rel)*SR)]
def raw(path,sr=SR):
    """An unpitched recording at 48 kHz, peak-normalised."""
    import soundfile as sf
    x,r=sf.read(os.path.join(ROOT,'../../samples/raw',path),dtype='float32',always_2d=True);x=x[:,:2] if x.shape[1]>1 else np.repeat(x,2,1)
    if r!=SR:x=resample_poly(x,160,147,axis=0).astype('float32')
    return x/abs(x).max()
CY='VCSL/Idiophones/Struck Idiophones/Suspended Cymbal 1/susCymb1_';BD='VCSL/Membranophones/Struck Membranophones/Bass Drum 2/bassdrum_';TM='VCSL/Membranophones/Struck Membranophones/Tom 1/';BN='VSCO-2-CE/Percussion/BDrumNewhit_'
def lp(x,f,o=2): return sosfilt(butter(o,min(f,SR*.49),'low',fs=SR,output='sos'),x,axis=0).astype('float32')
def hp(x,f,o=2): return sosfilt(butter(o,f,'high',fs=SR,output='sos'),x,axis=0).astype('float32')
def bp(x,a,b,o=2): return sosfilt(butter(o,[a,min(b,SR*.49)],'band',fs=SR,output='sos'),x,axis=0).astype('float32')
def tv_lp(x,fc,q=.7):
    """Low-pass whose cutoff follows fc(t) (array, Hz): block-wise state-variable filter, cross-faded."""
    x=np.atleast_2d(x.T).T.astype('float32');B=256;out=np.zeros_like(x);ic1=np.zeros(x.shape[1]);ic2=np.zeros(x.shape[1])
    # vectorised by overlap-add of FIR-free SVF is slow in numpy; use overlapped static filters instead
    H=2048;w=np.hanning(2*H+1)[:-1].astype('float32');pad=np.concatenate([np.zeros((H,x.shape[1]),'float32'),x,np.zeros((2*H,x.shape[1]),'float32')]);o=np.zeros_like(pad);fc=np.asarray(fc)
    f=np.fft.rfftfreq(4*H,1/SR)
    for i in range(0,len(x)+H,H):
        c=max(20,fc[min(i,len(fc)-1)]);s=pad[i:i+2*H]*w[:len(pad[i:i+2*H]),None];G=1/np.sqrt(1+(f/c)**8);y=np.fft.irfft(np.fft.rfft(s,4*H,axis=0)*G[:,None],4*H,axis=0)[:min(4*H,len(o)-i)];o[i:i+len(y)]+=y.astype('float32')
    return o[H:H+len(x)]
def noise(dur,ch=2,seed=None): return (np.random.default_rng(seed) if seed is not None else rng).standard_normal((int(dur*SR),ch)).astype('float32')*.25
def tone(f,dur,ph=0):
    """Sine with constant or time-varying frequency."""
    m=int(dur*SR);f=np.broadcast_to(np.asarray(f,float),(m,)) if np.ndim(f)==0 else np.asarray(f,float)[:m];return np.sin(2*np.pi*np.cumsum(f)/SR+ph).astype('float32')
def saw(f,dur,det=0,ph=0): m=int(dur*SR);p=(np.cumsum(np.broadcast_to(np.asarray(f,float),(m,)))/SR*(2**(det/1200))+ph);dt=np.max(np.asarray(f))/SR;q=p%1;y=2*q-1;a=q<dt;y[a]-=-(q[a]/dt-1)**2*-1*1;b=q>1-dt;z=(q[b]-1)/dt;y[b]-=(z*z+2*z+1);return y.astype('float32')
def env(dur,a=.005,d=None,curve=4): m=int(dur*SR);t=np.arange(m)/SR;e=np.minimum(1,t/a);return (e*np.exp(-curve*t/(d or dur))).astype('float32')
def ir(rt=(4.2,3.6,3.0,2.1,1.2),pre=.028,seed=11,width=1.,length=4.5):
    """Synthetic concert hall: five octave bands of noise, each with its own decay, plus early reflections."""
    m=int(length*SR);r=np.random.default_rng(seed);t=np.arange(m)/SR;out=np.zeros((m,2));edges=[(20,180),(180,600),(600,2000),(2000,6000),(6000,16000)];lev=[1.0,.95,.80,.52,.25]
    for (a,b),T,g in zip(edges,rt,lev): x=r.standard_normal((m,2));x=sosfilt(butter(2,[a,b],'band',fs=SR,output='sos'),x,axis=0);out+=x/np.sqrt((x**2).mean())*g*(10**(-3*t/T))[:,None]
    out*=np.minimum(1,t/.045)[:,None]**.7
    for k in range(14): i=int((.008+.075*r.random()**1.3)*SR);out[i,k%2]+=r.choice([-1,1])*9*np.exp(-i/SR*18)
    mid=out.mean(1,keepdims=True);out=mid+(out-mid)*width;out=np.concatenate([np.zeros((int(pre*SR),2)),out])[:m];return (out/np.sqrt((out**2).sum(0).mean())).astype('float32')
def convolve(x,h): return np.stack([fftconvolve(x[:,k],h[:,k])[:len(x)] for k in(0,1)],1).astype('float32')
def soft(x,d=1.): return np.tanh(x*d)/np.tanh(d) if d>0 else x
VO=json.load(open(ROOT+'/../vo.json'));SEC=json.load(open(ROOT+'/../cues.json'))['sections'];S=lambda k:SEC[k]*BEAT;b=lambda k:k*BEAT
