import {T,gl,hdr,pass,OVER,PLUS} from './core.js';import {Beam} from './prims.js';import {COL,lerp,clamp,smooth,ease,rng} from './util.js';
/** The three strokes of the 4, in glyph units, in the order you write them. Rein, waterline, wire. */
export const OX=-4.3,OY=-5.4;
export const STROKES=[[[5.43,10],[.21,3.2]],[[0,3.2],[9,3.2]],[[6.2,10],[6.2,0]]].map(s=>s.map(([x,y])=>[x+OX,y+OY]));
const POLY=[[5,0],[7.4,0],[7.4,2.1],[9,2.1],[9,4.3],[7.4,4.3],[7.4,10],[4.3,10],[0,4.4],[0,2.1],[5,2.1]].map(p=>[p[0]+OX,p[1]+OY]),HOLE=[[5,4.3],[5,8],[2.2,4.3]].map(p=>[p[0]+OX,p[1]+OY]);
/** Flat 4 whose fill grows outward from the three centre lines. */
export function flat4(){const seg=(a,b)=>`sg(p,vec2(${a.map(v=>v.toFixed(3))}),vec2(${b.map(v=>v.toFixed(3))}))`,poly=(P,n)=>`float ${n}(vec2 p){float d=1e9,s=1.;vec2 v[${P.length}]=vec2[${P.length}](${P.map(q=>`vec2(${q.map(v=>v.toFixed(3))})`)});for(int i=0,j=${P.length-1};i<${P.length};j=i,i++){vec2 e=v[j]-v[i],w=p-v[i],b=w-e*clamp(dot(w,e)/dot(e,e),0.,1.);d=min(d,dot(b,b));bvec3 c=bvec3(p.y>=v[i].y,p.y<v[j].y,e.x*w.y>e.y*w.x);if(all(c)||all(not(c)))s*=-1.;}return s*sqrt(d);}`;
  const g=new T.PlaneGeometry(40,24),u={w:{value:.1},color:{value:new T.Vector3(...COL.lime)},alpha:{value:1}};const m=new T.Mesh(g,new T.ShaderMaterial({uniforms:u,...OVER,vertexShader:'varying vec2 p;void main(){p=position.xy;gl_Position=projectionMatrix*modelViewMatrix*vec4(position,1.);}',
    fragmentShader:`varying vec2 p;uniform float w,alpha;uniform vec3 color;float sg(vec2 p,vec2 a,vec2 b){vec2 q=p-a,e=b-a;return length(q-e*clamp(dot(q,e)/dot(e,e),0.,1.));}${poly(POLY,'outer')}${poly(HOLE,'inner')}
     void main(){float d=max(outer(p),-inner(p));float l=min(min(${seg(...STROKES[0])},${seg(...STROKES[1])}),${seg(...STROKES[2])})-w;float s=max(d,l),f=fwidth(p.x)*.8;float a=smoothstep(f,-f,s)*alpha;gl_FragColor=vec4(color*a,a);}`}));m.frustumCulled=false;const sc=new T.Scene();sc.add(m);
  return{m,draw(c,o={}){u.w.value=o.w??3;u.alpha.value=o.a??1;u.color.value.set(...(o.color||COL.lime));gl.setRenderTarget(hdr);gl.render(sc,c)}}}
