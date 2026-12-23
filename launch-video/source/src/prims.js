import {T,mesh,strip,RIBBON,VIEW,CURL,PLUS,OVER,gl,hdr,bin} from './lib3d.js';
import {rng,NOISE} from './util.js';
/** Straight light segments. Each has two states (a,b) and (a2,b2) so a jagged bolt can become a wire. meta = weight, birth, rand, tag */
export class Segs{
  constructor(list,opt=PLUS){const n=list.length,f=new Float32Array(n*16);list.forEach((s,i)=>{const o=i*16;f.set(s.a,o);f.set(s.b,o+3);f.set(s.a2||s.a,o+6);f.set(s.b2||s.b,o+9);f.set([s.w??1,s.birth??0,s.r??0,s.tag??0],o+12)});
    const ib=new T.InstancedInterleavedBuffer(f,16,1),g=strip(1);[['pa',3,0],['pb',3,3],['qa',3,6],['qb',3,9],['mt',4,12]].forEach(([k,s,o])=>g.setAttribute(k,new T.InterleavedBufferAttribute(ib,s,o)));g.instanceCount=n;
    this.u={view:VIEW,width:{value:2},model:{value:new T.Matrix4},morph:{value:0},born:{value:9},color:{value:new T.Vector3(1,1,1)},tip:{value:new T.Vector3(1,1,1)},alpha:{value:1},tagA:{value:new T.Vector4(1,1,1,1)},persp:{value:0},tipLen:{value:.06},fogd:{value:0}};
    this.m=mesh(g,`${RIBBON}attribute vec3 pa,pb,qa,qb;attribute vec4 mt;uniform mat4 model;uniform float morph,born,persp,tipLen,fogd;uniform vec4 tagA;varying float vb,va;
      void main(){vec3 a=(model*vec4(mix(pa,qa,morph),1.)).xyz,b=(model*vec4(mix(pb,qb,morph),1.)).xyz;vec3 A=position.x<.5?a:b,B=position.x<.5?b:a+2.*(b-a);float d=-(viewMatrix*vec4(A,1.)).z;
      vs=position.x;vside=position.y;gl_Position=ribbon(A,B,position.y,width*mt.x*mix(1.,24./max(d,.3),persp));vb=born-mt.y;float t=mt.w;va=t<.5?tagA.x:t<1.5?tagA.y:t<2.5?tagA.z:tagA.w;va*=exp(-d*fogd);if(vb<=0.)gl_Position=vec4(9.);}`,
      `varying float vs,vside,vfade,vb,va;uniform vec3 color,tip;uniform float alpha,tipLen;void main(){float e=1.-vside*vside;e*=e;float h=exp(-vb/tipLen);gl_FragColor=vec4(mix(color,tip*2.5,h)*e*vfade*va*alpha,OUTA);}`.replace('OUTA',opt===OVER?'e*vfade*va*alpha':'1.'),this.u,opt)}
  draw(c,o={}){const u=this.u;for(const k of['width','morph','born','alpha','persp','tipLen','fogd'])u[k].value=o[k]??{width:2,morph:0,born:9,alpha:1,persp:0,tipLen:.06,fogd:0}[k];u.color.value.set(...(o.color||[1,1,1]));u.tip.value.set(...(o.tip||o.color||[1,1,1]));u.tagA.value.set(...(o.tags||[1,1,1,1]));if(o.model)u.model.value.copy(o.model);else u.model.value.identity();this.m.draw(c)}
}
/** One hero line through up to 128 points: the thing that becomes rein, waterline, wire, hash chain, horizon. */
export class Beam{
  constructor(n=96){this.n=n;this.d=new Float32Array(n*4);this.tex=new T.DataTexture(this.d,n,1,T.RGBAFormat,T.FloatType);this.tex.minFilter=this.tex.magFilter=T.NearestFilter;
    this.u={view:VIEW,pts:{value:this.tex},N:{value:n},width:{value:4},from:{value:0},to:{value:1},color:{value:new T.Vector3},core:{value:new T.Vector3(1,1,1)},alpha:{value:1},pulse:{value:-1},pulseN:{value:0},pt:{value:0},hot:{value:.35},persp:{value:0},halo:{value:0}};
    const V=`${RIBBON}uniform sampler2D pts;uniform float N,from,to,persp;vec3 P(float s){float x=clamp(s,0.,1.)*(N-1.),i=min(floor(x),N-2.);return mix(texelFetch(pts,ivec2(int(i),0),0).xyz,texelFetch(pts,ivec2(int(i)+1,0),0).xyz,x-i);}
      void main(){float s=mix(from,to,position.x),e=.4/N;vec3 a=P(s),b=s>1.-e?a+a-P(s-e):P(s+e);vs=s;vside=position.y;float d=-(viewMatrix*vec4(a,1.)).z;gl_Position=ribbon(a,b,position.y,width*mix(1.,20./max(d,.15),persp));}`;
    const F=(k)=>`varying float vs,vside,vfade;uniform vec3 color,core;uniform float alpha,pulseN,pt,hot,from,to,halo;void main(){float r=abs(vside);float e=${k};float p=0.;if(pulseN>0.){float q=fract(vs*pulseN-pt);p=pow(q,14.)*3.+pow(q,3.)*.35;}
      float c=smoothstep(.55,0.,r);vec3 col=mix(color,core,c*hot)*(1.+p);gl_FragColor=vec4(col*e*vfade*alpha,OUTA);}`;
    const g=strip(n*2);g.instanceCount=1;this.add=mesh(g,V,F('exp(-r*r*5.)').replace('OUTA','1.'),this.u,PLUS);this.over=mesh(g,V,F('smoothstep(1.,.72,r)').replace('OUTA','e*vfade*alpha'),this.u,OVER)}
  /** f(s) -> [x,y,z] */
  set(f){for(let i=0;i<this.n;i++){const p=f(i/(this.n-1));this.d[i*4]=p[0];this.d[i*4+1]=p[1];this.d[i*4+2]=p[2]||0}this.tex.needsUpdate=true;return this}
  draw(c,o={}){const u=this.u;for(const[k,v]of Object.entries({width:4,from:0,to:1,alpha:1,pulseN:0,pt:0,hot:.35,persp:0}))u[k].value=o[k]??v;u.color.value.set(...(o.color||[1,1,1]));u.core.value.set(...(o.core||[1,1,1]));if(u.to.value>u.from.value+1e-5)(o.solid?this.over:this.add).draw(c)}
}
/** Many curved threads whose path is written in GLSL: `vec3 path(float s)` with random attribute r (vec4) and r2 (vec4). */
export function threads(n,seg,path,{uniforms={},width='width',bright='1.',color='color',opt=PLUS,seed=5,eps=null}={}){const R=rng(seed),d=new Float32Array(n*8);for(let i=0;i<d.length;i++)d[i]=R();const ib=new T.InstancedInterleavedBuffer(d,8,1),g=strip(seg);g.setAttribute('r',new T.InterleavedBufferAttribute(ib,4,0));g.setAttribute('r2',new T.InterleavedBufferAttribute(ib,4,4));g.instanceCount=n;
  const u={view:VIEW,width:{value:1.2},time:{value:0},nz:CURL,alpha:{value:1},color:{value:new T.Vector3(1,1,1)},...uniforms};
  const decl=Object.entries(uniforms).map(([k,v])=>`uniform ${typeof v.value==='number'?'float':v.value.isVector4?'vec4':v.value.isVector3?'vec3':v.value.isVector2?'vec2':v.value.isMatrix4?'mat4':'sampler2D'} ${k};`).join('');
  const m=mesh(g,`${RIBBON}uniform highp sampler3D nz;uniform float time;attribute vec4 r,r2;${decl}varying vec4 vr,vr2;varying vec3 vp;${path}
    void main(){float s=position.x;vec3 a=path(s),b=path(s+${eps||'.5/'+seg+'.'});vs=s;vside=position.y;vr=r;vr2=r2;vp=a;float d=-(viewMatrix*vec4(a,1.)).z;gl_Position=ribbon(a,b,position.y,${width});}`,
    `varying float vs,vside,vfade;varying vec4 vr,vr2;varying vec3 vp;uniform float alpha,time;uniform vec3 color;${decl}void main(){float e=1.-vside*vside;e*=e;float s=vs;float br=${bright};vec3 col=${color};float k=e*vfade*br*alpha;gl_FragColor=vec4(col*k,${opt===OVER?'clamp(k,0.,1.)':'1.'});}`,u,opt);m.N=n;m.setN=k=>{g.instanceCount=Math.min(n,Math.floor(k))};return m}
