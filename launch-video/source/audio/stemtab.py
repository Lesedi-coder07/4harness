import sys;from lib import *;from mix import kw;from concurrent.futures import ThreadPoolExecutor
SG=[('horse',0,3.4),('rein',3.4,5.33),('river',5.33,9.3),('strike',9.33,10),('bolt',10,11.6),('wire',11.7,13.3),('mind',13.4,18.4),('enter',18.45,20),('inside',20,26),('dark',26,28.6),('Qs',29.33,32.6),('choice',32.7,36),('blind',36,37.5),('behind',37.5,40),('three',40,43.4),('strokes',43.6,48),('4th',48.04,49.3),('rise',49.4,50.66),('reveal',50.67,56),('fleet',56,58.6),('wave',58.6,61.3),('secrets',61.33,65.3),('gate',65.33,67.9),('hit',68,69),('night',69,70.7),('dawn',70.7,72),('morning',72,73.3),('proof',73.33,76.3),('verify',76.33,80),('model',80,81.6),('walls',81.67,83.3),('rules',83.33,85.3),('orb',85.33,86.9),('lock',86.9,88.6),('now',88.67,89.6),('release',89.6,90.66),('run',90.67,96),('end',96,97.4),('reins',97.4,98.3),('motif',98.3,101.3)]
def f(k):
    z=np.load(f'{ROOT}/stems/{k}.npz');x=kw(z['dry']+.35*z['hall']);c=np.concatenate([[0],np.cumsum((x**2).sum(1))]);w=int(.4*SR);o=[]
    for _,a,b_ in SG:
        i,j=int(a*SR),int(b_*SR);m=-.691+10*np.log10((c[j]-c[i])/(j-i)+1e-12);h=np.arange(i,max(i+1,j-w),int(.1*SR));o.append((m,-.691+10*np.log10(((c[np.minimum(h+w,len(c)-1)]-c[h])/w).max()+1e-12)))
    return o
if __name__=='__main__':
    K=['strings','brass','keys','perc','synth','sfx']
    with ThreadPoolExecutor(3) as ex:Rz=list(ex.map(f,K))
    print('avg / max.4s'.ljust(9),''.join(k.rjust(14) for k in K))
    for i,(n_,a,b_) in enumerate(SG):print(n_.ljust(9),''.join(f'{Rz[j][i][0]:7.1f}{Rz[j][i][1]:7.1f}' for j in range(6)))
