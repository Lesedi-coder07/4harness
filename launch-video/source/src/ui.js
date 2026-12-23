import {T,W,H,SCALE,gl,hdr,OVER,PLUS} from './core.js';import {hudCam} from './text.js';import {COL,clamp,lerp,ease,smooth} from './util.js';
const quad=()=>{const g=new T.InstancedBufferGeometry();g.setAttribute('position',new T.BufferAttribute(new Float32Array([-1,-1,0,1,-1,0,1,1,0,-1,1,0]),3));g.setIndex([0,1,2,0,2,3]);return g};
/** Perspective camera in which one unit at z=0 is one virtual pixel. */
const uc=new T.PerspectiveCamera(24,W/H,10,40000);
export function uiCam({x=0,y=0,zoom=1,rx=0,ry=0,rz=0,az=0,fov=24}={}){if(uc.fov!==fov){uc.fov=fov;uc.updateProjectionMatrix()}const D=H/2/Math.tan(fov*Math.PI/360)/zoom;const e=new T.Quaternion().setFromEuler(new T.Euler(rx,ry,rz,'YXZ'));if(az)e.premultiply(new T.Quaternion().setFromAxisAngle(new T.Vector3(0,0,1),az));const v=new T.Vector3(0,0,D).applyQuaternion(e);uc.position.set(x+v.x,y+v.y,v.z);uc.quaternion.copy(e);uc.updateMatrixWorld();return uc}
/** Batched rounded rectangles: fills, borders, shadows, dots, carets, chips. add() between begin and draw. */
export class Boxes{
  constructor(max=4000,opt=OVER){this.max=max;this.f=new Float32Array(max*16);this.ib=new T.InstancedInterleavedBuffer(this.f,16,1);this.ib.setUsage(T.DynamicDrawUsage);const g=this.g=quad();[['c',4,0],['s',4,4],['col',4,8],['e',4,12]].forEach(([k,n,o])=>g.setAttribute(k,new T.InterleavedBufferAttribute(this.ib,n,o)));
    const m=new T.Mesh(g,new T.ShaderMaterial({...opt,vertexShader:`attribute vec4 c,s,col,e;varying vec2 p;varying vec4 vs,vc,ve;void main(){float pad=1.5+e.x*1.6;vec2 h=s.xy+pad;p=position.xy*h;float a=e.w,ca=cos(a),sa=sin(a);vec2 q=vec2(p.x*ca-p.y*sa,p.x*sa+p.y*ca);vs=s;vc=col;ve=e;gl_Position=projectionMatrix*modelViewMatrix*vec4(c.xy+q,c.z,1.);}`,
      fragmentShader:`varying vec2 p;varying vec4 vs,vc,ve;void main(){vec2 q=abs(p)-vs.xy+vs.z;float d=length(max(q,0.))+min(max(q.x,q.y),0.)-vs.z;float w=max(fwidth(d),.0001)*.75;float soft=ve.x;float a=soft>0.?pow(smoothstep(soft,-soft,d),1.5):smoothstep(w,-w,d);if(ve.y>0.)a*=smoothstep(-w,w,d+ve.y);a*=vc.a;gl_FragColor=vec4(vc.rgb*a*(1.+ve.z),${opt===OVER?'a':'1.'});}`}));m.frustumCulled=false;this.sc=new T.Scene();this.sc.add(m);this.n=0}
  /** x,y centre; w,h full size; o: r radius, col, a alpha, soft shadow blur, line border width, glow, rot, z */
  add(x,y,w,h,o={}){if(this.n>=this.max)return this;const c=o.col||COL.black,i=this.n++*16,f=this.f;f[i]=x;f[i+1]=y;f[i+2]=o.z||0;f[i+3]=0;f[i+4]=w/2;f[i+5]=h/2;f[i+6]=Math.min(o.r??0,w/2,h/2);f[i+7]=0;f[i+8]=c[0];f[i+9]=c[1];f[i+10]=c[2];f[i+11]=o.a??1;f[i+12]=o.soft||0;f[i+13]=o.line||0;f[i+14]=o.glow||0;f[i+15]=o.rot||0;return this}
  draw(cam=hudCam){if(!this.n)return this;this.g.instanceCount=this.n;this.ib.clearUpdateRanges();this.ib.addUpdateRange(0,this.n*16);this.ib.needsUpdate=true;gl.setRenderTarget(hdr);gl.render(this.sc,cam);
    // buffers are uploaded per render; a second batch in the same frame needs its own object
    this.n=0;return this}
}
const pool=[];let pi=0;/** A fresh Boxes per call within a frame. */
export const boxes=()=>{if(pi>=pool.length)pool.push(new Boxes(2600));return pool[pi++]};export const newFrame=()=>{pi=0};
/** Textured rectangle cut from a screenshot, with rounded corners. */
const PV=`uniform vec4 rect,uvr;uniform float z;varying vec2 vu,p;void main(){vec2 q=position.xy*.5+.5;p=position.xy*rect.zw*.5;vu=mix(uvr.xy,uvr.xy+uvr.zw,q);gl_Position=projectionMatrix*modelViewMatrix*vec4(rect.xy+position.xy*rect.zw*.5,z,1.);}`;
const PF=`uniform sampler2D map;uniform vec4 rect,clip;uniform float radius,alpha,dim,premul,sat;uniform vec3 tint;varying vec2 vu,p;void main(){vec2 q=abs(p)-rect.zw*.5+radius;float d=length(max(q,0.))+min(max(q.x,q.y),0.)-radius;float w=max(fwidth(d),.0001)*.75;float a=radius>0.?smoothstep(w,-w,d):1.;
 vec4 t=texture2D(map,vu);vec3 c=t.rgb/max(t.a,.0001);c=mix(c/12.92,pow((c+.055)/1.055,vec3(2.4)),step(.04045,c));vec2 wp=rect.xy+p;if(wp.x<clip.x||wp.x>clip.z||wp.y<clip.y||wp.y>clip.w)discard;a*=t.a*alpha;c=mix(vec3(dot(c,vec3(.2126,.7152,.0722))),c,sat);gl_FragColor=vec4(c*tint*dim*a,a);}`;
