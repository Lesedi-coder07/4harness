import {T,W,H,gl,hdr,PLUS,OVER} from './core.js';
export const bin=async(u,C=Float32Array)=>new C(await(await fetch(u)).arrayBuffer());
/** 64^3 tileable curl noise: xyz = divergence-free flow, w = scalar. */
export const CURL={value:null};
export async function loadNoise(){const d=await bin('/assets/curl64.bin',Uint16Array),t=new T.Data3DTexture(d,64,64,64);Object.assign(t,{format:T.RGBAFormat,type:T.HalfFloatType,minFilter:T.LinearFilter,magFilter:T.LinearFilter,wrapS:T.RepeatWrapping,wrapT:T.RepeatWrapping,wrapR:T.RepeatWrapping,unpackAlignment:8,needsUpdate:true});CURL.value=t}
export function cam(fov=30,near=.1,far=400){const c=new T.PerspectiveCamera(fov,W/H,near,far);c.shot=(p,l,roll=0,f)=>{c.up.set(Math.sin(roll),Math.cos(roll),0);c.position.set(...p);c.lookAt(...l);if(f&&f!==c.fov){c.fov=f;c.updateProjectionMatrix()}c.updateMatrixWorld();return c};return c}
/** handheld drift, a few slow sines */
export const drift=(t,a=1,s=0)=>[a*(Math.sin(t*.73+s)+.5*Math.sin(t*1.31+s*2.1)),a*(Math.sin(t*.61+s*1.7+1.3)+.5*Math.sin(t*1.13+s)),a*Math.sin(t*.47+s*.7)];
// Every luminous thing is a camera-facing ribbon: shaders supply `vec3 path(float s)`, s in 0..1 along the thread.
export const RIBBON=`
uniform vec2 view;uniform float width;varying float vs,vside,vfade;
vec4 ribbon(vec3 a,vec3 b,float side,float w){vec4 A=projectionMatrix*viewMatrix*vec4(a,1.),B=projectionMatrix*viewMatrix*vec4(b,1.);
 vec2 d=(B.xy/B.w-A.xy/A.w)*view;float L=length(d);d=L>1e-5?d/L:vec2(1.,0.);vec2 n=vec2(-d.y,d.x);
 float px=w;float k=clamp(px/1.1,0.,1.);px=max(px,1.1);vfade=A.w>.12?k:0.;A.xy+=n*side*px/view*A.w;return A;}`;
export function strip(seg){const p=[],ix=[];for(let j=0;j<=seg;j++){p.push(j/seg,-1,0,j/seg,1,0)}for(let j=0;j<seg;j++){const a=j*2;ix.push(a,a+1,a+2,a+1,a+3,a+2)}const g=new T.InstancedBufferGeometry();g.setAttribute('position',new T.BufferAttribute(new Float32Array(p),3));g.setIndex(ix);return g}
export const VIEW={value:new T.Vector2(W/2,H/2)};
export function mesh(geo,vert,frag,u,opt=PLUS){const m=new T.Mesh(geo,new T.ShaderMaterial({vertexShader:vert,fragmentShader:frag,uniforms:u,side:T.DoubleSide,...opt}));m.frustumCulled=false;const s=new T.Scene();s.add(m);m.sc=s;m.u=u;m.draw=(c,target=hdr)=>{gl.setRenderTarget(target);gl.render(s,c)};return m}
export {T,W,H,gl,hdr,PLUS,OVER};
