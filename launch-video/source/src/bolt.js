import {T,threads,motes,Segs,Beam,OVER,PLUS,gl,hdr} from './prims.js';import {rng,clamp,lerp,smooth,ease,COL} from './util.js';import {pass} from './core.js';import {CURL} from './lib3d.js';
// Lightning: a fractal channel that is pulled straight into a wire.
const TOP=17;
function build(seed){const R=rng(seed),out=[];
  const frac=(a,b,amp,depth)=>{let p=[a,b];for(let d=0;d<depth;d++){const q=[p[0]];for(let i=1;i<p.length;i++){const u=p[i-1],v=p[i],m=[0,1,2].map(k=>(u[k]+v[k])/2);m[0]+=(R()-.5)*amp;m[1]+=(R()-.5)*amp*.25;m[2]+=(R()-.5)*amp*.6;q.push(m,v)}p=q;amp*=.56}return p};
  const main=frac([1.6,TOP,-1],[0,0,0],4.4,7),n=main.length;
  for(let i=1;i<n;i++)out.push({a:main[i-1],b:main[i],a2:[0,TOP*(1-(i-1)/(n-1)),0],b2:[0,TOP*(1-i/(n-1)),0],w:1.35,birth:i/n,r:R(),tag:0});
  const branch=(p,dir,len,w,birth,lv)=>{const e=[p[0]+dir[0]*len,p[1]+dir[1]*len,p[2]+dir[2]*len],q=frac(p,e,len*.42,lv?4:5),m=q.length;for(let i=1;i<m;i++)out.push({a:q[i-1],b:q[i],a2:p,b2:p,w:w*(1-.65*i/m),birth:birth+.35*i/m,r:R(),tag:1});
    if(lv<3){const k=lv?2:3+Math.floor(R()*3);for(let j=0;j<k;j++){const i=2+Math.floor(R()*(m-4)),s=R()<.5?-1:1;branch(q[i],[dir[0]*.6+s*(.25+R()*.55),-.35-R()*.7,(R()-.5)*.7],len*(.3+R()*.35),w*.6,birth+.35*i/m,lv+1)}}};
  for(let j=0;j<13;j++){const i=Math.floor((.05+.8*(j+R()*.8)/13)*n),s=j%2?-1:1;branch(main[i],[s*(.5+R()*.75),-.4-R()*.6,(R()-.5)*.6],2.4+R()*4.4*(1-i/n*.55),.75,i/n,0)}
  return out}
const sky=pass(`varying vec2 v;uniform highp sampler3D nz;uniform float t,flash,amb;uniform vec2 src,off;
 float f(vec3 p){float a=0.,k=.55;for(int i=0;i<5;i++){a+=texture(nz,p).w*k;p=p*2.03+.17;k*=.52;}return a;}
 void main(){vec2 p=(v-.5)*vec2(1.7778,1.)+off;float top=smoothstep(-.30,.50,p.y);vec3 q=vec3(p.x*.13,p.y*.21,t*.006);float w=texture(nz,q*.8+.4).w;vec3 qq=q+vec3(w*.018,w*.012,0.);float d=f(qq),d2=f(qq+vec3(.010,.026,0.));
  float dens=smoothstep(-1.2,1.5,d+top*.9-.45);dens*=dens;float lit=clamp((d-d2)*.75+.45,0.,1.3);float r=length((p-src)*vec2(.62,1.));float glow=exp(-r*2.6);
  float c=dens*top*(flash*glow*(.2+1.5*lit)+flash*.12*lit+amb*(.3+lit));gl_FragColor=vec4(vec3(.86,1.,.84)*c,1.);}`,{nz:CURL,t:{value:0},flash:{value:0},amb:{value:0},src:{value:new T.Vector2(.05,.42)},off:{value:new T.Vector2}},{...PLUS});
