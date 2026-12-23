// Act two: the harness. White, exact, and mostly the real app.
import {W,H,SCALE,look,fill,pass,OVER,hdr,T} from '../core.js';
import {line,hudCam} from '../text.js';
import {cam,drift} from '../lib3d.js';
import {Beam} from '../prims.js';
import {COL,lerp,clamp,smooth,ease,map,hash} from '../util.js';
import {S,E,inside,vo,seg,sseg,BEAT} from '../time.js';
import {boxes,uiCam,plate,image,json,Win,cursor} from '../ui.js';
import {paper} from '../glyph.js';
import {roundRect,glassWall} from '../board.js';
import {say} from './one.js';

const LIME=COL.lime,INK=[0,0,0],Y=-452,NONE=/^$/;
const clean=(o={})=>Object.assign(look,{film:0,bloom:0,vig:.05,grain:.012,...o});
const mono=(size,o={})=>({size,font:'mono',weight:500,unit:'line',align:'left',track:0,...o});
const shade=pass('varying vec2 v;uniform float k,h;uniform vec3 c;void main(){float a=k*smoothstep(h,h*.35,v.y);gl_FragColor=vec4(c*a,a);}',{k:{value:1},h:{value:.3},c:{value:new T.Vector3(1,1,1)}},OVER);
/** Fades the bottom of the frame to a flat colour so a line of type can sit on it. */
const floorFade=(c=[1,1,1],h=.27,k=1)=>{if(k<=0)return;shade.u.c.value.set(...c);shade.u.h.value=h;shade.u.k.value=k;shade.draw(hdr)};
const cap=(t,q,o={})=>say(t,q,o.y??Y,{size:78,color:INK,hl:NONE,...o});
const grey=v=>[v,v,v];

