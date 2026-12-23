import * as T from 'three';
export const W=1920,H=1080;                       // virtual canvas: all layout is in these pixels
export const Q=new URLSearchParams(location.search);
export const SCALE=+(Q.get('scale')||1);
export const RW=Math.round(W*SCALE),RH=Math.round(H*SCALE);
const cv=document.getElementById('c');
export const gl=new T.WebGLRenderer({canvas:cv,antialias:false,alpha:false,preserveDrawingBuffer:true,powerPreference:'high-performance'});
gl.setPixelRatio(1);gl.setSize(RW,RH,false);gl.autoClear=false;gl.toneMapping=T.NoToneMapping;gl.outputColorSpace=T.LinearSRGBColorSpace;gl.info.autoReset=true;
const rt=(w,h,o={})=>new T.WebGLRenderTarget(w,h,{type:T.HalfFloatType,format:T.RGBAFormat,minFilter:T.LinearFilter,magFilter:T.LinearFilter,depthBuffer:false,stencilBuffer:false,generateMipmaps:false,...o});
const hdr0=rt(RW,RH,{depthBuffer:true});let hdrM=null;export let hdr=hdr0;const acc=rt(RW,RH,{type:T.FloatType,minFilter:T.LinearFilter});
const fsCam=new T.OrthographicCamera(-1,1,1,-1,0,1),fsGeo=new T.BufferGeometry();
fsGeo.setAttribute('position',new T.BufferAttribute(new Float32Array([-1,-1,0,3,-1,0,-1,3,0]),3));fsGeo.setAttribute('uv',new T.BufferAttribute(new Float32Array([0,0,2,0,0,2]),2));
export const FSV='varying vec2 v;void main(){v=uv;gl_Position=vec4(position.xy,0.,1.);}';
export function pass(frag,uniforms={},opt={}){
  const m=new T.ShaderMaterial({vertexShader:FSV,fragmentShader:frag,uniforms,depthTest:false,depthWrite:false,...opt});
  const mesh=new T.Mesh(fsGeo,m);mesh.frustumCulled=false;const sc=new T.Scene();sc.add(mesh);
  return{m,u:uniforms,draw(target,clear=false){gl.setRenderTarget(target);if(clear)gl.clear(true,true,true);gl.render(sc,fsCam)}}}
