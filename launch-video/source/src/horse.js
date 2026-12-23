import {T,bin,mesh,strip,RIBBON,VIEW,CURL,PLUS,OVER} from './lib3d.js';
import {COL} from './util.js';
// "The Horse in Motion", Palo Alto, 19 June 1878: eleven photographs, rigged and played back as light.
const SKIN=`
uniform highp sampler2D seg;uniform highp sampler3D nz;uniform float phase,len,V,wild,air,rider,scatter,time,near,form;uniform vec3 off;uniform vec4 orb;
attribute vec4 a0,a1,a2;
vec4 bone(float b,float ph){float x=fract(ph)*240.,i=floor(x);return mix(texelFetch(seg,ivec2(int(i),int(b)),0),texelFetch(seg,ivec2(int(mod(i+1.,240.)),int(b)),0),x-i);}
vec2 place(float b,float u,float v,float ph){vec4 s=bone(b,ph);vec2 d=s.zw-s.xy;return s.xy+u*d+v*vec2(-d.y,d.x)/max(length(d),1e-4);}
vec3 body(float ph){vec2 p=place(a0.x,a0.z,a1.x,ph);if(a1.z<.995)p=mix(place(a0.y,a0.w,a1.y,ph),p,a1.z);return vec3(p,a1.w);}
vec3 path(float s){float tau=s*len*(.3+.7*a2.z*a2.z);vec3 q=body(phase-tau);q.x-=V*tau;
 vec3 wv=q+vec3(V*mod(phase,64.),0.,off.z*3.);vec4 n=texture(nz,wv*vec3(.043,.052,.05)+vec3(0.,time*.013,a2.z*.05)),m=texture(nz,wv*.151+vec3(time*.03,0.,0.));
 float g=pow(s,1.15);q+=(n.xyz*1.15+m.xyz*.28)*g*wild*vec3(.7,1.,1.1);q.y+=g*wild*.35;
 q.y=mix(q.y,max(q.y,.02+a2.z*.05),1.);
 float fm=1.-form;if(fm>0.){float g2=fm*fm;q+=(n.xyz*2.6+m.xyz*.6)*g2*2.2+vec3(-7.*a2.z,0.,0.)*g2;}if(orb.w>0.){float k=clamp(orb.w*1.7-a2.z*.7,0.,1.);k=k*k*(3.-2.*k);vec3 dr=normalize(n.xyz+m.xyz*.7+vec3(a2.x-.5,a2.y-.5,a2.z-.5)*2.+1e-4);vec3 b=orb.xyz+dr*(.42+.44*a2.z);float sw=k*(1.-k)*4.;q=mix(q,b,k)+(n.xyz*1.5+vec3(-2.6,.6,0.)*a2.z)*sw;}q+=off;float sc=scatter*(a2.y>.5?1.:.0);q+=(n.xyz*1.6+vec3(-3.,1.5,0.)*a2.z)*sc;return q;}`;
const TV=`attribute float dummy;${''}
${RIBBON}${SKIN}
varying float vedge,vr,vri,vh,vlit;uniform float flip,maxw;
void main(){float s=position.x;vec3 a=path(s),b=path(s+.012);if(flip>.5){a.y=-a.y;b.y=-b.y;}
 vlit=a0.x<3.5?smoothstep(-.75,.95,a1.x):.55;vs=s;vside=position.y;vedge=a2.x;vr=a2.z;vri=a2.y;vh=a.y;
 vec4 A=projectionMatrix*viewMatrix*vec4(a,1.);float w=width*(.35+.9*a2.x)*(.5+.8*a2.z)*(1.-.55*s)*26./max(A.w,.4);
 gl_Position=ribbon(a,b,position.y,min(w,maxw));if(a2.w==0.||a2.w==2.)vfade*=.5;}`;
const TF=`varying float vs,vside,vfade,vedge,vr,vri,vh,vlit;uniform vec3 hot,cool;uniform float gain,rider,flip,headp,far,etched;uniform float cut;
void main(){float e=1.-vside*vside;e*=e;float tail=pow(max(1.-vs,0.),1.7);float head=exp(-vs*headp);
 float a=e*vfade*(tail*(.05+.30*vedge)+head*(.10+1.05*vedge));a*=mix(1.,rider,step(.5,vri));a*=smoothstep(0.,.02,vs+.012);
 if(flip>.5)a*=.30*exp(vh*.9);if(etched>.5)a*=.25+2.6*vlit*vlit;
 vec3 c=mix(cool,hot,clamp(head*1.2+vedge*.25,0.,1.));gl_FragColor=vec4(c*a*gain*far,1.);}`;
const PV=`${SKIN}
varying float vedge,vri,vh,vz;uniform float size,flip,scale;
void main(){vec3 p=path(0.);if(flip>.5)p.y=-p.y;vec4 A=viewMatrix*vec4(p,1.);gl_Position=projectionMatrix*A;vedge=a2.x;vri=a2.y;vh=p.y;vz=(a2.w==0.||a2.w==2.)?.45:1.;
 float s=size*(.6+.9*a2.x)*(.6+.8*a2.z)*26./max(-A.z,.4)*scale;vz*=clamp(s/1.3,0.,1.);gl_PointSize=clamp(s,1.3,14.);if(-A.z<.15)gl_Position=vec4(9.);}`;