const pg=quad();const pm=new T.ShaderMaterial({...OVER,vertexShader:PV,fragmentShader:PF,uniforms:{map:{value:null},rect:{value:new T.Vector4},uvr:{value:new T.Vector4(0,0,1,1)},clip:{value:new T.Vector4},radius:{value:0},alpha:{value:1},dim:{value:1},premul:{value:0},sat:{value:1},z:{value:0},tint:{value:new T.Vector3(1,1,1)}}});
const pmesh=new T.Mesh(pg,pm);pmesh.frustumCulled=false;pg.instanceCount=1;const psc=new T.Scene();psc.add(pmesh);
export function plate(tex,x,y,w,h,o={},cam=hudCam){const u=pm.uniforms;u.map.value=tex;u.rect.value.set(x,y,w,h);u.uvr.value.set(...(o.uv||[0,0,1,1]));u.clip.value.set(...(o.clip||[-1e6,-1e6,1e6,1e6]));u.radius.value=o.r||0;u.alpha.value=o.a??1;u.dim.value=o.dim??1;u.sat.value=o.sat??1;u.z.value=o.z||0;u.tint.value.set(...(o.tint||[1,1,1]));if(u.alpha.value<=0)return;gl.setRenderTarget(hdr);gl.render(psc,cam)}
export async function image(url,{mip=true}={}){const b=await createImageBitmap(await(await fetch(url)).blob(),{premultiplyAlpha:'premultiply',colorSpaceConversion:'none',imageOrientation:'flipY'});const t=new T.Texture(b);t.premultiplyAlpha=false;t.flipY=false;t.colorSpace=T.NoColorSpace;t.generateMipmaps=mip;t.minFilter=mip?T.LinearMipmapLinearFilter:T.LinearFilter;t.magFilter=T.LinearFilter;t.anisotropy=8;t.needsUpdate=true;return t}
export const json=async u=>(await fetch(u)).json();
// pointer
const cur=(()=>{const c=document.createElement('canvas');c.width=128;c.height=180;const x=c.getContext('2d');x.scale(4,4);x.translate(4,3);x.beginPath();x.moveTo(0,0);x.lineTo(0,27);x.lineTo(6.2,21);x.lineTo(10.4,31);x.lineTo(15.2,29);x.lineTo(11,19.2);x.lineTo(19.6,19.2);x.closePath();x.lineJoin='round';x.shadowColor='rgba(0,0,0,.35)';x.shadowBlur=10;x.shadowOffsetY=5;x.fillStyle='#fff';x.strokeStyle='#fff';x.lineWidth=4;x.stroke();x.shadowColor='transparent';x.fillStyle='#000';x.fill();const t=new T.CanvasTexture(c);t.colorSpace=T.NoColorSpace;t.generateMipmaps=true;t.minFilter=T.LinearMipmapLinearFilter;t.premultiplyAlpha=true;return t})();
export function cursor(x,y,s=1,press=0,cam=hudCam,a=1){const k=s*(1-.12*press);plate(cur,x+12*k,y-19.5*k,32*k,45*k,{a},cam)}
/** A captured GUI window: fixed shell, scrolling log, text revealed word by word as it streams. CSS px are scaled by k. */
export class Win{
  static async load(name){const w=new Win;[w.shell,w.shell2,w.log,w.m]=await Promise.all([image(`/assets/ui/${name}_shell.png`),image(`/assets/ui/${name}_shell2.png`),image(`/assets/ui/${name}_log.png`),json(`/assets/ui/${name}.json`)]);w.w=1000;w.h=640;return w}
  /** o: k scale, x,y centre, steps = how many conversation steps are visible (fractional: words of the last one), scroll css px, wait = amber state */
  draw(cam,o){const{k=1,x=0,y=0,steps=99,scroll=0,wait=0,shadow=1,r=18,a=1,frame=1}=o,m=this.m,W0=this.w*k,H0=this.h*k,X=x-W0/2,Y=y+H0/2,px=(cx)=>X+cx*k,py=cy=>Y-cy*k;this.px=px;this.py=py;
    if(shadow){const b=boxes();b.add(x,y-H0*.055,W0*.96,H0*.96,{r:r*k,soft:90*k*shadow,a:.17*a});b.add(x,y-10*k,W0,H0,{r:r*k,soft:22*k,a:.10*a});b.add(x,y,W0+2*k,H0+2*k,{r:(r+1)*k,col:[.72,.74,.70],a:a});b.draw(cam)}
    plate(this.shell,x,y,W0,H0,{r:r*k,a},cam);if(wait)plate(this.shell2,x,y,W0,H0,{r:r*k,a:a*wait},cam);
    const L=m.log,top=65,bot=o.bottom??516,clip=[px(273),py(bot),px(1000),py(top+1)];const ly=L[1]-scroll;
    plate(this.log,px(L[0]+L[2]/2),py(ly+L[3]/2),L[2]*k,L[3]*k,{clip,a},cam);
    // cover what has not been said yet
    const b=boxes(),n=Math.floor(steps),fr=steps-n,cov=(x0,y0,w,h)=>{const t=Math.max(y0,top+1),u=Math.min(y0+h,bot);if(u>t)b.add(px(x0+w/2),py((t+u)/2),w*k,(u-t)*k,{col:[1,1,1],a})};
    m.steps.forEach((s,i)=>{const y0=s.r[1]-scroll,h=s.r[3];if(i<n)return;if(i>n||fr<=0){cov(273,y0-.5,726,h+80);return}
      const wn=s.words.length,rev=fr*(wn+.001);if(o.pop&&s.kind.includes('gate'))return;s.words.forEach((q,j)=>{if(j>=rev)cov(q[1]-3,q[2]-scroll-1,q[3]+7,q[4]+2)})});b.draw(cam);return this}
  /** centre of a named rect in scene px */
  at(name,scroll=0){const r=this.m[name];return[this.px(r[0]+r[2]/2),this.py(r[1]-scroll+r[3]/2),r[2],r[3]]}
}

/** Darkens the lower third so type stays readable over bright water. */
import {pass} from './core.js';
const scr=pass('varying vec2 v;uniform float k,h;void main(){float a=k*smoothstep(h,h*.18,v.y);gl_FragColor=vec4(0.,0.,0.,a);}',{k:{value:.7},h:{value:.38}},OVER);
export function scrim(k=.7,h=.38){if(k<=0)return;scr.u.k.value=k;scr.u.h.value=h;scr.draw(hdr)}