const add=pass('uniform sampler2D a;uniform float k;varying vec2 v;void main(){gl_FragColor=vec4(texture2D(a,v).rgb*k,1.);}',{a:{value:null},k:{value:1}},{blending:T.CustomBlending,blendSrc:T.OneFactor,blendDst:T.OneFactor,blendEquation:T.AddEquation,transparent:true});
// bloom: 13-tap downsample chain, tent upsample
const L=7,mips=[];for(let i=0,w=RW,h=RH;i<L;i++){w=Math.max(2,w>>1);h=Math.max(2,h>>1);mips.push([rt(w,h),rt(w,h)])}
const down=pass(`uniform sampler2D a;uniform vec2 px;uniform float first;varying vec2 v;
vec3 s(float x,float y){vec3 c=texture2D(a,v+px*vec2(x,y)).rgb;return first>.5?c/(1.+.25*max(c.r,max(c.g,c.b))):c;}
void main(){vec3 c=s(0.,0.)*.125;c+=(s(-2.,2.)+s(2.,2.)+s(-2.,-2.)+s(2.,-2.))*.03125;c+=(s(0.,2.)+s(-2.,0.)+s(2.,0.)+s(0.,-2.))*.0625;c+=(s(-1.,1.)+s(1.,1.)+s(-1.,-1.)+s(1.,-1.))*.125;gl_FragColor=vec4(c,1.);}`,{a:{value:null},px:{value:new T.Vector2},first:{value:0}});
const up=pass(`uniform sampler2D a,b;uniform vec2 px;uniform float r,k;varying vec2 v;vec3 s(float x,float y){return texture2D(a,v+px*r*vec2(x,y)).rgb;}
void main(){vec3 c=s(0.,0.)*4.+(s(-1.,0.)+s(1.,0.)+s(0.,1.)+s(0.,-1.))*2.+s(-1.,1.)+s(1.,1.)+s(-1.,-1.)+s(1.,-1.);gl_FragColor=vec4(texture2D(b,v).rgb+c/16.*k,1.);}`,{a:{value:null},b:{value:null},px:{value:new T.Vector2},r:{value:1.2},k:{value:.85}});
// final grade. film=1 rolls highlights off to white, film=0 keeps brand colours exact
export const look={bloom:.5,film:1,grain:.035,vig:.35,ca:0,exposure:1,lift:0,flash:0,flashCol:[1,1,1],fade:0,fadeCol:[0,0,0],shakeX:0,shakeY:0};
const grade=pass(`uniform sampler2D a,b;uniform float bloom,film,grain,vig,ca,exposure,seed,flash,fade;uniform vec3 flashCol,fadeCol;uniform vec2 res,shake;varying vec2 v;
float h(vec2 p){vec3 q=fract(vec3(p.xyx)*.1031);q+=dot(q,q.yzx+33.33);return fract((q.x+q.y)*q.z);}
vec3 g(vec2 u){return texture2D(a,u).rgb+texture2D(b,u).rgb*bloom;}
void main(){vec2 u=v+shake,d=u-.5;vec3 c;
 if(ca>.0001){c=vec3(g(u-d*ca).r,g(u).g,g(u+d*ca).b);}else c=g(u);
 c*=exposure;float r2=dot(d*vec2(1.,.62),d*vec2(1.,.62));c*=1.-vig*smoothstep(.06,.42,r2);
 vec3 f=1.-exp(-c*1.25);float m=max(f.r,max(f.g,f.b));f=mix(f,vec3(m),.0);c=mix(clamp(c,0.,1.),f,film);
 c=mix(c,flashCol,flash);c=mix(c,fadeCol,fade);
 c=mix(c*12.92,1.055*pow(max(c,vec3(.0031308)),vec3(1./2.4))-.055,step(.0031308,c));
 vec2 p=floor(v*res);float n=h(p+seed*vec2(17.3,9.1))+h(p*1.37+seed*vec2(3.7,21.9))-1.;float l=dot(c,vec3(.3,.6,.1));
 c+=n*grain*(.35+.9*sqrt(max(l,0.))*(1.-l*.75))+(h(p+seed*31.7)-.5)/255.;gl_FragColor=vec4(c,1.);}`,
 {a:{value:null},b:{value:null},bloom:{value:0},film:{value:1},grain:{value:0},vig:{value:0},ca:{value:0},exposure:{value:1},seed:{value:0},flash:{value:0},fade:{value:0},flashCol:{value:new T.Vector3},fadeCol:{value:new T.Vector3},res:{value:new T.Vector2(RW,RH)},shake:{value:new T.Vector2}});
// planar I420 (BT.709, limited range) packed into an RGBA8 target, so a frame leaves the GPU as 1.5 bytes per pixel
const yuv=Q.get('yuv')==='1';
const ldr=yuv?rt(RW,RH,{type:T.UnsignedByteType,minFilter:T.LinearFilter}):null,yuvT=yuv?rt(RW/4,RH*1.5,{type:T.UnsignedByteType,minFilter:T.NearestFilter,magFilter:T.NearestFilter}):null;
const packer=yuv?pass(`uniform sampler2D a;uniform vec2 res;vec3 at(vec2 p){return texture2D(a,vec2(p.x,res.y-p.y)/res).rgb;}
 float Y(vec2 p){return dot(at(p),vec3(.2126,.7152,.0722))*(219./255.)+16./255.;}
 float C(vec2 q,float k){vec3 c=at(q*2.);float y=dot(c,vec3(.2126,.7152,.0722));return(k<.5?(c.b-y)/1.8556:(c.r-y)/1.5748)*(224./255.)+128./255.;}
 void main(){vec2 f=floor(gl_FragCoord.xy);float x=f.x*4.;if(f.y<res.y){vec2 p=vec2(x+.5,f.y+.5);gl_FragColor=vec4(Y(p),Y(p+vec2(1,0)),Y(p+vec2(2,0)),Y(p+vec2(3,0)));return;}
  float r=f.y-res.y,k=0.;if(r>=res.y*.25){r-=res.y*.25;k=1.;}float hw=res.x*.5,row=r*2.;if(x>=hw){x-=hw;row+=1.;}vec2 q=vec2(x+.5,row+.5);gl_FragColor=vec4(C(q,k),C(q+vec2(1,0),k),C(q+vec2(2,0),k),C(q+vec2(3,0),k));}`,{a:{value:null},res:{value:new T.Vector2(RW,RH)}}):null;
