"""Try mix variants on one passage, without the voice, and write each to out/x_<name>.wav for scoring."""
import sys;from mix import *;import mix
B=buses();v0=np.zeros(L_,'float32')+1e-9
def run(name,a,z,bal=None,seg=None,fx=None,cd=1.8):
    y,_,_=master(B,v0,True,{**BAL,**(bal or {})},seg,fx,True,cd);sf.write(f'{OUT}/x_{name}.wav',y[int(a*SR):int(z*SR)],SR,subtype='PCM_16')
def seg(**k): return [(a,z,k.get(f'{a:g}'.replace('.','_'),T)) for a,z,T in SEG]
def segt(f): return [(a,z,f(a,T)) for a,z,T in SEG]
R=lambda d:[(90.6,0),(90.66,d),(97,d),(97.5,0)]
fxr=lambda d:[(t,g+(d if 90.65<t<96 else 0)) for t,g in FX]
if __name__=='__main__':
    W=(90.66,96.9);q=lambda T:segt(lambda a,t:T if a==90.65 else t)
    for T in(-8.8,-10.3,-11.5):run(f'run{T}',*W,None,q(T))
    run('run-10.3_nocomp',*W,None,q(-10.3),None,1.0)
    y,vv,bed=master(B,voice(),False,BAL,None,None,False);sf.write(f'{OUT}/mix.wav',y,SR,subtype='PCM_24');sf.write(OUT+'/voice.wav',vv,SR,subtype='FLOAT');sf.write(OUT+'/bed.wav',bed,SR,subtype='FLOAT')
