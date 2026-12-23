import {clamp,smooth} from './util.js';
const[C,VO]=await Promise.all(['/cues.json','/vo.json'].map(async u=>(await fetch(u)).json()));
export const BEAT=60/C.bpm,DUR=C.beats*BEAT;const names=Object.keys(C.sections);
/** start of a section in seconds */
export const S=n=>C.sections[n]*BEAT;export const E=n=>{const i=names.indexOf(n);return i+1<names.length?S(names[i+1]):DUR};
export const inside=(t,n)=>t>=S(n)-1e-9&&t<E(n)-1e-9;
/** spoken phrase by its first words: start, end and per-word offsets */
export const vo=q=>{const v=VO.find(v=>v.text.startsWith(q));if(!v)throw Error('no line '+q);return{...v,at:v.t,w:i=>v.t+v.words[i][1],times:v.words.map(w=>w[1])}};
/** 0..1 between two times */
export const seg=(t,a,b)=>clamp((t-a)/(b-a));export const sseg=(t,a,b)=>smooth(seg(t,a,b));