/** Renders one finished frame. draw(t) paints the scene at time t into the HDR buffer; n sub-frames give true motion blur. */
export function compose(t,draw,{n=1,shutter=.5,fps=60,seed=0,msaa=false}={}){
  if(msaa&&!hdrM)hdrM=rt(RW,RH,{samples:4,depthBuffer:true});hdr=msaa?hdrM:hdr0;
  gl.setRenderTarget(acc);gl.setClearColor(0,0);gl.clear(true,false,false);
  for(let i=0;i<n;i++){const s=t+(n>1?((i+.5)/n-.5)*shutter/fps:0);gl.setRenderTarget(hdr);gl.setClearColor(0,1);gl.clear(true,true,true);draw(s,i,n);add.u.a.value=hdr.texture;add.u.k.value=1/n;add.draw(acc)}
  if(look.bloom>0){let src=acc;for(let i=0;i<L;i++){const d=mips[i][0];down.u.a.value=src.texture;down.u.px.value.set(1/src.width,1/src.height);down.u.first.value=i?0:1;down.draw(d);src=d}
    let cur=mips[L-1][0];for(let i=L-2;i>=0;i--){const d=mips[i][1];up.u.a.value=cur.texture;up.u.b.value=mips[i][0].texture;up.u.px.value.set(1/cur.width,1/cur.height);up.draw(d);cur=d}grade.u.b.value=cur.texture}
  const g=grade.u;g.a.value=acc.texture;g.bloom.value=look.bloom/L*1.6;for(const k of['film','grain','vig','ca','exposure','flash','fade'])g[k].value=look[k];g.flashCol.value.set(...look.flashCol);g.fadeCol.value.set(...look.fadeCol);g.shake.value.set(look.shakeX/W,look.shakeY/H);g.seed.value=seed%997;
  if(yuv){grade.draw(ldr);packer.u.a.value=ldr.texture;packer.draw(yuvT)}else grade.draw(null)}
export function resetLook(o={}){Object.assign(look,{bloom:.5,film:1,grain:.035,vig:.35,ca:0,exposure:1,flash:0,flashCol:[1,1,1],fade:0,fadeCol:[0,0,0],shakeX:0,shakeY:0},o)}
export const FRAME=yuv?RW*RH*1.5:RW*RH*4;
export function pixels(buf=new Uint8Array(FRAME)){const g=gl.getContext();if(yuv){gl.setRenderTarget(yuvT);g.readPixels(0,0,RW/4,RH*1.5,g.RGBA,g.UNSIGNED_BYTE,buf)}else{gl.setRenderTarget(null);g.readPixels(0,0,RW,RH,g.RGBA,g.UNSIGNED_BYTE,buf)}return buf}
export const PLUS={blending:T.CustomBlending,blendSrc:T.OneFactor,blendDst:T.OneFactor,blendEquation:T.AddEquation,transparent:true,depthTest:false,depthWrite:false};
export const OVER={blending:T.CustomBlending,blendSrc:T.OneFactor,blendDst:T.OneMinusSrcAlphaFactor,blendEquation:T.AddEquation,transparent:true,depthTest:false,depthWrite:false}; // premultiplied
/** Full-screen flat colour, drawn in scene order. */
const flat=pass('uniform vec4 c;void main(){gl_FragColor=vec4(c.rgb*c.a,c.a);}',{c:{value:new T.Vector4}},OVER);
export function fill(rgb,a=1){flat.u.c.value.set(...rgb,a);flat.draw(hdr)}
export {T};