export function glass4(){
  const scene=new T.Scene(),room=new T.Scene();room.background=new T.Color(.012,.012,.012);
  const box=(x,y,z,w,h,c,p)=>{const m=new T.Mesh(new T.PlaneGeometry(w,h),new T.MeshBasicMaterial({color:new T.Color(...c).multiplyScalar(p),side:T.DoubleSide}));m.position.set(x,y,z);m.lookAt(0,0,0);room.add(m)};const WH=[1,1,1];
  box(-9,5,7,2.2,13,WH,9);box(2,11,3,14,3,WH,7);box(11,1,4,1.4,14,WH,8);box(-3,-10,5,13,1.6,COL.lime,6);box(5,3,12,1,9,WH,3);box(0,2,-12,12,7,WH,2);box(-7,7,15,7,5,WH,5);box(9,-1,14,1.1,16,WH,14);box(-15,-3,9,2,12,WH,5);box(4,13,9,9,2,WH,9);
  const pm=new T.PMREMGenerator(gl);scene.environment=pm.fromScene(room,.012).texture;const rig=new T.Group();scene.add(rig);
  const sh=new T.Shape(POLY.map(p=>new T.Vector2(...p)));sh.holes.push(new T.Path(HOLE.map(p=>new T.Vector2(...p))));
  const geo=new T.ExtrudeGeometry(sh,{depth:2.3,bevelEnabled:true,bevelThickness:.2,bevelSize:.16,bevelOffset:-.08,bevelSegments:10});geo.translate(0,0,-1.15);
  const mat=new T.MeshPhysicalMaterial({color:0x030303,roughness:.12,metalness:.25,clearcoat:1,clearcoatRoughness:.03});scene.environmentIntensity=1.6;const four=new T.Mesh(geo,mat);rig.add(four);
  const Y=new T.Vector3(0,1,0),A=-.62;let seed=7;const rnd=()=>(seed=(seed*16807)%2147483647)/2147483647,r=a=>(rnd()*2-1)*a,hole=new T.Vector3(-.1,-.05,0).applyAxisAngle(Y,A),dir=new T.Vector3(0,0,-1).applyAxisAngle(Y,A);
  const lines=new T.Group(),curves=[],tm=new T.MeshStandardMaterial({color:0x2c2c2c,roughness:.5});rig.add(lines);
  for(let i=0;i<64;i++){const jx=r(.42),jy=r(.36),y=-4.6+r(4.2),pts=[new T.Vector3(-40,y+r(3),r(6))];for(let k=0;k<7;k++){const t=k/7,a=2.5*(1-t*.45);pts.push(new T.Vector3(-31+k*3.75,y*(1-t*t*.55)+r(a),3+t*2+r(a)))}pts.push(hole.clone().addScaledVector(dir,-3.2).add(new T.Vector3(jx*1.5,jy*1.5-.2,0)),hole.clone().addScaledVector(dir,-1.1).add(new T.Vector3(jx,jy,0)),hole.clone().addScaledVector(dir,1.2).add(new T.Vector3(jx*.3,jy*.3,0)));
    const c=new T.CatmullRomCurve3(pts,false,'centripetal');c.arcLengthDivisions=300;curves.push(c);const g=new T.TubeGeometry(c,200,.02+rnd()*.034,6);const m=new T.Mesh(g,tm);m.userData.n=g.index.count;lines.add(m)}
  const out=new T.CatmullRomCurve3([hole.clone().addScaledVector(dir,.6),hole.clone().addScaledVector(dir,2.6),hole.clone().addScaledVector(dir,5).add(new T.Vector3(1.5,0,1)),new T.Vector3(13,0,-3.4),new T.Vector3(48,0,-3.4)],false,'centripetal');
  const lime=new T.MeshBasicMaterial({color:new T.Color(...COL.rail)}),og=new T.TubeGeometry(out,200,.2,20),om=new T.Mesh(og,lime);rig.add(om);
  const N=110,ball=new T.SphereGeometry(1,16,12),beads=new T.InstancedMesh(ball,new T.MeshStandardMaterial({color:0x000000,roughness:.3}),N);beads.frustumCulled=false;rig.add(beads);const run=Array.from({length:N},(_,i)=>({c:curves[i%curves.length],o:rnd(),s:.03+rnd()*.07,z:.08+rnd()*.09}));
  const M4=new T.Matrix4,v=new T.Vector3,q=new T.Quaternion,s=new T.Vector3;
  const shadow=pass(`varying vec2 v;uniform vec4 at;uniform float k;void main(){vec2 p=((v-.5)*vec2(1920.,1080.)-at.xy)/at.zw;float d=dot(p,p);float a=k*exp(-d*2.2);gl_FragColor=vec4(vec3(0.),a);}`,{at:{value:new T.Vector4(0,-300,400,60)},k:{value:.2}},{...OVER});
  return{scene,rig,four,draw(c,o={}){const k={t:0,yaw:A,pitch:0,x:0,y:0,s:1,lines:1,out:1,beads:1,shadow:0,...o};rig.position.set(k.x,k.y,0);rig.scale.setScalar(k.s);rig.rotation.set(k.pitch,0,0);four.rotation.y=k.yaw;
      lines.visible=k.lines>0;for(const m of lines.children)m.geometry.setDrawRange(0,Math.floor(m.userData.n*clamp(k.lines)/3)*3);om.visible=k.out>0;og.setDrawRange(0,Math.floor(og.index.count*clamp(k.out)/3)*3);beads.visible=k.beads>0&&k.lines>=1;
      if(beads.visible){for(let i=0;i<N;i++){const b=run[i];b.c.getPointAt((b.o+k.t*b.s)%1,v);beads.setMatrixAt(i,M4.compose(v,q,s.setScalar(b.z*k.beads)))}beads.instanceMatrix.needsUpdate=true}
      if(k.shadow>0){shadow.u.k.value=k.shadow;if(k.sh)shadow.u.at.value.set(...k.sh);shadow.draw(hdr)}
      gl.setRenderTarget(hdr);gl.clearDepth();gl.render(scene,c)}}}
/** Warm white studio backdrop. */
export const paper=(()=>{const p=pass(`varying vec2 v;uniform float k,floorY;uniform vec3 tint;void main(){vec2 d=(v-vec2(.5,.56))*vec2(1.5,1.15);float r=dot(d,d);vec3 c=mix(vec3(1.),vec3(.835,.85,.805),smoothstep(.05,1.05,r)*k);c=mix(c,c*vec3(.93,.94,.91),smoothstep(floorY+.02,floorY-.25,v.y)*.6*k);gl_FragColor=vec4(c*tint,1.);}`,{k:{value:1},floorY:{value:.3},tint:{value:new T.Vector3(1,1,1)}});return(k=1,fy=.3)=>{p.u.k.value=k;p.u.floorY.value=fy;p.draw(hdr)}})();
export function strokes(){const B=STROKES.map(()=>new Beam(4));/** z offsets and overshoot turn three far-apart lines into one numeral only from the right viewpoint */
  return(c,o)=>STROKES.forEach(([a,b],i)=>{const g=o.grow[i];if(g<=0)return;const e=o.over[i],z=o.z[i],dx=b[0]-a[0],dy=b[1]-a[1],L=Math.hypot(dx,dy),ux=dx/L*e,uy=dy/L*e,cz=o.camZ,k=(cz-z)/cz;/* scale by depth so the lines line up exactly from (0,0,camZ) */
    B[i].set(s=>[lerp(a[0]-ux,b[0]+ux,s)*k,lerp(a[1]-uy,b[1]+uy,s)*k,z]);B[i].draw(c,{width:o.w??7,color:o.color||COL.lime,to:g,alpha:o.a??1,hot:o.hot??.5,pulseN:o.pulse?1.5:0,pt:o.pt||0})})}