const PF=`varying float vedge,vri,vh,vz;uniform vec3 hot,cool;uniform float gain,rider,flip;
void main(){float r=length(gl_PointCoord-.5)*2.;float a=exp(-r*r*3.2)*step(r,1.);a*=(.012+.95*vedge*vedge+.10*vedge)*vz*mix(1.,rider,step(.5,vri));if(flip>.5)a*=.30*exp(vh*.9);gl_FragColor=vec4(mix(cool,hot,.35+.65*vedge)*a*gain,1.);}`;
const MV=`${SKIN}
varying float va;uniform float size,scale,solid,sil;
void main(){vec3 p=path(0.);vec4 A=viewMatrix*vec4(p,1.);gl_Position=projectionMatrix*A;float s=mix(.23,.085,sil)*uk/max(-A.z,.4)*scale;gl_PointSize=clamp(s,2.,64.);
 float tail=step(3.5,a0.x)*step(a0.x,5.5);va=solid*mix(mix(.35,1.,smoothstep(-3.2,.6,p.x)),.12,tail)*(a2.x>.42?0.:1.);va=mix(va,2.4,sil);if(a2.y>.5)va*=rider;if(-A.z<.15||va<.01)gl_Position=vec4(9.);}`.replace('uniform float size','uniform float uk,size');
