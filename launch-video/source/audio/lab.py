"""Arrangement tests on one passage. python lab.py name '{"json":"options"}' ... renders the stems that change, mixes, writes out/x_<name>.wav"""
import sys,os,json,subprocess
from concurrent.futures import ThreadPoolExecutor
PY=sys.executable;HERE=os.path.dirname(os.path.abspath(__file__));C='''
import sys,os,json;sys.path.insert(0,%r);from lib import *;import lib
A,Z=float(os.environ.get('LA','88')),float(os.environ.get('LZ','99'));Stem.w0,Stem.w1=A,Z+2;import score,beat,sfx,mix;from mix import *
S_=dict(strings=score.strings,brass=score.brass,keys=score.keys,perc=beat.perc,synth=beat.synth,sfx=sfx.sfx);nm=sys.argv[1];o=lib.OPT;LVV={k:(g+o.get('lv',{}).get(k,0),h*o.get('hall',1)) for k,(g,h) in LV.items()}
HALL=ir();ROOM=ir((.7,.6,.5,.4,.28),.006,23,.8,.9);X=0
for k,f in S_.items():
    if k in o.get('mute',[]):continue
    z=f();g,h=LVV[k];y=(z.dry+convolve(hp(z.hall,110),HALL)*h+convolve(z.room,ROOM)*.22)*db(g)
    if k=='strings':y=bq(bq(bq(y,'pk',520,-2.4,.7),'pk',1100,-1.4,.9),'hs',4800,4.5)
    if k=='brass':y=bq(bq(y,'pk',420,-2.4,.8),'hs',3500,3.5)
    if k=='synth':y=bq(y,'pk',260,-1.5,.8)
    if k=='keys':y=bq(bq(y,'pk',300,-1.5,.8),'hs',5000,2)
    if k=='perc':y=bq(y,'hs',5000,2.5)
    if k=='sfx':y=y*db(-3.5)
    X=X+y
a,z=int((float(os.environ.get('SA','90.655'))-A)*SR),int((float(os.environ.get('SZ','96.9'))-A)*SR);x=X[a:z];l=lufs(x);x=x*db(o.get('lufs',-10)-l);x,_=comp(x,-9,1.8,.02,.2);x=bq(bq(hp(x,24,2),'ls',85,1.5),'hs',9000,1.);x,_=limiter(x,-1.);sf.write(OUT+'/x_'+nm+'.wav',x,SR,subtype='PCM_16')
'''%HERE
def one(a): r=subprocess.run([PY,'-c',C,a[0]],env={**os.environ,'OPT':a[1]},capture_output=True,text=True);return a[0],r.returncode,r.stderr[-600:] if r.returncode else ''
if __name__=='__main__':
    J=list(zip(sys.argv[1::2],sys.argv[2::2]))
    with ThreadPoolExecutor(3) as ex:
        for r in ex.map(one,J):
            if r[1]:print(r)
