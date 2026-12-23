import {threads,motes,Segs,T} from './prims.js';import {pass,hdr,PLUS} from './core.js';import {CURL} from './lib3d.js';
// A mind: families of closed threads, tangled into one breathing knot. order pulls every thread straight.
const PATH=`
vec4 hh(float n){return fract(sin(vec4(n,n+7.13,n+15.7,n+31.9)*vec4(12.9898,78.233,37.719,93.989))*43758.5453);}
vec3 knot(float s,float fam){float q=s*6.28318;vec3 p=vec3(0.);for(int k=1;k<4;k++){float f=float(k);vec4 a=hh(fam*3.17+f*11.3)*6.28318,b=hh(fam*5.71+f*3.9);p+=vec3(sin(f*q+a.x+time*(.16+.20*b.x)),sin(f*q+a.y-time*(.15+.18*b.y)),sin(f*q+a.z+time*(.12+.16*b.z)))*(.45+b.w)/pow(f,.85);}return p;}
vec3 path(float s){float fam=floor(r.x*float(FAM));vec4 fr=hh(fam*1.7+2.);
 // threads in a family run side by side like silk, fanning out and closing again along their length
 float fan=.10+.42*pow(.5+.5*sin(s*6.28318*(1.+floor(fr.x*2.))+fr.y*6.28+time*.3),2.);vec3 off=(r.yzw-.5)*fan;
 vec3 p=knot(s+(r.y-.5)*.035,fam)+off*1.5;float L=length(p);p*=1./sqrt(.42+L*L*.62);p*=.80+.24*fr.z+.10*(r.y-.5);
 vec4 n=texture(nz,p*.16+vec3(0.,0.,time*.03));p+=n.xyz*.05;
 p*=radius*(1.+.030*sin(time*1.9)+.012*sin(time*4.1+s*6.));
 float o1=pow(r2.x,5.);p+=normalize(p+.001)*reach*o1*(9.+14.*r2.y)*pow(.5-.5*cos(s*6.28318),3.);
 vec3 line=vec3((s-.5)*70.,(r.y-.5)*spreadY,(r.z-.5)*spreadY);return mix(p,line,order);}`;
export function mind(n=2600,fam=20){const u={radius:{value:3},reach:{value:0},order:{value:0},spreadY:{value:.4},grow:{value:1},pulse:{value:1},limeAmt:{value:0}};
  const m=threads(n,120,PATH.replace(/FAM/g,fam),{uniforms:u,seed:31,eps:'.004',width:`width*(.5+1.1*r.z*r.z)*mix(1.,12./max(d,.4),.8)`,
    bright:`(.030+.035*vr.z*vr.z+pulse*.85*pow(fract(s*2.+vr.z*5.-time*(.22+.35*vr.w)),30.)*vr.y)*smoothstep(0.,.05,grow*1.05-abs(s-.5)*2.*.0-vr2.z)*(.22+1.0*smoothstep(-1.1,1.,vp.z/max(radius,.01)))`,
    color:`mix(mix(vec3(.62,.72,.58),vec3(1.),clamp(br*4.,0.,1.)),vec3(.70,1.,.10)*1.15,limeAmt)`});
  const glow=pass(`varying vec2 v;uniform vec2 at;uniform float r,k;uniform vec3 col;void main(){vec2 p=(v-.5)*vec2(1.7778,1.)-at;float d=length(p)/r;gl_FragColor=vec4(col*k*(exp(-d*d*5.)*.55+exp(-d*2.6)*.20),1.);}`,{at:{value:new T.Vector2},r:{value:.3},k:{value:0},col:{value:new T.Vector3(.9,1.,.85)}},{...PLUS});
  const sparks=motes(5000,PATH.replace(/FAM/g,fam)+`vec3 pos(){return path(fract(r.w*7.+time*.03*(r2.w-.5)))*(1.+.10*r2.z);}`,{uniforms:u,seed:12,size:`(1.+3.*r2.w*r2.w*r2.w)*15./max(d,.5)`,bright:`(.25+.75*r2.w)*(.6+.4*sin(time*5.+r.y*50.))*smoothstep(0.,.1,grow-r2.z)*(1.-order)`,color:'mix(vec3(.92,1.,.88),vec3(.75,1.,.2),limeAmt)'});
  return{draw(c,o){const k={time:0,radius:3,reach:0,order:0,spreadY:.4,grow:1,pulse:1,lime:0,alpha:1,width:1.25,glow:.22,at:[0,0],glowR:.42,sparks:1,scale:1,...o};u.radius.value=k.radius;u.reach.value=k.reach;u.order.value=k.order;u.spreadY.value=k.spreadY;u.grow.value=k.grow;u.pulse.value=k.pulse;u.limeAmt.value=k.lime;
      if(k.glow>0){const q=new T.Vector3(...(k.pos||[0,0,0])).project(c);glow.u.at.value.set(q.x*.5*1.7778,q.y*.5);glow.u.k.value=k.glow*k.alpha;glow.u.r.value=k.glowR;glow.u.col.value.set(...(k.lime>.5?[.6,.9,.1]:[.86,1.,.82]));glow.draw(hdr)}
      m.u.time.value=k.time;m.u.alpha.value=k.alpha*.78;m.u.width.value=k.width;m.draw(c);if(k.sparks>0){sparks.u.time.value=k.time;sparks.u.alpha.value=k.alpha*k.sparks;sparks.u.scale.value=k.scale;sparks.draw(c)}}}}
