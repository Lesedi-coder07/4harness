"""Tileable divergence-free noise volume (64^3, xyz = curl field, w = scalar) used by every thread in the film."""
import numpy as np
N=64; rng=np.random.default_rng(7); k=np.fft.fftfreq(N,1/N); K=np.stack(np.meshgrid(k,k,k,indexing='ij')); r=np.sqrt((K**2).sum(0)); r[0,0,0]=1
amp=np.exp(-((r-3.2)/1.6)**2)+.35*np.exp(-((r-7)/3)**2)          # two octaves
F=lambda:np.fft.fftn(rng.normal(size=(N,)*3))*amp
A=np.stack([F(),F(),F()]); C=1j*np.stack([K[1]*A[2]-K[2]*A[1],K[2]*A[0]-K[0]*A[2],K[0]*A[1]-K[1]*A[0]])
c=np.fft.ifftn(C,axes=(1,2,3)).real; c/=c.std(); s=np.fft.ifftn(F()).real; s/=s.std()
out=np.concatenate([c,s[None]]).transpose(3,2,1,0)                # x fastest
np.clip(out/4*.5+.5,0,1).__mul__(65535).astype(np.uint16)         # range note: decoded as (x*2-1)*4
out.astype(np.float16).tofile('assets/curl64.bin'); print(out.shape,out.std((0,1,2)),abs(out).max())
