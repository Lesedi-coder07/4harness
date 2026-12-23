import {T,W,H,SCALE,OVER,gl,hdr} from './core.js';
export const hudCam=new T.OrthographicCamera(-W/2,W/2,H/2,-H/2,-10,10);
const FONT={sans:'Geist',mono:'"Geist Mono"'};
const V=`attribute vec4 rect,tex;attribute float idx,hl;uniform float uIn,uOut,uStag,uStagO,uDur,uRise,uDrop,uScale,uTrackX;uniform vec3 pos;uniform float count,uBlurIn,uBlurOut,uPop;
varying vec2 vt;varying vec4 vr;varying float va,vb,vh,vx;
float eo(float t){t=1.-clamp(t,0.,1.);return 1.-t*t*t*t;}float ei(float t){t=clamp(t,0.,1.);return t*t*t;}
void main(){float a=eo((uIn-idx*uStag)/uDur),o=ei((uOut-idx*uStagO)/(uDur*.6));vh=hl;
 vec2 q=position.xy+.5,c=rect.xy+rect.zw*.5;vec2 p=mix(rect.xy,rect.xy+rect.zw,q);
 float s=mix(uPop,1.,a);p=c+(p-c)*s;p.x+=c.x*uTrackX;p*=uScale;p.y+=-(1.-a)*uRise+o*uDrop;
 vt=mix(tex.xy,tex.xy+tex.zw,vec2(q.x,1.-q.y));vr=vec4(tex.xy,tex.xy+tex.zw);va=clamp((uIn-idx*uStag)/(uDur*.55),0.,1.)*(1.-o);vb=(1.-a)*uBlurIn+o*uBlurOut;
 vx=p.x+pos.x;gl_Position=projectionMatrix*modelViewMatrix*vec4(p+pos.xy,pos.z,1.);}`;
const F=`uniform sampler2D map;uniform vec3 color,color2,hlCol;uniform vec2 clip;uniform float alpha,glow,sweep;uniform vec2 px;varying vec2 vt;varying vec4 vr;varying float va,vb,vh,vx;
float tap(vec2 u){return texture2D(map,clamp(u,vr.xy,vr.zw)).r;}
void main(){float c;if(vb>.6){c=0.;float w=0.;for(int i=0;i<28;i++){float f=float(i)+.5,r=sqrt(f/28.),t=f*2.399963;float k=1.-r*.55;c+=tap(vt+vec2(cos(t),sin(t))*r*vb*px)*k;w+=k;}c/=w;}else c=tap(vt);
 float a=c*va*alpha;vec3 col=mix(mix(color,color2,sweep),hlCol,vh);a*=step(clip.x,vx)*step(vx,clip.y);gl_FragColor=vec4(col*a*(1.+glow),a);}`;
