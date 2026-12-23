import {glass4,flat4,strokes,paper} from '../glyph.js';import {cam} from '../lib3d.js';import {SCALE,look,fill} from '../core.js';import {COL} from '../util.js';
export default async()=>{const g=glass4(),f=flat4(),s=strokes(),c=cam(26);return{dur:6,msaa:()=>true,draw(t){const st=Math.floor(t+1e-6);look.bloom=.5;
  if(st<3){const a=[.75,.35,0][st];const R=36;c.shot([Math.sin(a)*R,Math.sin(a*.5)*9,Math.cos(a)*R],[0,0,0]);s(c,{grow:[1,1,1],over:[[30,30,30],[8,8,8],[0,0,0]][st],z:[-14,6,14],camZ:36,w:8});if(st===2)f.draw(c,{w:.25,a:.5})}
  else{Object.assign(look,{film:0,bloom:0,vig:0,grain:.01});paper();c.shot([0,0,36],[0,0,0]);if(st===3)f.draw(c,{w:.8,color:COL.black});else if(st===4)g.draw(c,{t,s:1.05,shadow:.25,sh:[0,-420,420,40]});else g.draw(c,{t,yaw:-.2,s:.8,lines:.6,out:.5})}}}}
