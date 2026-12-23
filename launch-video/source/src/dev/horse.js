import {Horse} from '../horse.js';import {cam,drift} from '../lib3d.js';import {SCALE,look} from '../core.js';
export default async()=>{const h=await Horse.load(SCALE),c=cam(28);return{dur:4,draw(t){look.bloom=.45;look.vig=.3;
  const v=Math.floor(t+1e-6),ph=(t%1)*.75;const o=[{wild:1},{wild:.55,rider:.6,scatter:.25},{wild:0,rider:1},{wild:1.6,points:.35}][v]||{};
  c.shot([1.2,2.6,26],[-.2,2.6,0]);h.draw(c,{phase:ph,time:t,...o})}}}