/** One line of type, split into words or characters that animate on their own. Position is the centre (or left/right edge) of the baseline box, in virtual pixels from screen centre. */
export class Line{
  constructor(text,{size=96,weight=600,font='sans',track=-.045,unit='word',align='center',color=[1,1,1],color2,over=OVER,times=null,hl=null,hlCol=[.680,1,.114]}={}){
    this.text=text;const ss=Math.max(1,Math.min(3,Math.ceil(SCALE*1.5)))*(size<40?1.5:1),fs=size*ss,pad=Math.ceil(fs*.42);
    const c=document.createElement('canvas'),x=c.getContext('2d');const set=()=>{x.font=`${weight} ${fs}px ${FONT[font]}`;x.letterSpacing=`${track*fs}px`;x.fontKerning='normal';x.textBaseline='alphabetic'};set();
    const full=x.measureText(text).width-track*fs,parts=[];
    if(unit==='line')parts.push([text,0]);else{const re=unit==='word'?/\S+/g:/\S/gu;for(const m of text.matchAll(re))parts.push([m[0],x.measureText(text.slice(0,m.index)+m[0]).width-x.measureText(m[0]).width])}
    const asc=fs*.98,desc=fs*.3,h=Math.ceil(asc+desc+pad*2);let cx=0,cy=0,maxW=4096;const slots=parts.map(([s,off])=>{const w=Math.ceil(x.measureText(s).width+pad*2);if(cx+w>maxW){cx=0;cy+=h}const r=[cx,cy,w,h,s,off];cx+=w;return r});
    c.width=Math.min(maxW,Math.max(4,cy?maxW:cx));c.height=cy+h;set();x.fillStyle='#fff';for(const[sx,sy,,,s]of slots)x.fillText(s,sx+pad,sy+pad+asc);
    const map=this.map=new T.CanvasTexture(c);map.colorSpace=T.NoColorSpace;map.generateMipmaps=true;map.minFilter=T.LinearMipmapLinearFilter;map.magFilter=T.LinearFilter;map.anisotropy=4;
    this.width=full/ss;this.size=size;const ox=align==='center'?-this.width/2:align==='right'?-this.width:0;
    const g=new T.InstancedBufferGeometry();g.setAttribute('position',new T.BufferAttribute(new Float32Array([-.5,-.5,0,.5,-.5,0,.5,.5,0,-.5,.5,0]),3));g.setIndex([0,1,2,0,2,3]);
    const cap=size*.36,R=[],X=[],I=[],HL=[];this.timed=!!times;slots.forEach(([sx,sy,w,hh,,off],i)=>{R.push(ox+(off-pad)/ss,-(desc+pad)/ss-cap,w/ss,hh/ss);X.push(sx/c.width,1-(sy+hh)/c.height,w/c.width,hh/c.height);I.push(times?times[i]??i*.07:i);HL.push(hl&&hl.test(slots[i][4])?1:0)});
    // tex v runs bottom-up in GL, so flip once here
    for(let i=0;i<X.length;i+=4)X[i+1]=X[i+1];
    g.setAttribute('rect',new T.InstancedBufferAttribute(new Float32Array(R),4));g.setAttribute('tex',new T.InstancedBufferAttribute(new Float32Array(X),4));g.setAttribute('idx',new T.InstancedBufferAttribute(new Float32Array(I),1));g.setAttribute('hl',new T.InstancedBufferAttribute(new Float32Array(HL),1));g.instanceCount=slots.length;
    this.rects=slots.map(([, ,w,,s,off])=>({s,x:ox+off/ss,w:(w-2*pad)/ss}));this.n=slots.length;
    this.u={map:{value:map},color:{value:new T.Vector3(...color)},color2:{value:new T.Vector3(...(color2||color))},sweep:{value:0},alpha:{value:1},glow:{value:0},px:{value:new T.Vector2(ss/c.width,ss/c.height)},pos:{value:new T.Vector3},count:{value:slots.length},uIn:{value:9},uOut:{value:0},uStag:{value:.07},uStagO:{value:.02},hlCol:{value:new T.Vector3(...hlCol)},clip:{value:new T.Vector2(-1e6,1e6)},uDur:{value:.7},uRise:{value:size*.32},uDrop:{value:size*.25},uScale:{value:1},uTrackX:{value:0},uBlurIn:{value:size*.16},uBlurOut:{value:size*.16},uPop:{value:1}};
    const mesh=this.mesh=new T.Mesh(g,new T.ShaderMaterial({vertexShader:V.replace('vec2(q.x,1.-q.y)','q'),fragmentShader:F,uniforms:this.u,...over}));mesh.frustumCulled=false;this.scene=new T.Scene();this.scene.add(mesh)}
  /** t = time since the line should start appearing; out = time since it should start leaving. */
  draw(x,y,t,out=0,o={},cam=hudCam){if(t<=0||(o.alpha===0))return;const u=this.u;u.pos.value.set(x,y,o.z||0);u.uIn.value=t;u.uOut.value=Math.max(0,out);
    u.uStag.value=o.stag??(this.timed?1:.07);u.uStagO.value=o.stagO??.018;u.clip.value.set(...(o.clip||[-1e6,1e6]));if(o.hlCol)u.hlCol.value.set(...o.hlCol);u.uDur.value=o.dur??.7;u.uRise.value=o.rise??this.size*.32;u.uDrop.value=o.drop??this.size*.25;u.uScale.value=o.scale??1;u.alpha.value=o.alpha??1;u.glow.value=o.glow??0;u.uTrackX.value=o.track??0;u.uBlurIn.value=o.blurIn??this.size*.16;u.uBlurOut.value=o.blurOut??this.size*.16;u.uPop.value=o.pop??1;u.sweep.value=o.sweep??0;
    if(o.color)u.color.value.set(...o.color);gl.setRenderTarget(hdr);gl.render(this.scene,cam)}
}
const cache=new Map();/** Memoised line of type. */
export const line=(text,o={})=>{const k=text+JSON.stringify(o,(a,b)=>b instanceof RegExp?b.source:b);let l=cache.get(k);if(!l)cache.set(k,l=new Line(text,o));return l};
export async function fonts(){await Promise.all(['500 80px Geist','600 80px Geist','700 80px Geist','400 40px "Geist Mono"','500 40px "Geist Mono"','600 40px "Geist Mono"'].map(f=>document.fonts.load(f,'4Harness ✓•')))}
