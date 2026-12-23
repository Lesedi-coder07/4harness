import {river} from '../river.js';import {lightning} from '../bolt.js';import {cam,drift,loadNoise} from '../lib3d.js';import {SCALE,look} from '../core.js';import {smooth,lerp,clamp,ease} from '../util.js';
export default async()=>{const r=river(),b=lightning(),c=cam(34);return{dur:20,draw(t){look.bloom=.5;look.vig=.35;
  if(t<10){const k=t; // river: 0 wild, 1..: wheel, 3: tame, 4: collapse
    const st=Math.floor(k+1e-6);if(st===0)c.shot([-9,1.7,7.5],[3,.9,-1]);else if(st===1)c.shot([-10,4.2,15],[0,2,0]);else if(st===2)c.shot([-3,3.6,20],[0,2.2,0]);else c.shot([0,1.6,24],[0,1.6,0]);
    r.draw(c,{time:8+k*1.7,scale:SCALE,...[{},{wheel:.6,angle:-.4},{wheel:1,tame:1,angle:-1.2,wild:1},{wheel:1,tame:1,collapse:.6,wild:.6,angle:-2},{wheel:1,wheelA:.4,tame:1,collapse:1,line:1,wild:.2}][st]})}
  else{const k=t-10,st=Math.floor(k+1e-6);c.shot([0,2.4,24],[0,6.4,0]);
    b.draw(c,{time:3+k,scale:SCALE,...[{leader:.55},{leader:1,after:.012},{leader:1,after:.3,morph:0},{leader:1,after:.45,morph:.55,city:2},{leader:1,after:2,morph:1,wire:1,pulse:1,city:14,sky:.6},{leader:1,after:2,morph:1,wire:1,pulse:1,city:40,sky:.6}][st]})}}}}
