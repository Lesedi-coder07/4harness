"""Turns the raw CC0 recordings into a tuned bank: 48 kHz, trimmed to the attack, with measured pitch (not the one in the filename)."""
import sys,re,os,glob,json,numpy as np,soundfile as sf
from scipy.signal import resample_poly
from concurrent.futures import ProcessPoolExecutor
ROOT=os.path.dirname(os.path.abspath(__file__)); RAW=os.path.join(ROOT,'../../samples/raw'); OUT=os.path.join(ROOT,'../../samples/bank'); SR=48000
V,C=RAW+'/VSCO-2-CE',RAW+'/VCSL'
FAM={'vln':(V+'/Strings/Violin Section/susVib',10),'vla':(V+'/Strings/Viola Section/susvib',10),'vcl':(V+'/Strings/Cello Section/susvib',10),'cb':(V+'/Strings/Solo Contrabass/SusVib',10),
 'vlnT':(V+'/Strings/Violin Section/Trem',9),'vlaT':(V+'/Strings/Viola Section/trem',9),'vclT':(V+'/Strings/Cello Section/trem',9),'vlnS':(V+'/Strings/Violin Section/Spic',1.6),'vlaS':(V+'/Strings/Viola Section/spic',1.8),'vclS':(V+'/Strings/Cello Section/spic',2.2),
 'hn':(V+'/Brass/F Horn/sus',9),'tbn':(V+'/Brass/Tenor Trombone/sus',9),'tba':(V+'/Brass/Tuba/sus',8),'pno':(C+'/Chordophones/Zithers/Grand Piano, Steinway B/Sus',11),
 'vib':(C+'/Idiophones/Struck Idiophones/Vibraphone/Bowed',10),'wine':(C+'/Idiophones/Friction Idiophones/Wine Glasses/Sustains/Slow',12),'glk':(C+'/Idiophones/Struck Idiophones/Glockenspiel',6),'bell':(C+'/Idiophones/Struck Idiophones/Tubular Bells 1',12),'timp':(C+'/Membranophones/Struck Membranophones/Timpani 2/Hit',6)}
PC={'C':0,'C#':1,'D':2,'D#':3,'E':4,'F':5,'F#':6,'G':7,'G#':8,'A':9,'A#':10,'B':11}
def pitch(x,pc,lo,hi):
    """Fundamental near any octave of pitch class pc: harmonic product over a long spectrum, then a fine reading in cents."""
    n=1<<17; a=int(.35*SR); s=x[a:a+n//2]; s=s if len(s)>9000 else x[:n//2]; S=np.abs(np.fft.rfft(s*np.hanning(len(s)),n)); df=SR/n
    def amp(f): i=int(round(f/df)); w=max(2,int(f*.006/df)); return S[max(0,i-w):i+w+1].max() if i+w<len(S) else 0
    best=(-1,0)
    for m in range(lo,hi+1):
        if pc is not None and m%12!=pc: continue
        for c in range(-70,71,5):
            f=440*2**((m+c/100-69)/12); h=[amp(f*k) for k in range(1,9)]; between=[amp(f*(k+.5)) for k in range(0,5)]
            sc=sum(np.sqrt(v) for v in h)+1.4*np.sqrt(h[0])-1.1*sum(np.sqrt(v) for v in between)
            if sc>best[0]: best=(sc,m+c/100)
    # refine on the strongest partials
    m=best[1]; f0=440*2**((m-69)/12); num=den=0
    for k in range(1,7):
        f=f0*k; i0=int(f*.985/df); i1=int(f*1.015/df)+2
        if i1>=len(S)-2: break
        i=i0+S[i0:i1].argmax(); a_,b_,c_=np.log(S[i-1:i+2]+1e-12); p=.5*(a_-c_)/(a_-2*b_+c_+1e-12); fr=(i+p)*df/k; w=S[i]; num+=w*fr; den+=w
    f=num/den; return 69+12*np.log2(f/440)
RANGE={'vln':(54,90),'vla':(47,84),'vcl':(35,76),'cb':(23,55),'vlnT':(54,90),'vlaT':(47,84),'vclT':(35,76),'vlnS':(54,90),'vlaS':(47,84),'vclS':(35,76),'hn':(33,77),'tbn':(33,72),'tba':(26,62),'pno':(22,98),'vib':(52,90),'wine':(62,90),'glk':(76,110),'bell':(52,86),'timp':(36,62)}
def one(a):
    fam,p,maxs=a; b=os.path.basename(p); x,sr=sf.read(p,dtype='float32',always_2d=True); x=x[:,:2] if x.shape[1]>1 else np.repeat(x,2,1)
    x=x[:int(sr*(maxs+1.2))]; x=resample_poly(x,160,147,axis=0).astype('float32') if sr==44100 else (x if sr==48000 else resample_poly(x,SR,sr,axis=0).astype('float32'))
    m=np.abs(x).max(1); pk=m.max(); e=np.convolve(m,np.ones(240)/240,'same'); on=np.argmax(e>(.06 if fam in('vln','vla','vcl','cb','vlnT','vlaT','vclT','hn','tbn','tba','vib','wine') else .02)*e.max()); on=max(0,on-int(.004*SR)); x=x[on:on+int(maxs*SR)].copy(); f=int(.002*SR); x[:f]*=np.linspace(0,1,f)[:,None]; g=min(int(.25*SR),len(x)//4); x[-g:]*=(np.cos(np.linspace(0,np.pi,g))*.5+.5)[:,None]
    x-=x.mean(0); k=re.search(r'_([A-G]#?)(-?\d)',b); pc=PC[k.group(1)] if k else None; mono=x.mean(1); lo,hi=RANGE[fam]
    if fam=='timp':
        n=1<<16; s=mono[int(.08*SR):int(1.4*SR)]; S=np.abs(np.fft.rfft(s*np.hanning(len(s)),n)); fr=np.arange(len(S))*SR/n; w=(fr>62)&(fr<240); f0=fr[w][S[w].argmax()]; midi=69+12*np.log2(f0/440)
    else: midi=pitch(mono,pc,lo,hi)
    v=re.search(r'_v(\d)',b); v=int(v.group(1)) if v else (int(re.search(r'vl(\d)',b).group(1)) if 'vl' in b else 1); r=mono[int(.1*SR):int(1.6*SR)]; rms=float(np.sqrt((r**2).mean())); q=np.clip(x/pk,-1,1)
    np.save(f'{OUT}/{fam}/{b[:-4]}.npy',(q*32767).astype('int16')); return fam,dict(f=b[:-4],midi=round(float(midi),3),v=v,pk=float(pk),rms=rms/float(pk),n=len(x))
if __name__=='__main__':
    jobs=[]
    for f,(d,s) in FAM.items():
        os.makedirs(f'{OUT}/{f}',exist_ok=True); jobs+=[(f,p,s) for p in sorted(glob.glob(d+'/**/*.wav',recursive=True))]
    with ProcessPoolExecutor(6) as ex: R=list(ex.map(one,jobs,chunksize=4))
    B={}
    for f,d in R: B.setdefault(f,[]).append(d)
    json.dump(B,open(OUT+'/bank.json','w'))
    for f,l in B.items():
        dev=[abs(d['midi']-round(d['midi']))*100 for d in l]; print(f"{f:5} {len(l):3} notes {min(d['midi'] for d in l):5.1f}..{max(d['midi'] for d in l):5.1f}  detune median {np.median(dev):4.0f} max {max(dev):3.0f} cents")
