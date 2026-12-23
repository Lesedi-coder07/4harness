// Act one: three powers, three harnesses, and the one we forgot.
import {W,H,SCALE,look,fill,pass,PLUS,hdr,T} from '../core.js';import {line,hudCam} from '../text.js';import {cam,drift} from '../lib3d.js';import {Beam} from '../prims.js';import {COL,lerp,clamp,smooth,ease,map,hash} from '../util.js';import {S,E,inside,vo,seg,sseg,BEAT} from '../time.js';import {boxes,uiCam,scrim} from '../ui.js';import {STROKES} from '../glyph.js';
const LIME=COL.lime,HL={hl:/reins|wheel\.|wire|harness|fourth/,hlCol:[.78,1,.16]};
/** Caption synced to the voice, word by word. */
export function say(t,q,y,o={}){const v=vo(q),l=line(o.text||v.text.replace('…',''),{size:o.size||92,times:o.times||v.times,...HL,...(o.color?{color:o.color}:{}),...(o.hl?{hl:o.hl}:{}),...(o.hlCol?{hlCol:o.hlCol}:{})});const t0=v.at-.06,t1=o.out??v.end+.75;l.draw(o.x||0,y,t-t0,t-t1,{dur:.55,rise:22,drop:-14,blurIn:16,blurOut:14,alpha:o.a??1,glow:o.glow??.0,...(o.d||{})},o.cam||hudCam)}
const DIAG=Math.atan2(6.8,5.22);
// light that breaks out of the 4 and takes the whole frame with it
const burst=pass(`uniform float a,r;varying vec2 v;void main(){float d=length((v-vec2(.5,.51))*vec2(1.5,1.));gl_FragColor=vec4(vec3(1.,1.,.90)*a*exp(-pow(d/max(r,1e-3),1.25)),1.);}`,{a:{value:0},r:{value:1}},{...PLUS});
export function one(X){const{horse,river,bolt,mind,corridor,rings,tower,strokes,flat}=X,c=cam(28),c2=cam(34),c3=cam(50),c4=cam(26),rein=new Beam(24),beam=new Beam(4);
  // ---- horse. Phase slows as the camera falls into the rein.
  const SLOW=3.62,phaseA=t=>{const r=.75,p0=.30;if(t<SLOW)return p0+r*t;const d=t-SLOW,k=.26;return p0+r*SLOW+.10*d+(r-.10)*k*(1-Math.exp(-d/k))};
  function reinPts(ph,sag){const a=horse.joint('hand',ph),n=horse.joint('nose',ph),p=horse.joint('poll',ph),b=[n[0]*.86+p[0]*.14-.02,n[1]*.86+p[1]*.14-.17];return{a:[a[0]+.02,a[1]-.02],b,f:s=>[lerp(a[0]+.02,b[0],s),lerp(a[1]-.02,b[1],s)-sag*4*s*(1-s),.55]}}
  function drawHorse(t){const ph=phaseA(t),tame=sseg(t,3.36,3.95),snap=seg(t,3.36,3.50),dive=ease.inOut4(seg(t,3.62,5.0)),r=reinPts(ph,.30*(1-ease.spring(t-3.40,3.2,.35))*(t>3.36?1:0)+.0);
      const mid=[(r.a[0]+r.b[0])/2,(r.a[1]+r.b[1])/2],ang=Math.atan2(r.b[1]-r.a[1],r.b[0]-r.a[0]),push=smooth(t/3.6),h=drift(t,.05,1);
      const pos=[lerp(lerp(2.6,1.9,push),mid[0],dive)+h[0]*(1-dive),lerp(lerp(2.0,2.5,push),mid[1],dive)+h[1]*(1-dive),lerp(lerp(25.5,20.5,push),1.9,dive)],tg=[lerp(lerp(.2,.1,push),mid[0],dive),lerp(2.75,mid[1],dive),lerp(0,.55,dive)];
      c.shot(pos,tg,(DIAG-ang)*dive);const fadeW=1-sseg(t,4.72,5.02);look.bloom=.5;look.vig=.32;look.flash=.0;look.exposure=lerp(1,1.05,push);
      const rid=sseg(t,2.92,3.42);if(fadeW>0)horse.draw(c,{phase:ph,time:t,wild:lerp(1,.0,tame),rider:rid,scatter:1-ease.out3(seg(t,2.92,3.55)),scale:SCALE,gain:fadeW,dust:1-tame*.4,maxw:lerp(3,5,dive),n:lerp(.42,.30,dive)});
      if(snap>0){rein.set(r.f);const fl=Math.exp(-(t-3.44)*7)*(t>3.44?1:0);const w=lerp(6.5,9,dive)+fl*16;if(t<5.02)rein.draw(c,{width:w,color:LIME.map(v=>v*(1+fl*2.4)),to:ease.out3(snap),hot:.6,alpha:1-sseg(t,4.85,5.02)})}
      if(t>4.78){const L=1500,a=sseg(t,4.78,4.98),vib=Math.sin(t*92)*9*Math.exp(-(t-4.9)*7)*(t>4.9?1:0);diag(a,vib,t)}}
  function diag(a,vib,t){const L=1500;beam.set(s=>[Math.cos(DIAG)*(s*2-1)*L-Math.sin(DIAG)*vib,Math.sin(DIAG)*(s*2-1)*L+Math.cos(DIAG)*vib,0]);beam.draw(hudCam,{width:10,color:LIME,alpha:a,hot:.55,pulseN:1.2,pt:t*1.6})}
  // ---- river
  const R0=S('river');function drawRiver(t){const u=t-R0,wIn=S('river')+2.06,wT=ease.spring(t-wIn,1.25,.62),tame=sseg(t,wIn+.28,wIn+1.05),col=ease.inOut3(seg(t,8.33,8.95)),tilt=ease.inOut3(seg(t,8.90,9.33)),k=ease.inOut3(seg(t,R0+.7,8.35)),h=drift(t*1.6,.10*(1-tame),3);
      const P=[lerp(-15,-1.5,k),lerp(2.5,3.3,k),lerp(10.5,20.5,k)],G=[lerp(2,0,k),lerp(1.5,2.3,k),lerp(-3,0,k)];const mix=(a,b,q)=>a.map((v,i)=>lerp(v,b[i],q));const side=mix(P,[0,1.6,24],col),sg=mix(G,[0,0,0],col);c2.shot(mix(side,[0,2.4,24],tilt).map((v,i)=>v+(i<2?h[i]*(1-col):0)),mix(sg,[0,6.4,0],tilt),lerp(.07,0,k));
      look.bloom=.42;look.vig=.36;look.shakeX=h[0]*30*(1-k);look.exposure=.74;
      river.draw(c2,{time:6+u*1.55,scale:SCALE,tame,collapse:col,wild:lerp(1.08,.6,tame),flow:1,wheel:seg(t,wIn-.32,wIn+.18),wheelY:lerp(13,2.7,wT),angle:-u*1.35,wheelA:1-sseg(t,8.62,9.02),line:sseg(t,8.66,8.95),lineW:7,alpha:1-sseg(t,8.80,9.05)});
      const L0=t-9.10;if(L0>0){bolt.draw(c2,{time:t,sky:.7*seg(L0,0,.2),leader:ease.in2(seg(L0,0,.225))*1.02,scale:SCALE})}}
  // ---- lightning
  const B0=S('bolt');function drawBolt(t){const u=t-B0,mT=vo('We gave it a wire').w(4)-.22,mor=seg(t,mT,mT+.34),wire=sseg(t,mT+.26,mT+.42),cit=(t-mT-.30)*21,pull=ease.inOut3(seg(t,mT-.2,mT+1.0)),pin=ease.in4(seg(t,B0+3.28,B0+4.0));const h=drift(t*2,.06*Math.exp(-u*1.2),1);
      c2.shot([h[0],lerp(lerp(2.4,3.6,pull),4.4,pin),lerp(lerp(24,29,pull),3.2,pin)],[0,lerp(lerp(6.4,5.6,pull),4.4,pin),0]);const F=bolt.flash(u);look.bloom=.55+F*.25;look.vig=.3;look.flash=.96*Math.exp(-Math.pow(u/.055,2));look.shakeX=Math.sin(u*70)*9*Math.exp(-u*7);look.shakeY=Math.cos(u*83)*9*Math.exp(-u*7);look.ca=.004*Math.exp(-u*5);
      const sec=t-10.62;bolt.draw(c2,{time:t,leader:1,after:sec>0&&sec<.5?Math.min(u,99)*.0+sec+.02:u,second:sec>0?bolt.flash(sec)*.9:0,morph:mor,wire,pulse:1,city:cit>0?cit:0,cityA:1-pin,scale:SCALE,sky:(1-pin)*lerp(1,.55,wire),wireW:lerp(5.5,9,pin),amb:.02})}
  // ---- the mind
  const M0=S('mind');function drawMind(t){const u=t-M0,open=ease.out4(seg(t,M0+.55,M0+2.6)),enter=18.45,eat=sseg(t,enter+.1,enter+.85),burst=ease.in4(seg(t,19.15,20.0)),h=drift(t,.12,2);
      const zz=lerp(17.5,14.2,smooth(u/6));c2.shot([h[0]+Math.sin(u*.16)*1.4,h[1]*.5-.9,lerp(zz,.4,burst)],[0,lerp(-1.15,0,burst),0],u*.012);look.bloom=.55+.25*eat;look.vig=.4;look.exposure=1+.25*eat+burst*.8;look.ca=.006*burst;
      const retract=ease.inOut3(seg(t,M0+.02,M0+.5));if(retract<1){const y=lerp(700,0,retract);beam.set(s=>[0,lerp(-y,y,s)+62*0,0]);beam.draw(hudCam,{width:9,color:LIME.map((v,i)=>lerp(v,1,retract)),hot:.6})}
      const sp=seg(t,M0+.35,M0+.62);if(sp>0){const flare=1+1.6*Math.exp(-Math.abs(t-enter-.55)*7)*eat;mind.draw(c2,{time:4+u*(1+.5*eat),radius:lerp(.03,2.2,open)*(1+.10*Math.sin(u*2.4)*.35)*lerp(1,1.22,eat),grow:lerp(.35,1,open),alpha:(.55+.45*sp)*flare,reach:burst*1.3+eat*.05,glow:lerp(1.1,.20,open)*flare,glowR:lerp(.16,.42,open),at:[0,lerp(0,.07,sseg(t,M0+.3,M0+1.5))*(1-burst)],scale:SCALE})}
      // the password
      const p0=16.55,box=ease.out4(seg(t,p0,p0+.45)),gone=sseg(t,enter+.02,enter+.30);if(t>p0&&t<19.6){const b=boxes(),y=-262,w=560*lerp(.6,1,box);const al=box*(1-gone);b.add(0,y,w,84,{r:20,col:[.03,.035,.028],a:.86*al});b.add(0,y,w,84,{r:20,line:2,col:[.55,.62,.50],a:al*(t>enter-.05?1:.75)});const n=Math.floor(map(t,16.95,18.12,0,12.99));for(let i=0;i<12;i++){if(i>=n)continue;const born=16.95+i*(1.17/12.99),pop=ease.spring(t-born,4,.55),g=clamp((t-enter-.05-i*.030)/.42),e=ease.in3(g),x0=(i-5.5)*37,x=lerp(x0,0,e),yy=lerp(y,75,e)+Math.sin(e*Math.PI)*(60+(i%3)*26)*(i%2?1:-1)*.5;if(g<1)b.add(x,yy,17*pop*(1-.55*e),17*pop*(1-.55*e),{r:20,col:[1,1,1],glow:e*3,a:1})}
        if(t<enter&&(t*1.9%1<.55||n>0&&t<18.2))b.add((n-6)*37+ -2,y,3,40,{col:LIME,a:box});b.draw()}}
  // ---- inside the company
  function drawInside(t){const I=S('inside');if(t<I+2){const u=t-I,z=-lerp(0,54,ease.inOut3(u/2.25)*.55+u/2*.45),h=drift(t*2,.10,5);c3.shot([.7*Math.sin(u*1.3)+h[0],.35+h[1],z+9],[-.5*Math.sin(u*1.1),.0,z-20],.16*Math.sin(u*1.4)-.05);look.bloom=.55;look.vig=.42;look.ca=.003+.008*Math.exp(-u*6);look.exposure=1+1.2*Math.exp(-u*7);corridor.draw(c3,{head:z-3,time:2+u*1.5});return}
    if(t<I+4){const u=t-I-2,k=ease.out4(u/.9),pull=ease.in3(seg(u,1.35,2.0));c2.shot([Math.sin(u*.35)*2.2,.9-u*.35,lerp(18,14.6,smooth(u/2))],[0,-.55,0],-.05+u*.04);look.bloom=.5;look.vig=.42;look.exposure=1+Math.exp(-u*8)*.8;mind.draw(c2,{time:30+u*1.4,radius:2.0*(1+.12*pull),alpha:.72+pull*.8,at:[0,.04],scale:SCALE,glow:.2+.5*pull});
      const q=[[3.0,.23,.05,.34,.16],[3.9,.26,-.055,-.40,-.44],[4.9,.26,.045,.14,.62],[5.8,.25,-.035,.52,-.10]];rings.draw(c2,{items:q.map(([R,h,s,rx,rz],i)=>({R:R*lerp(2.1,1,ease.out4((u-.02-i*.05)/.8))*lerp(1,.52,pull),h:h*lerp(1,.6,pull),spin:u*s*(1+pull*3)+i*.2,rx:rx+u*.05*(i%2?1:-1),rz:rz+u*.03,a:clamp((u-i*.04)/.25)*(1-ease.in4(seg(u,1.7,2.0)))}))});return}
    // the tower at night
    const D=S('dark'),u=t-I-4,go=ease.inOut3(seg(u,0,3.6)),zoom=Math.exp(lerp(Math.log(1.02),Math.log(.175),go)),off=sseg(t,26.45,27.75);look.bloom=.45;look.vig=.45;look.film=1;look.exposure=1.55;look.grain=.045;
    const cc=uiCam({x:1088*0+lerp(-120,0,go),y:lerp(60,0,go),zoom,ry:lerp(-.42,-.10,go),rx:lerp(.10,.03,go),rz:lerp(-.03,0,go)});tower.draw(cc,{time:3+u*1.7,busy:1-off,dark:1-ease.in2(seg(t,26.9,28.0)),hero:0,lead:.10+.96*seg(u,0,2.35)});
    if(t>I+4.15&&t<26.2){const a=1-sseg(t,25.75,26.05);const b=boxes();b.add(0,392,250,56,{r:28,soft:44,col:[.003,.004,.003],a:.94*sseg(t,I+4.15,I+4.45)*a});b.draw();line('03:12 AM',{font:'mono',size:40,weight:500,unit:'char',track:0}).draw(0,392,t-(I+4.2),t-25.8,{stag:.03,dur:.3,alpha:.82*a})}
    // the last window anyone could have looked through
    if(t>26.7&&t<29.0){const b=boxes(),a=sseg(t,26.75,27.1)*(1-seg(t,28.62,28.68)),cmd='$ terraform destroy -auto-approve',n=Math.floor(map(t,27.05,28.15,0,cmd.length)),y=-150;if(n>0)line(cmd.slice(0,n),{font:'mono',size:34,weight:500,unit:'line',track:0,align:'left',color:[.62,.70,.58]}).draw(-342,y,9,0,{alpha:a});b.add(-342+n*20.4+12,y,14,34,{col:[.8,.9,.75],a:a*(t*2.4%1<.6?1:.15)});b.draw()}}
  // ---- questions
  const QS=[['What did it touch?',0],['Who approved this?',1],['Where did the data go?',2],['Can you prove it?',3]];
  function drawQuestions(t){const q0=S('questions'),u=t-q0,i=Math.min(3,Math.floor(u/BEAT+1e-6)),v=u-i*BEAT,inv=i%2;Object.assign(look,{film:0,bloom:0,vig:0,grain:.02});if(inv)fill([1,1,1]);const cut=i===3&&v>1.18;if(cut){fill([0,0,0]);return}line(QS[i][0],{size:158,unit:'line',color:inv?[0,0,0]:[1,1,1]}).draw(0,0,9,0,{scale:1.045-.045*ease.out4(v/.5)+v*.012})}
  // ---- two choices
  function drawChoice(t){Object.assign(look,{film:0,bloom:.0,vig:.0,grain:.03});const v=vo('So the biggest'),t1=35.72,o={size:104,color:[1,1,1]};
    if(t<S('blind')){line('So the biggest companies on earth',{...o,times:v.times.slice(0,6)}).draw(0,66,t-v.at+.05,t-t1,{dur:.6,blurIn:18});line('get two choices.',{...o,times:v.times.slice(6).map(x=>x)}).draw(0,-66,t-v.at+.05,t-t1,{dur:.6,blurIn:18});return}
    if(t<S('behind')){const f=vo('Fly blind'),k=ease.in3(seg(t,f.w(1)+.12,f.end+.42));line('Fly blind.',{size:280,times:f.times}).draw(0,0,t-f.at+.05,t-f.end+.02,{dur:.42,blurIn:30,blurOut:90,drop:0,stagO:.03,scale:1+k*.10});
      // the lights go out from the edges in
      if(k>0){const b=boxes();for(let i=0;i<9;i++)b.add(0,0,2600-(i*150+k*900),1500-(i*90+k*560),{line:260,r:300,soft:140,col:[0,0,0],a:k*.55});b.draw()}return}
    const f=vo('Or fall behind'),k=ease.in3(seg(t,f.w(1)+.1,f.end+.9)),u=t-f.at,b=boxes(),R=(n)=>hash(n);look.bloom=.25;
    for(let i=0;i<150;i++){const a=R(i)*6.283,sp=1.2+R(i+500)*2.2,z=((R(i+900)*3-u*sp)%3+3)%3+.05,rr=260+R(i+300)*900,x=Math.cos(a)*rr/z*.55,y=Math.sin(a)*rr/z*.42,len=170*sp/z/z*.30,al=clamp(u*1.6)*clamp((3-z)*.8)*.75*k;if(Math.abs(x)>1300||al<=0)continue;b.add(x,y,Math.min(len,900),2.2/Math.sqrt(z),{r:2,rot:Math.atan2(y,x),col:[.9,1,.86],a:al})}b.draw();
    line('Or fall behind.',{size:280,times:f.times}).draw(0,0,u+.05,0,{dur:.42,blurIn:30,scale:lerp(1,.11,k),alpha:1-sseg(t,f.end+.45,39.75)})}
  // ---- three strokes
  function drawThree(t){const T0=S('three'),v=vo('Three times, we met'),w=vo('Three times, we built'),f=vo('This');
    if(t<43.52){const cuts=[T0,v.w(2)-.02,v.w(6)+.0],i=t<cuts[1]?0:t<cuts[2]?1:2,u=t-cuts[i];
      if(i===0){const ph=t*1.25;c.shot([3.6-u*1.2,2.9,12.5+u],[1.4,3.0,0],.03);look.bloom=.5;look.vig=.3;look.exposure=1+Math.exp(-u*9)*.9;horse.draw(c,{phase:ph,time:t,wild:1.15,scale:SCALE,n:.42})}
      else if(i===1){c2.shot([-10.8+u*2.4,3.55-u*.2,14],[3,1.35,-3],.05);look.bloom=.42;look.vig=.36;look.exposure=.80+Math.exp(-u*9)*.5;river.draw(c2,{time:30.6+u*1.5,scale:SCALE,wild:1.1})}
      else{const bT=u-.02;c2.shot([0,2.4,24-u],[0,6.4,0]);look.bloom=.55;look.exposure=1+2.6*Math.exp(-u*24);look.shakeX=Math.sin(u*70)*8*Math.exp(-u*7);const a2=v.w(7)-cuts[2]+.1;bolt.draw(c2,{time:t,leader:1,calm:1,after:u>a2?u-a2+.01:u,second:u>a2?bolt.flash(u-a2,1)*.8:0,scale:SCALE,amb:.02})}
      return}
    // the camera has been looking from the wrong place all along
    const al=ease.inOut4(seg(t,S('three')+4.6,f.w(3)+.14)),st=[w.at-.05,w.w(2)+.05,w.w(6)-.12],grow=st.map(s=>ease.out4(seg(t,s,s+.42))),snap=ease.spring(t-f.w(3)-.10,2.4,.5)*(t>f.w(3)+.10?1:0),over=[0,1,2].map(i=>lerp(34,0,ease.inOut4(seg(t,f.at+.35,f.w(3)+.14)))),a=lerp(.86,0,al),R=36,late=t-f.w(3)-.1,hum=.5+.5*Math.sin(late*7);
    const push=ease.in3(seg(t,f.end+.2,S('reveal'))),Z=lerp(R,33.2,push);c4.shot([Math.sin(a)*Z,Math.sin(a*.62)*10,Math.cos(a)*Z],[0,0,0],a*.10);look.bloom=.55+(late>0?.5*Math.exp(-late*3.2):0);look.vig=.35;look.exposure=1+(late>0?.55*Math.exp(-late*3.5):0);
    const fin=ease.in4(seg(t,S('reveal')-.52,S('reveal')));strokes(c4,{grow,over,z:[-13,5,14].map(z=>z*lerp(1,.0,sseg(t,f.end,f.end+.6))),camZ:36,w:lerp(8.5,11,Math.min(1,late>0?1:0)),color:LIME.map(v=>v*(1+.25*hum*(late>0?1:0))),pulse:late>0,pt:t*1.1,hot:.6,a:1});
    if(late>0)flat.draw(c4,{w:lerp(.10,2.4,fin),a:lerp(.55,1,fin),color:LIME.map((v,i)=>lerp(v*.9,1.4,fin))});const bk=seg(t,S('reveal')-.46,S('reveal'));if(bk>0){burst.u.a.value=lerp(0,11,ease.in3(bk));burst.u.r.value=lerp(.07,2.8,ease.in4(bk));burst.draw(hdr)}look.flash=ease.in2(seg(t,S('reveal')-.05,S('reveal')))}
  /** scenes, then words on top */
  return t=>{const y=-398;
    if(inside(t,'horse')){drawHorse(t);say(t,'The horse',y,{out:2.45});say(t,'We gave it reins',y,{out:4.35})}
    else if(inside(t,'river')){drawRiver(t);scrim(.82*(1-sseg(t,8.5,9.0)),.46);say(t,'The river',y,{out:6.95});say(t,'We gave it a wheel',y,{out:8.62})}
    else if(inside(t,'bolt')){drawBolt(t);say(t,'Lightning',y,{out:11.0});say(t,'We gave it a wire',y,{out:12.72})}
    else if(inside(t,'mind')){drawMind(t);say(t,'Then we made',y,{out:16.25,text:'Then we made a mind.'});say(t,'and gave it our',y,{out:18.95,text:'And gave it our passwords.'})}
    else if(t>=S('inside')&&t<S('questions')){drawInside(t);if(t<26.1)scrim((t<S("inside")+4?.74:.90)*(1-sseg(t,25.7,26.1)),.34);say(t,'It reads',y,{out:21.78,d:{dur:.4}});say(t,'It holds',y,{out:23.78,d:{dur:.4}});say(t,'It works',y,{out:25.72,d:{dur:.4}});say(t,'And no one',t<26.2?y:0,{out:28.42,size:104,a:lerp(1,.34,sseg(t,27.0,28.2))})}
    else if(inside(t,'questions'))drawQuestions(t);
    else if(t>=S('choice')&&t<S('three'))drawChoice(t);
    else if(t>=S('three')&&t<S('reveal')){drawThree(t);if(t<43.6){scrim(.84,.42);say(t,'Three times, we met',-370,{text:'Three times, we met a power greater than our own.',size:76,out:43.36})}else{say(t,'Three times, we built',y,{size:84,out:46.25});say(t,'This',-452,{text:'This is the fourth.',size:92,out:49.0})}}
    else return false;return true}
}
