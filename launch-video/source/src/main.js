import {gl,Q,W,H,SCALE,RW,RH,look,resetLook,compose,pixels,T} from './core.js';
import {fonts} from './text.js';
import {loadNoise} from './lib3d.js';
const mod=Q.get('dev')?await import(`/src/dev/${Q.get('dev')}.js`):await import('/src/film.js');
await Promise.all([fonts(),loadNoise()]);
const film=await mod.default();
const N=+(Q.get('n')||1),FPS=+(Q.get('fps')||60),SH=+(Q.get('shutter')||.5);
window.frameAt=(t,seed)=>{resetLook();const n=film.samples?Math.max(1,Math.round(N*film.samples(t))):N;compose(t,film.draw,{n,shutter:SH,fps:FPS,seed,msaa:film.msaa?.(t)??false})};
/** Renders frames and streams raw pixels to the local render server over one socket. */
window.run=async(times,id)=>{const ws=new WebSocket(`ws://${location.host}/frames/${id}`);ws.binaryType='arraybuffer';await new Promise((r,j)=>{ws.onopen=r;ws.onerror=j});let acked=0;ws.onmessage=()=>acked++;
  const t0=performance.now();let gpu=0;for(let i=0;i<times.length;i++){const a=performance.now();window.frameAt(times[i],Math.round(times[i]*FPS));const px=pixels();gpu+=performance.now()-a;while(i-acked>4)await new Promise(r=>setTimeout(r,0));ws.send(px.buffer);if(i%8===7)await new Promise(r=>setTimeout(r,0))}
  while(acked<times.length)await new Promise(r=>setTimeout(r,2));ws.close();return[(performance.now()-t0)/times.length,gpu/times.length]};
const e=gl.getContext().getExtension('WEBGL_debug_renderer_info');
window.info={gpu:e&&gl.getContext().getParameter(e.UNMASKED_RENDERER_WEBGL),RW,RH,dur:film.dur};
window.ready=true;
