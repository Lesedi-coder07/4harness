"""Spectrogram strips with section and event marks, to look at what cannot be heard here."""
import sys;from lib import *;import soundfile as sf;from PIL import Image,ImageDraw,ImageFont
f=sys.argv[1];rows=int(sys.argv[2]) if len(sys.argv)>2 else 4;a0=float(sys.argv[3]) if len(sys.argv)>3 else 0;z0=float(sys.argv[4]) if len(sys.argv)>4 else DUR;out=sys.argv[5] if len(sys.argv)>5 else 'out/spec.png'
x,_=sf.read(f,dtype='float32');x=x.mean(1) if x.ndim>1 else x;W=1900;H=250;w=(z0-a0)/rows;im=Image.new('RGB',(W,rows*(H+46)),(12,12,14));d=ImageDraw.Draw(im);F=4096;win=np.hanning(F).astype('float32');fr=np.geomspace(28,16000,H)[::-1]
for r in range(rows):
    ts=a0+r*w+np.arange(W)*w/W;S_=np.zeros((H,W),'float32');P=np.pad(x,(F,F))
    for i,t in enumerate(ts):c=int(t*SR)+F;s=P[c-F//2:c+F//2];s=np.pad(s,(0,F-len(s)));S_[:,i]=np.interp(fr,np.arange(F//2+1)*SR/F,abs(np.fft.rfft(s*win)))
    D=20*np.log10(S_+1e-5)+3*np.log2(fr/1000)[:,None]*.9;u=np.clip((D+20)/62,0,1);im.paste(Image.fromarray(np.stack([np.clip(u*1.5-.35,0,1)*255,np.clip(u*1.35,0,1)**1.2*255,np.clip(.15+u*.5-.55*np.clip(u*2-1,0,1),0,1)*255],2).astype('uint8')),(0,r*(H+46)))
    y=r*(H+46)+H;e=np.array([abs(x[int(t*SR):int((t+w/W)*SR)+1]).max() if t<DUR else 0 for t in ts])
    for i in range(W):h=int(e[i]*30);d.line((i,y+16-h//2,i,y+16+h//2),fill=(215,255,95))
    for k,b0 in SEC.items():
        t=b0*BEAT
        if ts[0]<=t<ts[-1]:X=(t-ts[0])/w*W;d.line((X,r*(H+46),X,y),fill=(255,255,255));d.text((X+3,y+32),k,fill=(255,255,255))
    for t in np.arange(np.ceil(ts[0]),ts[-1]):X=(t-ts[0])/w*W;d.line((X,y,X,y+4),fill=(120,120,120));d.text((X-5,y+2),str(int(t)),fill=(120,120,120)) if int(t)%2==0 else None
im.save(out)