const MF=`varying float va;void main(){float r=length(gl_PointCoord-.5)*2.;gl_FragColor=vec4(0.,0.,0.,va*.42*smoothstep(1.,.35,r));}`;
export class Horse{
  static async load(scale=1){const h=new Horse;const pts=await bin('/assets/horse_pts.bin'),seg=await bin('/assets/horse_seg.bin');h.meta=await(await fetch('/assets/horse.json')).json();h.N=h.meta.N;
    const tex=new T.DataTexture(seg,240,h.meta.bones,T.RGBAFormat,T.FloatType);tex.minFilter=tex.magFilter=T.NearestFilter;tex.needsUpdate=true;
    const ib=new T.InstancedInterleavedBuffer(pts,12,1),A=[0,4,8].map(o=>new T.InterleavedBufferAttribute(ib,4,o));
    const U=h.U={seg:{value:tex},nz:CURL,phase:{value:0},len:{value:.5},V:{value:16},wild:{value:1},air:{value:0},rider:{value:0},scatter:{value:0},time:{value:0},near:{value:0},form:{value:1},orb:{value:new T.Vector4},off:{value:new T.Vector3},view:VIEW,width:{value:1.1},maxw:{value:3},flip:{value:0},hot:{value:new T.Vector3(1,1,1)},cool:{value:new T.Vector3(.62,.72,.55)},gain:{value:1},headp:{value:14},far:{value:1},size:{value:2.2},scale:{value:scale},cut:{value:0},etched:{value:0}};
    const g=strip(26);A.forEach((a,i)=>g.setAttribute('a'+i,a));g.instanceCount=h.N;h.threads=mesh(g,TV,TF,U);h.tg=g;
    const pg=new T.BufferGeometry(),pb=new T.InterleavedBuffer(pts,12);pg.setAttribute('position',new T.InterleavedBufferAttribute(pb,3,0));[0,4,8].forEach((o,i)=>pg.setAttribute('a'+i,new T.InterleavedBufferAttribute(pb,4,o)));
    const pm=new T.Points(pg,new T.ShaderMaterial({vertexShader:PV,fragmentShader:PF,uniforms:U,...PLUS}));pm.frustumCulled=false;h.points=new T.Scene();h.points.add(pm);h.pg=pg;
    h.U.solid={value:1};h.U.sil={value:0};h.U.uk={value:1080/(2*Math.tan(14*Math.PI/180))};
    const mg=new T.BufferGeometry();mg.setAttribute('position',pg.getAttribute('position'));for(const k of['a0','a1','a2'])mg.setAttribute(k,pg.getAttribute(k));mg.setDrawRange(0,30000);
    const mm=new T.Points(mg,new T.ShaderMaterial({vertexShader:MV,fragmentShader:MF,uniforms:U,...OVER}));mm.frustumCulled=false;h.mask=new T.Scene();h.mask.add(mm);
    // dust kicked from the ground at every hoof strike
    const DN=5200,d=new Float32Array(DN*4);let r=1;const R=()=>{r=Math.imul(r^r>>>15,r|1);r^=r+Math.imul(r^r>>>7,r|61);return((r^r>>>14)>>>0)/4294967296};for(let i=0;i<DN*4;i++)d[i]=R();
    const dg=new T.BufferGeometry();dg.setAttribute('position',new T.BufferAttribute(new Float32Array(DN*3),3));dg.setAttribute('r',new T.BufferAttribute(d,4));
    const HI=['A3','B3','C3','D3'].map(n=>h.meta.names.indexOf(n)),TD=[.33,.51,.63,.85];h.TD=TD;const hx=HI.map((j,i)=>h.meta.tracks[Math.round(TD[i]*240)%240][j][0]);
    h.dustU={...U,hx:{value:new T.Vector4(...hx)},td:{value:new T.Vector4(...TD)},dust:{value:1}};
    const dm=new T.Points(dg,new T.ShaderMaterial({uniforms:h.dustU,...PLUS,vertexShader:`attribute vec4 r;uniform highp sampler3D nz;uniform vec4 hx,td;uniform vec3 off;uniform float phase,V,time,scale,wild,dust;varying float va;
      void main(){int k=int(floor(r.x*3.999));float x0=k==0?hx.x:k==1?hx.y:k==2?hx.z:hx.w,t0=k==0?td.x:k==1?td.y:k==2?td.z:td.w;
      float life=.9+1.3*r.y;float q=(phase-t0)/3.+floor(fract(r.x*917.)*3.)/3.;float n=floor(q),age=fract(q)*3.;float sd=fract(r.z*7.13+n*.618);
      float ang=1.2+sd*1.5;float sp=(1.2+5.*r.w*r.w)*(.5+sd);float dr=(1.-exp(-age*2.2))/2.2;vec3 p=off+vec3(x0-V*age+(-cos(ang)*sp*.9+V*.30*r.w)*dr*2.,.03+sin(ang)*sp*dr*1.5-age*age*1.1,(fract(sd*13.)-.5)*1.4*(1.+age*2.));
      p+=texture(nz,vec3(p.x+V*mod(phase,64.),p.y,p.z)*.09+time*.01).xyz*age*.9*mix(.3,1.,wild);p.y=max(p.y,.01);
      vec4 A=viewMatrix*vec4(p,1.);gl_Position=projectionMatrix*A;float s=(1.+2.6*r.w*r.w)*30./max(-A.z,1.)*scale;gl_PointSize=clamp(s,1.2,9.);va=dust*clamp(s/1.6,0.,1.)*smoothstep(0.,.02,age)*pow(max(1.-age/life,0.),1.6)*(.25+r.w);if(-A.z<.3)gl_Position=vec4(9.);}`,
      fragmentShader:'varying float va;uniform vec3 hot,cool;uniform float gain;void main(){float r=length(gl_PointCoord-.5)*2.;gl_FragColor=vec4(mix(cool,hot,.4)*va*exp(-r*r*3.)*gain,1.);}'}));dm.frustumCulled=false;h.dust=new T.Scene();h.dust.add(dm);
    return h}
  /** Body-frame position of a named joint at a phase. */
  joint(name,ph){const i=this.meta.names.indexOf(name),x=(ph%1+1)%1*240,a=Math.floor(x),f=x-a,A=this.meta.tracks[a%240][i],B=this.meta.tracks[(a+1)%240][i];return[A[0]+(B[0]-A[0])*f,A[1]+(B[1]-A[1])*f]}
  draw(c,o){const U=this.U,k={phase:0,len:.5,wild:1,rider:0,scatter:0,time:0,gain:1,threads:.16,points:.8,reflect:1,solid:1,etch:.05,dust:1,width:1.1,maxw:3,size:2.2,headp:14,hot:[1,1,1],cool:[.62,.72,.55],V:16,form:1,off:[0,0,0],np:1,...o};U.off.value.set(...k.off);U.orb.value.set(...(k.orb||[0,0,0,0]));
    for(const n of['phase','len','wild','rider','scatter','time','width','maxw','size','headp','V','form'])U[n].value=k[n];U.hot.value.set(...k.hot);U.cool.value.set(...k.cool);
    for(const f of k.reflect?[1,0]:[0]){U.flip.value=f;U.gain.value=k.gain*k.threads;this.tg.instanceCount=Math.floor(this.N*(k.n??.42)*(f?.35:1));if(k.threads)this.threads.draw(c);U.gain.value=k.gain*k.points;this.pg.setDrawRange(0,Math.floor(this.N*(f?.4:1)*k.np));if(!f&&k.solid){U.uk.value=1080/(2*Math.tan(c.fov*Math.PI/360));U.solid.value=k.solid;U.sil.value=k.sil||0;this.mask.children[0].geometry.setDrawRange(0,k.sil?this.N:30000);drawScene(this.mask,c)}if(!f&&k.etch){U.len.value=.055;U.gain.value=k.gain*k.etch;const w0=U.wild.value;U.wild.value=0;U.etched.value=1;this.tg.instanceCount=Math.floor(this.N*.6);this.threads.draw(c);U.len.value=k.len;U.wild.value=w0;U.etched.value=0;U.gain.value=k.gain*k.points}if(k.points)drawScene(this.points,c)}
    U.gain.value=k.gain;if(k.dust){this.dustU.dust.value=k.dust;drawScene(this.dust,c)}}
}
import {gl,hdr} from './core.js';
const drawScene=(s,c)=>{gl.setRenderTarget(hdr);gl.render(s,c)};
