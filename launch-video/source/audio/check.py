import sys,json;from lib import *;from mix import lufs,kw,blocks,OUT;import soundfile as sf
m,_=sf.read(OUT+'/mix.wav',dtype='float32');v,_=sf.read(OUT+'/voice.wav',dtype='float32');bd,_=sf.read(OUT+'/bed.wav',dtype='float32')
q=lambda x,a,z:x[int(a*SR):int(z*SR)]
def rl(x): return 10*np.log10((kw(x)**2).sum(1).mean()+1e-12)-.691
ks_=list(SEC.items());ks_=sorted(ks_,key=lambda a:a[1])
if 'sec' in sys.argv or len(sys.argv)<2:
    print('section       start   mix  bed   voice | loudest .4s')
    for i,(k,b0) in enumerate(ks_):
        a=b0*BEAT;z=(ks_[i+1][1] if i+1<len(ks_) else 152)*BEAT;M,_=blocks(q(m,a,z));print(f'{k:10} {a:7.2f} {rl(q(m,a,z)):6.1f}{rl(q(bd,a,z)):6.1f}{rl(q(v,a,z)):6.1f}  | {-.691+10*np.log10(M.max()+1e-12):6.1f}')
    print('phrase clarity: voice minus bed, dB, full band (K) and 500-4000 Hz')
    vb,bb=bp(v,500,4000),bp(bd,500,4000)
    for p in VO:
        a,z=p['t'],p['end'];f=rl(q(v,a,z))-rl(q(bd,a,z));s=10*np.log10((q(vb,a,z)**2).mean()/(q(bb,a,z)**2).mean());print(f"  {a:6.2f} {p['text'][:52]:52} {f:6.1f} {s:6.1f}{'  <-- low' if s<8 else ''}")
if 'tone' in sys.argv or len(sys.argv)<2:
    E=[31,63,125,250,500,1000,2000,4000,8000,16000];print('octave bands, dB relative to 1 kHz band');P=lambda x:[10*np.log10((bp(x,f/1.414,f*1.414,3)**2).mean()+1e-14) for f in E]
    for k,a,z in(('horse',0,5),('inside',20,26),('questions',29.33,32),('three',40,43.4),('reveal',50.7,56),('fleet',56,61),('proof-rules',73.4,85),('run',90.7,96),('all bed',0,101)):r=P(q(bd,a,z));print(f'{k:12}',' '.join(f'{x-r[5]:6.1f}' for x in r))
    r=P(v);print(f"{'voice':12}",' '.join(f'{x-r[5]:6.1f}' for x in r));mono=m.mean(1);side=(m[:,0]-m[:,1])/2;print('mono/side energy dB',round(float(10*np.log10((mono**2).mean()/(side**2).mean())),1),' L-R balance dB',round(float(10*np.log10((m[:,0]**2).mean()/(m[:,1]**2).mean())),2))
