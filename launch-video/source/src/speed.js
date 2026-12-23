// What rushes past a galloping horse: grass, wind, and the numbered posts behind the 1878 track.
import {threads,Beam,T} from './prims.js';import {COL} from './util.js';
export function track(){const u={V:{value:24},spanX:{value:70},near:{value:0}};
  const grass=threads(1500,2,`vec3 path(float s){float sp=1.;float L=1.2+5.*r.w*r.w;float x=mod(r.x*spanX-V*time*sp,spanX)-spanX*.5;float z=-26.+34.*r.y;return vec3(x+s*L,.015+.10*r.z*r.z,z);}`,{uniforms:u,seed:41,eps:'.05',width:'width*(.4+1.2*r.z)*mix(1.,14./max(d,.6),.8)',bright:'(.05+.42*pow(vr.w,3.))*sin(s*3.14159)*smoothstep(-28.,-6.,vp.z)',color:'vec3(.80,.92,.72)'});
  const wind=threads(420,2,`vec3 path(float s){float L=2.+9.*r.w;float x=mod(r.x*spanX-V*1.35*time,spanX)-spanX*.5;return vec3(x+s*L,.4+7.*r.y,-9.+14.*r.z);}`,{uniforms:u,seed:43,eps:'.05',width:'width*(.3+.8*r2.x)*mix(1.,14./max(d,.6),.8)',bright:'.085*sin(s*3.14159)*vr2.y',color:'vec3(.86,.96,.80)'});
  const post=new Beam(4);
  return{draw(c,o={}){const k={time:0,V:24,grass:1,wind:1,posts:0,postCol:[.5,.56,.46],every:8,postZ:-5,line:0,width:1.5,...o};u.V.value=k.V;for(const[m,a]of[[grass,k.grass],[wind,k.wind]]){m.u.time.value=k.time;m.u.alpha.value=a;m.u.width.value=k.width;if(a>0)m.draw(c)}
      if(k.posts>0){const sh=((k.V*k.time)%k.every+k.every)%k.every;for(let i=-6;i<7;i++){const x=i*k.every-sh;post.set(s=>[x,s*9,k.postZ]);post.draw(c,{width:k.postW||8,color:k.postCol,alpha:.42*k.posts*Math.max(0,1-Math.abs(x)/46),hot:0,persp:.5})}}
      if(k.line>0){post.set(s=>[(s-.5)*160,.01,0]);post.draw(c,{width:5,color:COL.lime,alpha:k.line,hot:.45,persp:.35})}}}}