/** Loose glowing points with a GLSL position. */
export function motes(n,pos,{uniforms={},size='2.',bright='1.',color='color',seed=9}={}){const R=rng(seed),d=new Float32Array(n*8);for(let i=0;i<d.length;i++)d[i]=R();const b=new T.InterleavedBuffer(d,8),g=new T.BufferGeometry();g.setAttribute('position',new T.InterleavedBufferAttribute(b,3,0));g.setAttribute('r',new T.InterleavedBufferAttribute(b,4,0));g.setAttribute('r2',new T.InterleavedBufferAttribute(b,4,4));
  const u={time:{value:0},nz:CURL,alpha:{value:1},scale:{value:1},color:{value:new T.Vector3(1,1,1)},...uniforms},decl=Object.entries(uniforms).map(([k,v])=>`uniform ${typeof v.value==='number'?'float':v.value.isVector4?'vec4':v.value.isVector3?'vec3':'vec2'} ${k};`).join('');
  const m=new T.Points(g,new T.ShaderMaterial({uniforms:u,...PLUS,vertexShader:`uniform highp sampler3D nz;uniform float time,scale;attribute vec4 r,r2;${decl}varying float vb;varying vec4 vr;varying vec3 vp;${pos}
    void main(){vec3 p=pos();vp=p;vr=r;vec4 A=viewMatrix*vec4(p,1.);float d=-A.z;gl_Position=projectionMatrix*A;float s=(${size})*scale;gl_PointSize=clamp(s,1.2,40.);vb=clamp(s/1.4,0.,1.)*(${bright})*smoothstep(.4,3.2,d);if(d<.1||vb<=.001)gl_Position=vec4(9.);}`,
    fragmentShader:`varying float vb;varying vec4 vr;varying vec3 vp;uniform vec3 color;uniform float alpha,time;${decl}void main(){float r=length(gl_PointCoord-.5)*2.;gl_FragColor=vec4(${color}*vb*alpha*exp(-r*r*3.2)*step(r,1.),1.);}`}));m.frustumCulled=false;const s=new T.Scene();s.add(m);m.u=u;m.draw=(c)=>{gl.setRenderTarget(hdr);gl.render(s,c)};return m}
export {T,PLUS,OVER,gl,hdr,rng};