export async function two(X){
  const {glass,tower}=X,c4=cam(26),beam=new Beam(120),fine=new Beam(8);
  const [hero,gate,denied,secrets,aud,aud2,am,card,hashes]=await Promise.all([Win.load('hero'),Win.load('gate'),Win.load('denied'),Win.load('secrets'),image('/assets/ui/audit.png'),image('/assets/ui/audit2.png'),json('/assets/ui/audit.json'),image('/assets/horse_card.png'),json('/assets/card.json')]);
  /** world pose for a numeral h px tall centred at px,py, seen by c4 at z=36 */
  const glyphPose=(px,py,h)=>{const u=1080/(2*36*Math.tan(13*Math.PI/180));return{x:px/u,y:py/u,s:h/(10*u)}};
  const numeral=(()=>{const c=document.createElement('canvas');c.width=720;c.height=800;const x=c.getContext('2d');x.scale(8,8);x.fillStyle='#000';x.fill(new Path2D('M50 100V79H0V56L43 0h31v57h16v22H74v21zM50 57V20L22 57z'),'evenodd');const t=new T.CanvasTexture(c);t.colorSpace=T.NoColorSpace;t.generateMipmaps=true;t.minFilter=T.LinearMipmapLinearFilter;t.anisotropy=8;t.premultiplyAlpha=true;return t})();

  // ------------------------------------------------ the numeral arrives, then becomes the app
  // Everything below is laid out in the app's own coordinates, so the last frame of the logo is the first frame of the window.
  const Z0=13.5,LX=70.3-500,LY=320-34.1,IX=30-500,IY=320-34.13,WZ=1.3,WY=-54;
  function lockup(t,cc,o){
    const {sq,text,up=0,a=1,flat=0}=o,b=boxes();
    if(sq>0){b.add(IX,IY,28*sq,28*sq,{col:LIME,a:a*clamp(sq*3)});b.draw(cc)}
    if(flat>0)plate(numeral,IX,IY,16.2,18,{a:flat*a},cc);
    if(text>0)line('4Harness',{size:128,weight:600,track:-.02,align:'left',color:INK,unit:'char'}).draw(54-500,320-lerp(34.13,25.22,up),text,0,{scale:.125,stag:.035,dur:.65,rise:0,blurIn:0,pop:1,clip:[45.2-500,1e6],alpha:a},cc);
    if(up>0)line('northwind',{size:104,weight:400,track:0,align:'left',color:grey(.1),unit:'line'}).draw(54-500,320-43.62,9,0,{scale:.125,alpha:sseg(up,.45,1)*a},cc);
  }
  function drawReveal(t){
    const u=t-S('reveal'),land=ease.inOut4(seg(t,52.22,53.0)),zo=ease.inOut4(seg(t,55.24,56.25)),up=ease.inOut3(seg(t,54.72,55.06));
    clean({flash:Math.exp(-Math.pow(u/.10,2))});paper(1,.3);
    if(t<55.06){
      const settled=sseg(t,52.94,53.14),yaw=lerp(-.62*ease.out4(seg(u,0,1.5))-.05*Math.sin(u*.9)-u*.03,0,land),big=glyphPose(0,10,650*lerp(.965,1.02,ease.out3(u/1.5))),sm=glyphPose((IX-LX)*Z0,(IY-LY)*Z0,18*Z0),h=drift(t,.10,2),lin=ease.inOut3(seg(u,.12,1.25)),shot=ease.out4(seg(t,51.86,52.35))*(1-seg(t,52.42,52.75));
      const cc=()=>uiCam({x:LX,y:LY,zoom:Z0});
      lockup(t,cc(),{sq:ease.spring(t-52.72,2.1,.55),text:0});
      if(settled<1){c4.shot([h[0]*(1-land),h[1]*(1-land),36],[0,0,0]);glass.draw(c4,{t:u+3,yaw,pitch:.05*Math.sin(u*.7)*(1-land),x:lerp(big.x,sm.x,land),y:lerp(big.y,sm.y,land),s:lerp(big.s,sm.s,land),lines:lin*(1-ease.in3(seg(t,52.15,52.6))),beads:lin>=1?1:0,out:shot,shadow:.24*(1-land),sh:[0,-352,360,34]})}
      lockup(t,cc(),{sq:settled>.5?1:0,text:t-52.98,up,flat:settled});
    }else{
      // the logo glides from the middle of the screen to its place in the corner while everything else arrives around it
      const zoom=Math.exp(lerp(Math.log(Z0),Math.log(WZ),zo)),fx=LX*WZ*zo,fy=(LY-WY)*WZ*zo,cc=uiCam({x:LX-fx/zoom,y:LY-fy/zoom,zoom}),wa=sseg(t,55.06,55.26),oa=1-sseg(t,55.86,56.12);
      drawHero(t,cc,wa);if(oa>0)lockup(t,cc,{sq:1,text:9,up:1,a:oa,flat:1});
    }
  }

  // ------------------------------------------------ one session, then every session
  const track=a=>t=>{let s=0;for(const[x,y,p,q]of a)if(t>=x)s=lerp(p,q,seg(t,x,y));return s};
  const heroSteps=track([[55.95,56.05,0,1],[56.12,56.42,1,2],[56.52,56.60,2,3],[56.95,57.02,3,4],[57.15,57.45,4,5]]);
  const drawHero=(t,cc,a=1)=>hero.draw(cc,{k:1,steps:heroSteps(t),a,shadow:1});
  function drawFleet(t){
    const every=vo('See every').w(3),w0=t-every,night=sseg(t,56.95,57.42),pull=ease.inOut4(seg(t,56.95,59.7)),tilt=ease.inOut3(seg(t,57.5,60.0)),fly=Math.max(0,t-58.7);
    const lit=w0<0?-1:Math.pow(w0,1.75)*18+.3,zoom=Math.exp(lerp(Math.log(WZ),Math.log(.205),pull)),bg=lerp(1,.0042,night),lightAtType=sseg(w0,.36,.56);
    clean({bloom:.32*night*(1-sseg(w0,.22,.55)),vig:lerp(.05,.30,night*(1-sseg(w0,.3,1.2)))});
    if(night<1)paper(1,.3);
    const cc=uiCam({x:0,y:lerp(WY,2700,tilt)+fly*fly*330,zoom,rx:lerp(0,1.18,tilt),rz:lerp(0,-.035,tilt)}),fog=lerp(0,1/34000,tilt);
    if(night>0){tower.floor(cc,{lit,fog,alpha:night,edge:1-sseg(w0,1.0,1.6)});tower.draw(cc,{time:t*1.3,lit,busy:.8,dark:1,hero:zoom>.42?1:0,alpha:sseg(t,56.95,57.35),fog})}
    if(zoom>.42)drawHero(t,cc,1);
    const ink=lerp(clamp(night*1.4),0,lightAtType);
    floorFade(grey(lerp(bg,1,lightAtType)),.30,night);
    cap(t,'See every',{out:59.32,d:{color:grey(ink)}});
    // the only number that matters
    if(t>59.45){const n=Math.round(2481*ease.out5(seg(t,59.45,60.45))),a=t-59.5,o=t-61.06;line(n.toLocaleString('en-US'),{size:78,align:'right',color:INK,unit:'line'}).draw(-257,Y,a,o,{dur:.5});line('agents running. 0 in the dark.',{size:78,align:'left',color:INK,times:[.05,.12,.55,.63,.70,.78]}).draw(-239,Y,a,o,{dur:.5})}
    look.flash=ease.in4(seg(t,61.12,61.333));
  }

  // ------------------------------------------------ secrets
  const RAW=[['AWS_ACCESS_KEY_ID','AKIAIOSFODNN7EXAMPLE','AWS_ACCESS_KEY'],['OPENAI_API_KEY','sk-proj-Zk3vQ8mT1xYexample','OPENAI_KEY'],['GITHUB_TOKEN','ghp_16C7e42F292c6912example','GITHUB_TOKEN'],['SLACK_BOT_TOKEN','xoxb-2410-88213-example','SLACK_TOKEN'],['TLS_PRIVATE_KEY','MIIEvQIBADANBgkqhkiGexample','PRIVATE_KEY']];
  const redLines=secrets.m.steps[2].words.filter(w=>w[0].includes('[REDACTED')).map(w=>{const i=w[0].indexOf('['),cw=w[3]/w[0].length;return{x:w[1]+i*cw,y:w[2],w:(w[0].length-i)*cw,h:w[4],s:w[0].slice(i)}});
  function drawSecrets(t){
    const u=t-S('secrets'),cut=S('secrets')+4*BEAT,v=vo('Keep every'),hit=S('secrets')+3*BEAT;clean({flash:Math.exp(-Math.pow(u/.07,2))});paper(1,.26);
    if(t<cut){
      // raw on the left of the 4, safe on the right of it
      const o=mono(43,{track:-.02,align:'right'}),dk=grey(.02);
      for(let i=0;i<5;i++){const y=306-i*122,sp=[640,560,700,600,660][i],L=1620,off=[300,1150,700,60,1350][i];
        for(let k=-2;k<3;k++){const hx=((u*sp+off)%L)+k*L-300;if(hx>2600||hx<-1500)continue;const[a,b,c]=RAW[(i+k+10)%5];
          line(a+'='+b,{...o,color:dk}).draw(hx,y,9,0,{clip:[-1e6,-30]});
          const chip=line(`[REDACTED:${c}]`,{...o,color:INK,weight:600}),nm=line(a+'=',{...o,color:dk}),cx=hx-14,l=Math.max(60,cx-chip.width-18),r=cx+16;
          if(r>60){const bb=boxes();if(r-l>4)bb.add((l+r)/2,y,r-l,66,{r:12,col:LIME});bb.draw();chip.draw(cx,y,9,0,{clip:[60,1e6]});nm.draw(cx-chip.width-26,y,9,0,{clip:[60,1e6]})}}}
      const g=glyphPose(10,62,560),h=drift(t,.1,4);c4.shot([h[0],h[1],36],[0,0,0]);glass.draw(c4,{t:u,yaw:-.40-u*.085,x:g.x,y:g.y,s:g.s*lerp(1.06,1,ease.out4(u/.6)),lines:0,out:0,beads:0,shadow:.22,sh:[10,-250,330,30]});floorFade([.955,.962,.945],.20,.9);
    }else{
      const q=t-cut,k=ease.out4(q/.7),cc=uiCam({x:lerp(112,132,k),y:lerp(18,26,k)-q*4,zoom:lerp(1.75,2.02,k)+q*.03,ry:lerp(.16,.05,k),rx:.02});
      secrets.draw(cc,{k:1,steps:lerp(3,4,seg(q,.30,.95)),scroll:0});
      const b=boxes();redLines.forEach((r,i)=>{const p=ease.out4(seg(q,.10+i*.09,.34+i*.09));if(p<=0)return;b.add(secrets.px(r.x-3+(r.w+6)*p/2),secrets.py(r.y+r.h/2),(r.w+6)*p,r.h+1.5,{r:4,col:LIME})});b.draw(cc);
      redLines.forEach((r,i)=>{const p=ease.out4(seg(q,.10+i*.09,.34+i*.09));if(p>0)line(r.s,mono(112,{color:INK})).draw(secrets.px(r.x),secrets.py(r.y+r.h/2),9,0,{scale:.125,clip:[-1e6,secrets.px(r.x-3+(r.w+6)*p)]},cc)});
      floorFade([.985,.988,.98],.235,1);
    }
    // the last word is redacted too
    const full=line('Keep every secret, secret.',{size:78,color:INK,times:v.times}),x0=9;full.draw(x0-9,Y,t-v.at+.06,t-65.1,{dur:.5,rise:20,blurIn:14,clip:[-1e6,t>hit+.15?full.rects[3].x-4:1e6]});
    const r=full.rects[3],p=ease.out5(seg(t,hit,hit+.16));if(p>0){const b=boxes(),rd=line('[redacted]',{size:48,font:'mono',weight:600,track:-.03,color:INK,unit:'line'}),cw=rd.width+52,w=cw*p,al=1-seg(t,65.12,65.30);b.add(r.x+2+w/2,Y-2,w,92,{r:14,col:LIME,a:al});b.draw();if(t>hit+.10)rd.draw(r.x+2+cw/2,Y,9,0,{alpha:sseg(t,hit+.08,hit+.18)*al})}
  }

  // ------------------------------------------------ the gate
  const HIT=68.0,DENY=72.32,gSteps=track([[65.36,65.45,0,1],[65.62,65.92,1,2],[66.10,66.18,2,3],[66.42,67.12,3,4],[67.42,67.50,4,5],[HIT,HIT+.001,5,6]]);
  function drawGate(t){
    const after=t-HIT,k=ease.inOut4(seg(t,HIT+.02,HIT+1.35)),dusk=sseg(t,HIT+.05,HIT+.95),dawn=sseg(t,70.75,71.95),night=dusk*(1-dawn),haze=dusk*dawn*(1-sseg(t,DENY+.12,DENY+.5)),done=ease.inOut3(seg(t,DENY+.14,DENY+.46));
    clean({bloom:.35*night,vig:lerp(.05,.42,night),shakeX:after>0?Math.sin(after*60)*7*Math.exp(-after*11):0});paper(1,.26);
    const m=gate.m,ask=m.ask,sc=lerp(0,104,sseg(t,67.36,67.6)),ax=ask[0]+ask[2]/2-500,ay=320-(ask[1]-sc+ask[3]/2),h=drift(t*.8,3*night,1),zoom=lerp(WZ,1.92,k)+Math.max(0,after)*.006,cx=lerp(0,ax,k)+h[0],cy=lerp(WY,ay-22,k)+h[1],cc=uiCam({x:cx,y:cy,zoom});
    const st=gSteps(t);
    if(done<=0)gate.draw(cc,{k:1,steps:st,wait:after>0?1:0,scroll:sc,pop:1});
    else denied.draw(cc,{k:1,steps:t<DENY+.38?5:t<DENY+.58?lerp(5,6,seg(t,DENY+.38,DENY+.52)):lerp(6,7,seg(t,DENY+.58,DENY+.76)),wait:1,scroll:sc});
    // a clear patch of sky for the clock
    if(after>.4&&t<DENY+.5){const b0=boxes();b0.add(cx,cy+384/zoom,470/zoom,96/zoom,{r:40/zoom,soft:46/zoom,col:[1,1,1],a:sseg(t,HIT+.4,HIT+.9)*(1-sseg(t,DENY+.12,DENY+.4))});b0.draw(cc)}
    // night falls on everything except the question, and in the morning the light comes back
    if(night>0)fill([0,0,0],.978*night);if(haze>0)fill([1,1,1],.90*haze);
    if(after>0&&done<1){
      const pop=ease.spring(after,2.6,.5),pr=clamp(1-Math.abs(t-DENY)/.09),L=m.log,g=.5+.5*Math.sin(after*5.2),w=ask[2]*lerp(.94,1,pop),hh=ask[3]*lerp(.90,1,pop)*(1-done*.82),yy=ay+ask[3]/2*done*.82,b=boxes();
      b.add(ax,yy,w*.99,hh*.96,{r:20,soft:lerp(40,95,night),col:COL.gate,a:(.10+.42*night)*(1-done)*lerp(.75,1,g)});b.draw(cc);
      plate(gate.log,ax,yy,w,hh,{r:14,a:1-done,uv:[(ask[0]-L[0])/L[2],1-(ask[1]-L[1]+ask[3]*(1-done*.82))/L[3],ask[2]/L[2],ask[3]*(1-done*.82)/L[3]]},cc);
      const d=m.deny,dx=d[0]+d[2]/2-500,dy=320-(d[1]-sc+d[3]/2),hv=sseg(t,DENY-.22,DENY-.1);if(hv>0&&done<.5){const b2=boxes();b2.add(dx,dy,d[2]*(1-.04*pr),d[3]*(1-.04*pr),{r:30,col:INK,a:hv*(1-done*2)});b2.draw(cc);line('Deny',{size:128,weight:500,track:0,color:[1,1,1],unit:'line'}).draw(dx,dy,9,0,{scale:.125*(1-.05*pr),alpha:hv*(1-done*2)},cc)}
      // it waited all night
      const run=ease.inOut3(seg(t,70.45,71.75)),mm=Math.round(lerp(3*60+12,8*60+47,run)),clock=`${String(Math.floor(mm/60)).padStart(2,'0')}:${String(mm%60).padStart(2,'0')} AM`;
      line(clock,mono(60,{align:'center'})).draw(0,384,9,0,{alpha:sseg(t,HIT+.75,HIT+1.2)*(1-sseg(t,DENY+.02,DENY+.2)),color:grey(1-sseg(dawn,.20,.36))});
    }
    const cu=ease.inOut3(seg(t,71.55,DENY-.12)),d=m.deny,tx=(d[0]+d[2]/2-500-cx)*zoom+6,ty=(320-(d[1]-sc+d[3]/2)-cy)*zoom-6;
    const f=1-night,ink=grey(sseg(dusk,.2,.5)*(1-sseg(dawn,.20,.36)));floorFade([.985*f,.988*f,.98*f],.235,1);
    const lng=vo("And when it's");cap(t,"And when it's",{text:'And when it’s about to do something you can’t undo…',times:lng.times,size:69,out:68.10,d:{color:grey(0),blurOut:4}});
    cap(t,'it waits',{text:'It waits for you.',size:88,out:72.12,color:[1,1,1],d:{color:ink}});
    if(t>DENY+.2)line('Production is still up.',{size:78,color:INK,times:[0,.10,.18,.26]}).draw(0,Y,t-DENY-.22,t-73.22,{dur:.45});
    if(t>71.55)cursor(lerp(760,tx,cu),lerp(-620,ty,cu)+Math.sin(cu*Math.PI)*60,2.1,clamp(1-Math.abs(t-DENY)/.09),hudCam,1-sseg(t,DENY+.28,DENY+.45));
  }

  // ------------------------------------------------ the first thing ever recorded step by step
  function drawCard(t){
    const u=t-S('proof'),PX=620,PY=462,at=i=>.02+i*.140,all=ease.inOut4(seg(u,.55,2.10)),cx=i=>(i%4-1.5)*PX,cy=i=>(1-Math.floor(i/4))*PY;clean();fill([1,1,1]);
    const cc=uiCam({x:lerp(lerp(cx(0)+90,cx(2),ease.out2(u)),0,all),y:lerp(cy(0)-20,-84,all),zoom:lerp(1.32,.542,all)*(1+.02*u),ry:lerp(-.20,0,all),rx:lerp(.06,0,all)}),b=boxes();
    for(let i=0;i<12;i++){const w0=u-at(i),a=ease.out4(w0/.28);if(w0<=0)continue;const x=cx(i),y=cy(i),stamp=1+.5*(1-a);
      b.add(x,y,PX-26,PY-26,{col:LIME,a:.95*Math.exp(-w0*5.5)});b.add(x,y,PX-26,PY-26,{line:2,col:INK,a:.13*a});for(let g=1;g<8;g++)b.add(x-(PX-26)/2+g*(PX-26)/8,y+34,1.6,PY-96,{col:INK,a:.07*a});b.add(x,y-150,PX-26,1.6,{col:INK,a:.13*a});
      for(let j=0;j<64;j++){const s=(.14+.86*parseInt(hashes[i][j],16)/15)*5.4*stamp;b.add(x-PX/2+42+(j%8)*6.2,y-168-Math.floor(j/8)*6.2,s,s,{col:INK,a})}}
    b.draw(cc);
    for(let i=0;i<12;i++){const w0=u-at(i);if(w0<=0)continue;const x=cx(i),y=cy(i),live=u>1.95,f=live?(i+Math.floor((u-1.95)*15))%11:i;
      plate(card,x,y+38,560,360,{uv:[(f%4)/4,1-(Math.floor(f/4)+1)/3,1/4,1/3],a:clamp(w0/.05)},cc);
      line(String(i+1),mono(30,{color:INK})).draw(x-PX/2+34,y+PY/2-42,9,0,{alpha:clamp(w0/.1)},cc);line(hashes[i].slice(0,16),mono(27,{color:grey(.13)})).draw(x-PX/2+106,y-190,9,0,{alpha:clamp(w0/.1)},cc)}
    const pr=clamp((u-.02)/(12*.140));for(let r=0;r<3;r++){const a=clamp(pr*3-r);if(a<=0)continue;const y=(1-r)*PY-150;beam.set(s=>[lerp(-2*PX+13,2*PX-13,s),y,1]);beam.draw(cc,{solid:true,width:5.5,color:COL.rail,hot:0,to:a})}
    floorFade([1,1,1],.20,1);line('Palo Alto, 19 June 1878',mono(25,{align:'center',color:grey(.12)})).draw(0,484,t-74.95,0,{dur:.5,rise:0,blurIn:0});cap(t,'Every step',{out:76.05});
  }

  // ------------------------------------------------ and prove it
  function drawVerify(t){
    const u=t-S('verify'),CLICK=78.0,push=ease.inOut4(seg(t,78.36,79.05)),k=ease.out4(u/.9),PW=600,PH=640,ox=-PW/2,oy=PH/2,vb=[am.verify[0]-400+am.verify[2]/2,am.verify[1]+am.verify[3]/2];clean();paper(1,.26);
    const zoom=lerp(lerp(1.50,1.62,k),2.55,push)+u*.006,cx=0,cy=lerp(lerp(70,38,k),oy-vb[1]-34,push),cc=uiCam({x:cx,y:cy,zoom,ry:lerp(.40,.0,k),rx:lerp(.05,0,k)}),b=boxes();
    b.add(0,-36,PW*.95,PH*.95,{r:18,soft:90,a:.18});b.add(0,-8,PW,PH,{r:18,soft:22,a:.10});b.add(0,0,PW+2,PH+2,{r:19,col:[.72,.74,.70]});b.draw(cc);plate(aud,0,0,PW,PH,{r:18},cc);
    // the answer arrives, then runs down the chain
    const v2=am.verified2,age=t-CLICK-.10;
    if(age>0){const y0=v2[1]-6,h=40,x0=v2[0]-400-4,w=PW-x0-20;plate(aud2,ox+x0+w/2,oy-(y0+h/2),w,h,{uv:[x0/PW,1-(y0+h)/PH,w/PW,h/PH]},cc);
      const b2=boxes(),row=(r,i)=>({q:age-i*.050,y:oy-(r[1]+r[3]/2)});am.rows.forEach((r,i)=>{const{q,y}=row(r,i);if(q>0)b2.add(ox+PW-55,y,86,26,{r:7,col:LIME,a:clamp(q/.06)})});b2.draw(cc);
      am.rows.forEach((r,i)=>{const{q,y}=row(r,i);if(q>0)line(am.hashes[i].slice(0,8),mono(104,{align:'center',color:INK})).draw(ox+PW-55.5,y-.4,9,0,{scale:.125,alpha:clamp(q/.06)},cc)})}
    const cu=ease.inOut3(seg(t,76.80,CLICK-.12)),tx=(ox+vb[0]+14-cx)*zoom,ty=(oy-vb[1]-8-cy)*zoom;cursor(lerp(760,tx,cu),lerp(-600,ty,cu),2,clamp(1-Math.abs(t-CLICK)/.10),hudCam,(1-sseg(t,78.30,78.45))*clamp(cu*8));
    floorFade([.985,.988,.98],.235,1);cap(t,'Every record',{out:79.72});
  }

  // ------------------------------------------------ any model
  const NM=[['OpenAI','openai'],['Azure','azure'],['Vertex AI','vertex'],['vLLM','vllm'],['Ollama','ollama'],['Bedrock','bedrock']];
  function drawModel(t){
    const u=t-S('model'),f=u/.262,i=Math.min(NM.length-1,Math.floor(f)),v=f-i,go=i+(i<NM.length-1?ease.inOut5(clamp((v-.45)/.55)):0),PH=330;clean();paper(1,.26);
    NM.forEach(([n],j)=>{const p=j-go;if(Math.abs(p)>1.6)return;line(n,{size:300,color:INK,unit:'line'}).draw(0,150-p*PH,9,0,{alpha:p>0?clamp(1-p*1.35):clamp(1.15-Math.abs(p)),scale:1-.08*Math.abs(p)})});
    const nm=NM[Math.min(NM.length-1,Math.round(go))][1],pp=ease.out4(u/.4),y=-212,PW=1010,x0=-PW/2+48,b=boxes(),cmd=line('4harness --endpoint',mono(52,{track:-.02}));b.add(0,y,PW,118,{r:26,col:INK,a:pp});b.draw();
    line('$',mono(52,{color:grey(.36)})).draw(x0,y,9,0,{alpha:pp});cmd.draw(x0+52,y,9,0,{alpha:pp});line(nm,mono(52,{track:-.02,weight:600,color:LIME})).draw(x0+52+cmd.width+30,y,9,0,{alpha:pp});
    cap(t,'Any model',{out:81.5,y:-420});
  }

  // ------------------------------------------------ inside your walls
  const RW=1500,RH=700,wallPath=roundRect(RW,RH,70),wall=glassWall(wallPath),TILE=[['Source code',-470,170],['Customer data',0,170],['Secrets',470,170],['Agents',-470,-95],['Models',0,-95],['Audit log',470,-95]];
  // requests leave each tile in straight lines and stop where the wall stands
  const RUNS=(()=>{const L=[];TILE.forEach(([,x,y],i)=>{const top=i<3,off=top?[-110,0,110]:[-110,0,110];off.forEach((o,j)=>{const s=hash(i*7+j*3+1);L.push({a:[x+o,y+(top?75:-75)],b:[x+o,(top?1:-1)*RH/2],t:.10+s*.75})});if(i%3===0)[-38,38].forEach((o,j)=>L.push({a:[x-185,y+o],b:[-RW/2,y+o],t:.12+hash(i*5+j+50)*.75}));if(i%3===2)[-38,38].forEach((o,j)=>L.push({a:[x+185,y+o],b:[RW/2,y+o],t:.12+hash(i*5+j+80)*.75}))});
    const N=2000;for(const r of L){let best=1e9;for(let k=0;k<N;k++){const p=wallPath.at(k/N),d=Math.hypot(p[0]-r.b[0],p[1]-r.b[1]);if(d<best){best=d;r.s=k/N}}}return L})();
  function drawWalls(t){
    const u=t-S('walls'),w=vo('Inside your').w(2),trace=ease.inOut3(seg(t,81.72,82.46)),rise=ease.spring(t-w+.04,1.7,.52),iso=ease.inOut3(seg(u,-.25,1.35));clean();paper(1,.0);
    const cc=uiCam({x:lerp(0,-20,iso),y:lerp(0,18,iso),zoom:lerp(1.0,.95,iso)+Math.max(0,t-82.6)*.03,rx:lerp(.10,.98,iso),az:lerp(-.05,.42,iso)+u*.045,fov:24}),b=boxes(),hits=[];
    b.add(0,0,RW-6,RH-6,{r:68,col:[1,1,1],a:.75*clamp(u*3)});
    for(const r of RUNS){const p=ease.inOut3(seg(u,r.t,r.t+.42));if(p<=0)continue;const x=lerp(r.a[0],r.b[0],p),y=lerp(r.a[1],r.b[1],p),L=Math.hypot(x-r.a[0],y-r.a[1]);b.add((x+r.a[0])/2,(y+r.a[1])/2,r.a[0]===r.b[0]?3:L,r.a[0]===r.b[0]?L:3,{col:INK,a:.32});b.add(x,y,17,17,{r:20,col:INK});if(p>=1)hits.push([r.s,u-r.t-.42])}
    b.draw(cc);const c=boxes();
    TILE.forEach(([,x,y],i)=>{const a=ease.spring(u-.02-i*.04,2.6,.62),k=clamp(a);c.add(x+14,y-22,370*a,150*a,{r:28,soft:46,a:.20*k});c.add(x,y-7,370*a,150*a,{r:28,col:[.70,.72,.67],a:k});c.add(x,y,370*a,150*a,{r:28,col:[1,1,1],a:k});c.add(x,y,370*a,150*a,{r:28,line:2,col:[.60,.62,.57],a:k});c.add(x-135,y,20*a,20*a,{r:5,col:LIME,a:k})});c.draw(cc);
    TILE.forEach(([s,x,y],i)=>line(s,{size:41,weight:600,unit:'line',align:'left',color:INK,track:-.03}).draw(x-110,y,9,0,{alpha:clamp((u-.12-i*.04)*9)},cc));
    if(trace>0){beam.set(s=>{const p=wallPath.at(s);return[p[0],p[1],1]});beam.draw(cc,{solid:true,width:10,color:COL.rail,hot:0,to:trace})}
    line('Your network',{size:64,weight:600,unit:'line',align:'left',color:INK,track:-.04}).draw(-RW/2+34,-RH/2-62,9,0,{alpha:sseg(t,82.2,82.42)},cc);
    wall.draw(cc,{h:Math.max(0,rise)*150,time:u,hits});
    floorFade([.985,.988,.98],.20,1);cap(t,'Inside your',{out:83.18,y:-440});
  }

  // ------------------------------------------------ under your rules
  const POL=['forbid (','  principal,','  action == Action::"destroy",','  resource in Environment::"production"',')','unless { context.approved_by_human };'],POLN=POL.reduce((s,p)=>s+p.length,0);
  function drawRules(t){
    const u=t-S('rules'),k=ease.out4(u/1.0),out=ease.in4(seg(t,84.86,85.32)),hotAt=vo('Under your').w(2),hot=ease.out4(seg(t,hotAt+.02,hotAt+.30)),PW=1330,PH=640,CY=56,M=mono(48,{track:-.02});clean();paper(1,.26);
    const cc=uiCam({x:lerp(0,-40,out),y:lerp(-58,-90,out),zoom:(lerp(1.12,1.0,k)+u*.012)*Math.exp(out*1.9),ry:lerp(.22,.04,k)*(1-out),rx:lerp(.10,.03,k)*(1-out)}),b=boxes(),x=-PW/2+58,ta=1-ease.in2(seg(out,.05,.75));
    b.add(0,CY-40,PW*.95,PH*.95,{r:30,soft:100,a:.20});b.add(0,CY,PW,PH,{r:30,col:lerp(1,0,out)>.5?[.0032,.0036,.0030]:[.0032,.0036,.0030]});b.draw(cc);line('production.cedar',mono(32,{color:[.33,.36,.30]})).draw(x,CY+PH/2-54,9,0,{alpha:ta},cc);
    const shown=seg(u,.05,.66)*POLN;let acc=0;
    POL.forEach((s,i)=>{const n=clamp(shown-acc,0,s.length);acc+=s.length;const str=s.slice(0,Math.floor(n));if(!str.trim())return;const y=CY+PH/2-138-i*82,kw=/^(forbid|unless)/.exec(str),last=i===POL.length-1,full=line(s,M),X1=x-18+(full.width+36)*hot;
      if(last&&hot>0){const c=boxes();c.add((x-18+X1)/2,y,X1-x+18,72,{r:14,col:LIME,a:ta});c.draw(cc)}
      const clipR=last&&hot>0?[X1,1e6]:[-1e6,1e6];line(str,M).draw(x,y,9,0,{color:[.86,.89,.83],clip:clipR,alpha:ta},cc);if(kw)line(kw[0],{...M,color:LIME}).draw(x,y,9,0,{clip:clipR,alpha:ta},cc);
      if(last&&hot>0)line(str,{...M,color:INK}).draw(x,y,9,0,{clip:[-1e6,X1],alpha:ta},cc)});
    cap(t,'Under your',{out:84.92,y:-440});look.fade=ease.in3(seg(t,85.18,85.333));
  }

  const SC={secrets:drawSecrets,gate:drawGate,proof:drawCard,verify:drawVerify,model:drawModel,walls:drawWalls,rules:drawRules};
  return t=>{if(t<S('reveal')||t>=S('finale'))return false;
    if(t<56.26)drawReveal(t);else if(t<S('secrets'))drawFleet(t);else for(const n in SC)if(inside(t,n)){SC[n](t);break}
    if(t<56.26)cap(t,'See every',{out:59.32});return true}
}
