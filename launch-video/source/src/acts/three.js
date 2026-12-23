// Act three: the mind becomes the horse, and the three strokes of the 4 become its harness.
import {W,H,SCALE,look,fill,pass,OVER,PLUS,hdr,T} from '../core.js';
import {line,hudCam} from '../text.js';
import {cam,drift} from '../lib3d.js';
import {Beam} from '../prims.js';
import {COL,lerp,clamp,smooth,ease,map,hash} from '../util.js';
import {S,E,inside,vo,seg,sseg,BEAT} from '../time.js';
import {boxes,uiCam,plate,image,scrim} from '../ui.js';
import {STROKES} from '../glyph.js';
import {track} from '../speed.js';
import {say} from './one.js';

const LIME=COL.lime,INK=[0,0,0],NONE=/^$/;
/** A lime sun with a soft corona, in virtual pixels. */
const sunPass=pass(`varying vec2 v;uniform vec4 at;uniform float k;uniform vec3 col;void main(){vec2 p=(v-.5)*vec2(1920.,1080.)-at.xy;float d=length(p)-at.z;float w=1.6;float a=smoothstep(w,-w,d);float up=clamp((p.y+at.z)/(2.*at.z),0.,1.);vec3 c=mix(col*vec3(.62,.80,.35),col,smoothstep(0.,.75,up));float g=exp(-max(d,0.)/at.w);gl_FragColor=vec4((c*a+col*g*(1.-a)*.55)*k,a*k);}`,{at:{value:new T.Vector4},k:{value:1},col:{value:new T.Vector3(...LIME)}},OVER);
const sun=(x,y,r,halo,k=1)=>{if(k<=0||r<=0)return;sunPass.u.at.value.set(x,y,r,halo);sunPass.u.k.value=k;sunPass.draw(hdr)};