/** City: thousands of windows on tower silhouettes that switch on outward from the wire. */
function city(){const R=rng(77),pos=[],rr=[];const T0=[];for(let b=0;b<230;b++){const z=-1.5-R()*26,x=(R()-.5)*(26+(-z)*1.9);if(Math.abs(x)<1.1&&z>-5)continue;const w=.5+R()*1.5,h=(.7+R()*R()*5.2)*(1-Math.min(.55,Math.abs(x)/60));T0.push([x,z,w,h])}
  for(const[x,z,w,h]of T0){const nx=Math.max(2,Math.round(w/.17)),ny=Math.max(2,Math.round(h/.22));for(let i=0;i<nx;i++)for(let j=0;j<ny;j++)if(R()<.56){pos.push(x+(i/(nx-1)-.5)*w,.14+j*.22,z);rr.push(R(),R(),Math.hypot(x,z*.6),h)}}
  for(let i=0;i<5200;i++){const road=Math.floor(R()*9)-4,z=-R()*30+3,x=road*3.1+(R()-.5)*.12;pos.push(x,.02,z);rr.push(R(),R(),Math.hypot(x,z*.6),0)}
  const g=new T.BufferGeometry();g.setAttribute('position',new T.BufferAttribute(new Float32Array(pos),3));g.setAttribute('r',new T.BufferAttribute(new Float32Array(rr),4));
  const u={on:{value:0},time:{value:0},scale:{value:1},alpha:{value:1},mir:{value:1},lime:{value:new T.Vector3(...COL.lime)}};
  const m=new T.Points(g,new T.ShaderMaterial({uniforms:u,...PLUS,vertexShader:`attribute vec4 r;uniform float on,time,scale,mir;varying float a,l;void main(){vec3 p=position;p.y*=mir;vec4 A=viewMatrix*vec4(p,1.);gl_Position=projectionMatrix*A;float d=-A.z;float k=on-r.z-r.x*2.2;a=smoothstep(0.,.35,k)*(1.+3.*exp(-max(k,0.)*3.))*(.25+.75*r.y)*(.85+.15*sin(time*3.+r.x*40.));l=exp(-max(k,0.)*1.1)*.8+.25;float s=2.1*20./max(d,1.)*scale;a*=clamp(s/1.5,0.,1.);if(mir<0.)a*=.16;gl_PointSize=clamp(s,1.5,8.);if(a<.002||d<.2)gl_Position=vec4(9.);}`,
    fragmentShader:`varying float a,l;uniform float alpha;uniform vec3 lime;void main(){vec2 q=abs(gl_PointCoord-.5)*2.;float e=smoothstep(1.,.5,max(q.x,q.y));gl_FragColor=vec4(mix(vec3(1.,.98,.92),lime,clamp(l,0.,1.))*a*e*alpha,1.);}`}));m.frustumCulled=false;const s=new T.Scene;s.add(m);return{u,draw(c){gl.setRenderTarget(hdr);for(const f of[1,-1]){u.mir.value=f;gl.render(s,c)}}}}
export function lightning(seed=5){const segs=new Segs(build(seed)),segs2=new Segs(build(seed+8)),wire=new Beam(8),town=city(),M=new T.Matrix4;
  /** brightness of the return strokes t seconds after contact */
  /* calm: one clean stroke instead of a flicker, so two strikes close together stay within the photosensitivity limit of three flashes a second */
  const flash=(t,calm)=>t<0?0:calm?1.25*Math.exp(-t*6):[[0,1],[.085,.75],[.19,1.05],[.34,.4]].reduce((s,[d,a])=>s+(t>=d?a*Math.exp(-(t-d)*13):0),0);
  return{TOP,flash,draw(c,o){const k={leader:0,after:-1,morph:0,wire:0,pulse:0,sky:1,amb:.012,time:0,city:0,cityA:1,scale:1,off:[0,0],second:0,wireW:5,bolt:1,calm:0,...o};const F=flash(k.after,k.calm);
      sky.u.t.value=k.time;sky.u.flash.value=k.sky*(F*1.5+(k.after<0?k.leader*.12:.05*Math.exp(-k.after*1.6)));sky.u.amb.value=k.amb*k.sky;sky.u.off.value.set(...k.off);if(k.sky>0)sky.draw(hdr);
      if(k.city>0){town.u.on.value=k.city;town.u.time.value=k.time;town.u.scale.value=k.scale;town.u.alpha.value=k.cityA;town.draw(c)}
      const glow=k.after<0?.55:.35+F*3.2,br=(k.after<0?.7:Math.max(0,F*1.4+.12*Math.exp(-k.after*2.2)))*(1-smooth(k.morph*2.2));
      if(k.bolt>0){const col=COL.lime.map((v,i)=>lerp([.93,1,.93][i],v,smooth(k.morph)));for(const f of[1,-1]){M.makeScale(1,f,1);const e=f<0?.13:1;segs.draw(c,{model:M,width:2.3+2.2*F,persp:.55,born:k.leader*1.35,morph:ease.inOut4(k.morph),color:col.map(v=>v*glow*e),tip:[1,1,1],tipLen:k.after<0?.05:.0001,tags:[Math.max(k.after<0?1:Math.min(1,.25+F),smooth(k.morph*1.6))*(1-k.wire),br,1,1],alpha:k.bolt});
        if(k.second>0)segs2.draw(c,{model:M,width:1.4,persp:.4,born:9,color:[.8,1,.8].map(v=>v*k.second*e),tags:[1,.7,1,1]})}}
      if(k.wire>0){wire.set(s=>[0,TOP*1.4*(1-s),0]);wire.draw(c,{width:k.wireW,color:COL.lime,alpha:k.wire,pulseN:k.pulse?2.6:0,pt:k.time*2.4,hot:.5});wire.set(s=>[0,-TOP*(1-s),0]);wire.draw(c,{width:k.wireW,color:COL.lime,alpha:k.wire*.10})}}}}
