from exp import *
a,z=int(90.655*SR),int(96.9*SR);W=lambda n_,x:sf.write(f'{OUT}/x_{n_}.wav',x[a:z] if len(x)>z else x,SR,subtype='PCM_16')
def lab(X): l=lufs(X);x=X*db(-10-l);x,_=comp(x,-9,1.8,.02,.2);x=bq(bq(hp(x,24,2),'ls',85,1.5),'hs',9000,1.);return limiter(x,-1.)[0]
M={k:B[k]*auto(BAL[k])[:,None] if BAL.get(k) else B[k] for k in LV};mus=sum(M[k] for k in LV if k!='sfx')
W('1_labchain',lab((mus+B['sfx']*db(-3.5))[a:z]));A,_=ride(mus,SEG);m2=mus*A[:,None];W('2_ride_then_lab',lab((m2+B['sfx']*db(-3.5)*1.)[a:z]));W('3_ride_fxauto',lab((m2+B['sfx']*auto(FX)[:,None])[a:z]))
print('ride gain in run dB',20*np.log10(A[int(90.7*SR)]),20*np.log10(A[int(93*SR)]),20*np.log10(A[int(95.5*SR)]))
for nm,off in(('5_sfx-6',-6),('6_sfx-12',-12)):W(nm,lab((m2+B['sfx']*auto(FX)[:,None]*db(off))[a:z]))
