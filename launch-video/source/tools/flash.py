"""Photosensitivity: WCAG 2.3.1 / ITU-R BT.1702. Counts pairs of opposing luminance swings (>=10% of full, darker state below 0.80) over at least a quarter of the picture in any one second. More than 3 fails."""
import subprocess,sys,numpy as np,os
FF=os.path.dirname(os.path.abspath(__file__))+'/../../tools/node_modules/ffmpeg-static/ffmpeg';W,H=64,36;FPS=float(sys.argv[1]);V=sys.argv[2:]
F=np.concatenate([np.frombuffer(subprocess.run([FF,'-v','error','-i',v,'-vf',f'scale={W}:{H}:flags=area','-pix_fmt','gray','-f','rawvideo','-'],capture_output=True).stdout,'uint8').reshape(-1,H*W) for v in V]).astype('float32')/255
Y=np.where(F<=.04045,F/12.92,((F+.055)/1.055)**2.4);T=len(Y);ev=np.zeros((T,W*H),'int8');lo=Y[0].copy();hi=Y[0].copy();d=np.zeros(W*H,'int8')
for i in range(1,T):
    y=Y[i];hi=np.maximum(hi,y);lo=np.minimum(lo,y);up=(y-lo>=.10)&(lo<.80)&(d!=1);dn=(hi-y>=.10)&(y<.80)&(d!=-1);ev[i][up]=1;ev[i][dn]=-1;d[up]=1;d[dn]=-1;hi=np.where(dn|(d==-1),np.where(dn,y,hi),hi);lo=np.where(up,y,lo);lo=np.where(d==-1,np.minimum(lo,y),lo);hi=np.where(d==1,np.maximum(hi,y),hi);hi=np.where(dn,y,hi)
# strict reading: how many times did each point flash in a second, and what do the worst quarter of all points reach
n=int(FPS);c=np.cumsum(np.vstack([np.zeros((1,W*H)),abs(ev)]),0);w=np.array([np.sort((c[min(T,i+n)]-c[i])//2)[::-1][W*H//4] for i in range(max(1,T-n//2))])
print('most flashes in any one second, over a quarter of the picture:',int(w.max()),'at %.1f s'%(np.flatnonzero(w==w.max())[0]/FPS),'| limit 3 |','PASS' if w.max()<=3 else 'FAIL')
