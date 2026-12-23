from mix import *
B=buses();mus=sum(B[k]*auto(BAL[k])[:,None] if BAL.get(k) else B[k] for k in LV if k!='sfx');A,_=ride(mus,SEG);mus=mus*A[:,None];fx=B['sfx']*auto(FX)[:,None]
def lv(x,a,z):
    i,j=int(a*SR),int(z*SR);p=(kw(x[max(0,i-4800):j])**2).sum(1)[min(i,4800):];w=int(.4*SR);c=np.concatenate([[0],np.cumsum(p)]);h=np.arange(0,max(1,len(p)-w),2400);return -.691+10*np.log10(p.mean()+1e-12),-.691+10*np.log10(((c[np.minimum(h+w,len(c)-1)]-c[h])/w).max()+1e-12)
from stemtab import SG
print('scene       music avg/max     fx avg/max    fx-music(avg,max)')
for nm,a,z in SG:m=lv(mus,a,z);f=lv(fx,a,z);print(f'{nm:9} {m[0]:7.1f}{m[1]:7.1f}  {f[0]:7.1f}{f[1]:7.1f}   {f[0]-m[0]:6.1f}{f[1]-m[1]:6.1f}')