export async function three(X){
  const {horse,river,bolt,mind,flat,tower}=X,c=cam(28),c2=cam(34),c4=cam(26),rein=new Beam(24),beams=[new Beam(24),new Beam(4),new Beam(4)],run=track(),card=await image('/assets/horse_card.png');
  const F0=S('finale'),R0=S('run'),E0=S('end'),PXU=1080/(2*36*Math.tan(13*Math.PI/180)),v3=new T.Vector3;
  /** gallop phase: one stride per beat, footfall on the beat */
  const phase=t=>.62+(t-R0)/BEAT;
  const reinPts=(ph,sag=0,dz=.55)=>{const a=horse.joint('hand',ph),n=horse.joint('nose',ph),p=horse.joint('poll',ph),A=[a[0]+.02,a[1]-.02],B=[n[0]*.86+p[0]*.14-.02,n[1]*.86+p[1]*.14-.17];return s=>[lerp(A[0],B[0],s),lerp(A[1],B[1],s)-sag*4*s*(1-s),dz]};
  const px=(cc,p)=>{v3.set(...p).project(cc);return[v3.x*960,v3.y*540]};

  // ------------------------------------------------ a mind, a harness, a breath
  const ORB=[0,2.75,0];
  function drawFinale(t){
    const w=vo('We gave it a harness'),lr=vo('let it run'),lock=w.w(4)+.12,u=t-F0,born=ease.out3(seg(t,F0+.02,F0+.75)),held=ease.inOut4(seg(t,w.at-.12,lock)),go=ease.inOut3(seg(t,lr.at-.08,R0-.14)),late=t-lock,now=vo('Now').at,hum=late>0?.5+.5*Math.sin(late*7):0,h=drift(t,.10,2);
    look.bloom=.55+(late>0?.45*Math.exp(-late*3.2):0)+.2*go;look.vig=.38;look.exposure=1+(late>0?.45*Math.exp(-late*3.6):0)+.35*Math.exp(-Math.pow((t-now-.12)/.16,2));
    // the mind, drawn small enough to sit inside the 4
    const pulse=1+.05*Math.sin(u*2.6)+.16*Math.exp(-Math.pow((t-now-.12)/.14,2)),R=lerp(lerp(.05,2.05,born),.60,held)*pulse,ma=(1-sseg(t,lr.at-.02,lr.at+.42));
    c2.shot([h[0]*(1-held)+Math.sin(u*.3)*1.2*(1-held),h[1]*.4,16],[0,0,0]);
    if(ma>0)mind.draw(c2,{time:60+u*1.5,radius:R,grow:lerp(.35,1,born),alpha:clamp(u*2.6)*ma*lerp(1,.62,held),glow:lerp(.26,.55,held)*ma,glowR:lerp(.42,.20,held),scale:SCALE,width:lerp(1.25,.95,held)});
    // the horse unspools from it
    const ph=phase(t),k=go;c.shot([lerp(1.2,2.4,k),lerp(2.75,2.55,k),lerp(23,21.2,k)],ORB);
    if(t>lr.at-.12){const f=ease.inOut3(seg(t,lr.at-.10,R0-.06));horse.draw(c,{phase:ph,time:t,V:16,wild:lerp(.6,.35,f),rider:1,orb:[...ORB,1-f],scale:SCALE,gain:sseg(t,lr.at-.12,lr.at+.12)*lerp(.30,1,sseg(f,.05,.45)),dust:f>.9?1:0,solid:sseg(f,.82,1),etch:.05*f,reflect:f>.55?1:0,n:.42});run.draw(c,{time:t,grass:f*f,wind:f*f,posts:0,V:24})}
    // strokes of the 4: in from the dark, locked, then released into rein, ground and wire
    const st=[w.at-.05,w.w(1)+.02,w.w(3)+.02],PZ=ease.in2(seg(t,lock,lr.at))*.03+1;
    const targets=[()=>{const f=reinPts(ph,.10);return s=>px(c,f(1-s))},()=>{const y=px(c,[0,0,0])[1];return s=>[lerp(-1500,1500,s),y]},()=>{const x=lerp(120,-1700,ease.in3(go));return s=>[x,lerp(720,-720,s)]}];
    STROKES.forEach(([a,b],i)=>{const g=ease.out4(seg(t,st[i],st[i]+.40));if(g<=0)return;const over=lerp(9,0,ease.inOut4(seg(t,st[i]+.05,lock))),dx=b[0]-a[0],dy=b[1]-a[1],L=Math.hypot(dx,dy),ux=dx/L*over,uy=dy/L*over,to=go>0?targets[i]():null;
      beams[i].set(s=>{const p=[lerp(a[0]-ux,b[0]+ux,s)*PXU*PZ,lerp(a[1]-uy,b[1]+uy,s)*PXU*PZ];if(!to)return[p[0],p[1],0];const q=to(s);return[lerp(p[0],q[0],go),lerp(p[1],q[1],go),0]});
      beams[i].draw(hudCam,{width:lerp(11,[8,5,3][i],go),color:LIME.map(v=>v*(1+.25*hum)),to:g,hot:.6,alpha:i===2?1-sseg(go,.55,1):1,pulseN:late>0?1.5:0,pt:t*1.1})});
    if(late>0&&go<1)flat.draw((c4.shot([0,0,36/PZ],[0,0,0]),c4),{w:.10+.20*Math.exp(-late*5),a:.5*(1-sseg(go,0,.25)),color:LIME.map(v=>v*.9)});
    look.flash=.0;look.fade=0;
  }

  // ------------------------------------------------ let it run: everything we ever harnessed, one per beat
  const CUT=[0,1,2,3,4,5].map(b=>R0+b*BEAT);
  function drawRun(t){
    let i=0;while(i<5&&t>=CUT[i+1]-1e-6)i++;const u=t-CUT[i],k=u/BEAT,ph=phase(t),kick=Math.exp(-((t-R0+1e-6)%BEAT)*9),hit=Math.exp(-u*9);
    Object.assign(look,{bloom:.52+.10*kick,vig:.34,exposure:1+hit*.9,shakeY:Math.sin(t*61)*3.2*kick,shakeX:Math.cos(t*47)*2.2*kick});
    if(i===0){ // the horse: low, close, coming past us
      const h=drift(t*3,.05,4);c.shot([lerp(9.8,6.4,k)+h[0],lerp(.55,.85,k)+h[1],lerp(9.0,10.0,k)],[lerp(.9,.6,k),2.35,0],-.05+.02*k,lerp(40,38,k));
      run.draw(c,{time:t,posts:.55,line:1});horse.draw(c,{phase:ph,time:t,wild:.38,rider:1,scale:SCALE,gain:1.05,dust:1.9,maxw:4,n:.5});
      rein.set(reinPts(ph,.08+.05*Math.sin(ph*6.283)));rein.draw(c,{width:7,color:LIME,hot:.55,persp:.4})}
    else if(i===1){ // the hand and the bit
      c.shot([lerp(3.4,3.0,k),lerp(3.9,4.1,k),lerp(9.0,8.0,k)],[2.75,3.95,0],.035,34);look.bloom*=.85;run.draw(c,{time:t,grass:.4,wind:1.6,posts:.5});horse.draw(c,{phase:ph,time:t,wild:.30,rider:1,scale:SCALE,gain:.9,points:.42,size:1.5,etch:.16,threads:.20,dust:.6,maxw:5,n:.62});
      rein.set(reinPts(ph,.05));rein.draw(c,{width:9.5,color:LIME.map(v=>v*1.25),hot:.6,persp:.35,pulseN:1.2,pt:t*2})}
    else if(i===2){ // the river
      c2.shot([lerp(-10,-7.4,k),lerp(3.5,3.1,k),lerp(16,15,k)],[.9,2.5,0],.02);look.bloom*=.9;look.exposure*=.9;river.draw(c2,{time:40+u*1.6,scale:SCALE,wild:.55,tame:1,wheel:1,angle:-6-u*2.8,wheelY:2.9})}
    else if(i===3){ // the wire
      c2.shot([lerp(1.7,.9,k),lerp(2.3,3.0,k),lerp(14.5,17.5,k)],[0,lerp(3.9,4.4,k),0],0);bolt.draw(c2,{time:t,leader:1,after:9,morph:1,wire:1,pulse:1,city:2.5+u*46,cityA:2.3,scale:SCALE*1.2,sky:.6,wireW:8,amb:.03})}
    else if(i===4){ // and this
      const cc=uiCam({x:0,y:1150+u*3000,zoom:lerp(.27,.235,k),rx:1.10,rz:-.05+k*.03}),o={lit:.7+u*10.5,fog:1/30000};look.bloom=.34;look.vig=.28;look.film=.35;tower.floor(cc,{...o,alpha:1});tower.draw(cc,{...o,time:t*1.3,busy:.9,dark:1,hero:0})}
    else{ // all of it, together, against a lime sunrise
      const D=E0-CUT[5],s=u/D,rise=ease.out3(s*1.25),grow=ease.in3(seg(s,.44,.97)),r=lerp(lerp(120,300,rise),1650,grow),HY=-250;look.bloom=.34*(1-grow);look.vig=.30*(1-grow);look.film=.55*(1-grow);look.grain=lerp(.035,.012,grow);look.exposure=1+hit*.35;look.shakeX*=.5;look.shakeY*=.5*(1-grow);
      const sy=lerp(lerp(-430,60,rise),0,grow);sun(0,sy,r,lerp(150,330,s),1);ground(HY,1-seg(grow,.05,.6),r);
      const HD=[[-7.6,-15,.13],[8.6,-16,.55],[-14,-10,.72],[14.5,-9,.31],[-5.6,-5.5,.0],[5.6,-5,.44],[0,0,.2]];c.shot([lerp(-1.6,1.6,s),.62,lerp(30,26,ease.inOut3(s))],[0,lerp(4.95,4.4,s),0],0,34);
      run.draw(c,{time:t,grass:.9*(1-grow),wind:.35*(1-grow)});
      HD.forEach(([x,z,p],j)=>{const X=x+(s-.5)*3*(hash(j)-.3),front=j>3;horse.draw(c,{phase:ph+p,time:t+j*3,wild:.25,rider:1,scale:SCALE,off:[X,0,z],gain:1-grow,threads:front?.13:.08,points:front?.5:.3,dust:front?.8:.4,n:front?.30:.14,np:1,reflect:front?1:0,solid:1,sil:1,maxw:3,etch:0});
        const f=reinPts(ph+p,.08);rein.set(q=>{const a=f(q);return[a[0]+X,a[1],a[2]+z]});rein.draw(c,{width:4.6,color:LIME,hot:.5,persp:.6,alpha:1-grow})})}
  }
  const groundPass=pass(`varying vec2 v;uniform float y,k,r,t;uniform vec3 col;float h(float n){return fract(sin(n*127.1)*43758.5);}void main(){vec2 p=(v-.5)*vec2(1920.,1080.);float d=y-p.y;float a=smoothstep(-1.,1.,d)*k;float dep=max(d,0.);float row=floor(dep/(2.+dep*.05));float w=r*(.55+.45*h(row+floor(t*18.)))+40.;float gl=exp(-pow(p.x/w,2.)*2.2)*exp(-dep/95.)*(.25+.75*h(row*3.7+floor(t*24.)));vec3 c=vec3(.0035,.0045,.003)+col*gl*.55+col*exp(-dep/3.)*.35*exp(-pow(p.x/(r*1.6+200.),2.));gl_FragColor=vec4(c*a,a);}`,{y:{value:0},k:{value:1},r:{value:300},t:{value:0},col:{value:new T.Vector3(...LIME)}},OVER);
  const ground=(y,k,r)=>{if(k<=0)return;const u=groundPass.u;u.y.value=y;u.k.value=k;u.r.value=Math.min(r,900);u.t.value=(groundT);groundPass.draw(hdr)};let groundT=0;

  // ------------------------------------------------ the end card
  function drawEnd(t){
    const u=t-E0;Object.assign(look,{film:0,bloom:0,vig:0,grain:.010});fill(LIME);
    const size=286,o={size,weight:600,track:-.045,align:'left',color:INK,unit:'char'},full=line('4Harness',o),n4=line('4',o),x0=-full.width/2,cc=uiCam({zoom:lerp(1.035,1,ease.out4(u/1.6))*(1+u*.0022)}),y=66;
    // the numeral lands first, alone, then the name comes out from behind it
    const slide=ease.inOut4(seg(u,.44,1.04)),cx=lerp(-n4.width/2,x0,slide),k=1+.22*Math.exp(-u*16);n4.draw(cx*1-(k-1)*n4.width/2,y,9,0,{scale:k,rise:0,blurIn:0},cc);
    if(slide>0)full.draw(lerp(-n4.width/2,x0,slide),y,u-.56,0,{stag:.030,dur:.50,rise:0,blurIn:0,clip:[cx+n4.width*.985,1e6]},cc);
    say(t,'Take the reins',-150,{text:'Take the reins.',size:84,color:INK,hl:NONE,out:999,cam:cc});
    // and the first horse ever recorded runs through once more
    const g=t-98.15;if(g>0){const f=Math.floor(g*16.5)%11,s=.46,x=-1090+g*705;plate(card,x,-415,560*s,360*s,{uv:[(f%4)/4,1-(Math.floor(f/4)+1)/3,1/4,1/3]})}
  }
  return t=>{if(t<S('finale'))return false;const y=-448;
    if(inside(t,'finale')){drawFinale(t);say(t,'A mind',y,{out:86.62});say(t,'We gave it a harness',y,{out:88.42,hl:/harness/});say(t,'Now',y,{out:89.30,text:'Now'});say(t,'let it run',y,{out:90.52,text:'let it run.'})}
    else if(inside(t,'run')){groundT=t;drawRun(t)}else drawEnd(t);return true}
}
