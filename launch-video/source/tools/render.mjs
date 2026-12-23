// node tools/render.mjs sheet out.png --t 0,1,2 | --range a,b,step [--cols 4] [--scale .5] [--n 1] [--dev horse]
// node tools/render.mjs video out.mp4 --range a,b [--fps 60] [--scale 1] [--n 8] [--crf 16] [--preset medium]
import {createRequire} from 'node:module';import path from 'node:path';import os from 'node:os';import {serve,ff,ROOT} from './server.mjs';
const req=createRequire(path.resolve(ROOT,'../tools/package.json')),{chromium}=req('playwright-core');
const [mode,out,...rest]=process.argv.slice(2),o={};for(let i=0;i<rest.length;i+=2)o[rest[i].slice(2)]=rest[i+1];
const fps=+(o.fps||60),scale=+(o.scale||(mode==='video'?1:.5)),n=+(o.n||(mode==='video'?8:1));
let times;if(o.t)times=o.t.split(',').map(Number);else{let[a,b,s]=(o.range||'0,1').split(',').map(Number);s=s||1/fps;times=[];const c=Math.round((b-a)/s);for(let i=0;i<c+(mode==='video'?0:1);i++)times.push(a+i*s)}
const jobs={},srv=await serve(jobs),X=os.homedir()+'/Library/Caches/ms-playwright/chromium_headless_shell-1259/chrome-headless-shell-mac-arm64/chrome-headless-shell';
const br=await chromium.launch({executablePath:X,args:['--use-angle=metal','--enable-gpu','--ignore-gpu-blocklist','--disable-gpu-vsync','--disable-frame-rate-limit','--js-flags=--max-old-space-size=2048']});
const pg=await br.newPage({viewport:{width:800,height:450}});let bad=0;pg.on('console',m=>{const t=m.text();if(m.type()==='error'||m.type()==='warning'){if(bad++<12)console.log('['+m.type()+']',t.slice(0,1800))}else if(!/GPU stall/.test(t))console.log(t)});pg.on('pageerror',e=>console.log('PAGE ERROR',e.stack.slice(0,900)));
await pg.goto(`http://127.0.0.1:${srv.port}/?scale=${scale}&n=${n}&fps=${fps}&shutter=${o.shutter||.5}${mode==='video'?'&yuv=1':''}${o.dev?'&dev='+o.dev:''}${o.q?'&'+o.q:''}`);
await pg.waitForFunction('window.ready===true',null,{timeout:120000});const info=await pg.evaluate('window.info');if(o.v)console.log(info);
const size=`${info.RW}x${info.RH}`,raw=['-f','rawvideo','-pix_fmt','rgba','-s',size];
if(mode==='sheet'){const cols=+(o.cols||Math.min(4,times.length)),rows=Math.ceil(times.length/cols);jobs.a=ff([...raw,'-r','1','-i','pipe:0','-vf',`vflip,tile=${cols}x${rows}:padding=6:color=0x444444`,'-frames:v','1',out])}
else jobs.a=ff(['-f','rawvideo','-pix_fmt','yuv420p','-s',size,'-r',String(fps),'-i','pipe:0','-c:v','libx264','-preset',o.preset||'medium','-crf',o.crf||'16','-pix_fmt','yuv420p','-colorspace','bt709','-color_primaries','bt709','-color_trc','bt709','-movflags','+faststart',out]);
const [ms,gpu]=await pg.evaluate(([t,i])=>window.run(t,i),[times,'a']);jobs.a.stdin.end();await jobs.a.done;console.log(`${times.length} frames, ${ms.toFixed(0)} ms/frame (gpu ${gpu.toFixed(0)}) -> ${out}`);await br.close();srv.close();
