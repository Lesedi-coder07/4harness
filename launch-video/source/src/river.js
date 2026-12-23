import {threads,motes,Segs,Beam,T} from './prims.js';import {rng,clamp,smooth,ease,COL} from './util.js';
// A torrent of threads. `tame` lays the water flat downstream of the wheel; `collapse` folds everything into one line.
const U=()=>({tame:{value:0},xw:{value:0},collapse:{value:0},wild:{value:1},span:{value:46},flow:{value:1}});
const FIELD=`
vec3 water(float x,float lane,float rnd){float cal=tame*smoothstep(xw-3.5,xw+3.,x);float w=wild*(1.-cal);
 float z=(lane-.5)*22.;vec3 q=vec3(x,0.,z);float tt=time*flow;
 vec4 A=texture(nz,vec3(x*.021-tt*.105,z*.030,tt*.030)),B=texture(nz,vec3(x*.062-tt*.33,z*.075+.3,tt*.09)),C=texture(nz,vec3(x*.17-tt*.9,z*.19,tt*.22+rnd*.04));
 float h=A.w*1.15+B.w*.55+C.w*.16;q.y=h*w*1.05+max(0.,A.w)*max(0.,B.y)*w*.38;q.z+=(A.z*1.5+B.z*.7+C.z*.2)*w;q.x+=(B.x*.9+C.x*.3)*w;
 q.y+=cal*(sin(x*.55-tt*3.+z*.25)*.05)*(1.-collapse);
 q.y*=1.-collapse;q.z*=1.-collapse;return q;}`;
export function river(){const u=U();
  const m=threads(4600,150,FIELD+`vec3 path(float s){return water((s-.5)*span*(1.+.12*r.w)+ (r.y-.5)*3.,r.x,r.z);}`,{uniforms:u,seed:21,eps:'.004',width:`width*(.55+1.1*r.z*r.z)*mix(1.,16./max(d,.6),.85)`,
    bright:`.062*(.10+.12*vr.z+2.6*pow(fract(vr.y*3.+s*(3.+4.*vr.w)-time*flow*(1.05+.5*vr.z)),11.)*(.35+.65*vr.w)+1.5*pow(max(vp.y,0.)*.50,2.))*smoothstep(0.,.06,s)*smoothstep(1.,.94,s)*mix(1.,.05,collapse)`,
    color:`mix(vec3(.56,.68,.50),vec3(1.),clamp(br*4.+max(vp.y,0.)*.3,0.,1.))`});
  const spray=motes(9000,FIELD+`vec3 pos(){float sp=1.2+r.z*1.2;float q=time*flow*sp*.55+r.y*7.;float age=fract(q);float sd=fract(r.w*17.+floor(q)*.618);float x=(sd-.5)*span*.9+age*5.;vec3 p=water(x-age*2.,r.x,r.z);float up=(.6+2.6*r2.x*r2.x)*wild*(1.-tame*smoothstep(xw-3.,xw+1.,x))*(1.-collapse);p.y+=up*(age*2.4-age*age*2.7);p.xz+=(r2.yz-.5)*age*1.6;return p;}`,
    {uniforms:u,seed:4,size:`(1.1+3.4*r2.w*r2.w*r2.w)*18./max(d,.5)`,bright:`(.3+.7*r2.w)*wild*(1.-tame*smoothstep(xw-3.,xw+1.,p.x))*(1.-collapse)*smoothstep(-.4,.8,p.y)`,color:'vec3(.9,1.,.86)'});
  // the wheel
  const R=4.6,seg=[],add=(a,b,w=1,birth=0,tag=0)=>seg.push({a,b,w,birth,tag}),N=120,rim=(r,z,w,t=0)=>{for(let i=0;i<N;i++){const p=i/N*6.28319,q=(i+1)/N*6.28319;add([Math.cos(p)*r,Math.sin(p)*r,z],[Math.cos(q)*r,Math.sin(q)*r,z],w,i/N,t)}};
  for(const z of[-1.15,1.15]){rim(R,z,1.5);rim(R*.9,z,.8);rim(.55,z,1.1);for(let i=0;i<12;i++){const a=i/12*6.28319;add([Math.cos(a)*.55,Math.sin(a)*.55,z],[Math.cos(a)*R*.9,Math.sin(a)*R*.9,z],1.05,i/12*.8)}}
  for(let i=0;i<24;i++){const a=i/24*6.28319,c=Math.cos(a),s=Math.sin(a);for(const r of[R*.9,R,R*1.13])add([c*r,s*r,-1.15],[c*r,s*r,1.15],r>R?1.3:.8,i/24);for(const z of[-1.15,1.15])add([c*R*.9,s*R*.9,z],[c*R*1.13,s*R*1.13,z],1.2,i/24)}
  add([0,0,-1.6],[0,0,1.6],2.4);
  const wheel=new Segs(seg),line=new Beam(8),M=new T.Matrix4,M2=new T.Matrix4;
  return{draw(c,o){const k={time:0,tame:0,collapse:0,wild:1,xw:0,flow:1,alpha:1,width:1.15,wheel:0,wheelY:2.7,angle:0,wheelA:1,scale:1,line:0,lineW:5,mir:.22,...o};for(const n of['tame','collapse','wild','xw','flow'])u[n].value=k[n];
      for(const x of[m,spray]){x.u.time.value=k.time;x.u.alpha.value=k.alpha}m.u.width.value=k.width;spray.u.scale.value=k.scale;if(k.alpha>0){m.draw(c);spray.draw(c)}
      if(k.wheel>0&&k.wheelA>0){for(const f of[1,-1]){M.makeScale(1,f,1).multiply(M2.makeTranslation(k.xw,k.wheelY,0)).multiply(M2.makeRotationZ(k.angle));wheel.draw(c,{model:M,width:2.1,persp:.8,born:k.wheel*1.15,color:COL.lime.map(v=>v*(f<0?k.mir:1)),tip:[1,1,1],tipLen:.05,alpha:k.wheelA})}}
      if(k.line>0){const X=26;line.set(s=>[(s-.5)*2*X,0,0]);line.draw(c,{width:k.lineW,color:COL.lime,alpha:k.line,hot:.5})}}}}
