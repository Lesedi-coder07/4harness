export const clamp=(x,a=0,b=1)=>Math.min(b,Math.max(a,x));
export const lerp=(a,b,t)=>a+(b-a)*t;
export const map=(x,a,b,c=0,d=1)=>c+(d-c)*clamp((x-a)/(b-a));
export const smooth=t=>{t=clamp(t);return t*t*(3-2*t)};
export const step=(x,a,b)=>smooth((x-a)/(b-a));
export const ease={
  in2:t=>{t=clamp(t);return t*t},in3:t=>{t=clamp(t);return t*t*t},in4:t=>{t=clamp(t);return t**4},in5:t=>{t=clamp(t);return t**5},
  out2:t=>{t=1-clamp(t);return 1-t*t},out3:t=>{t=1-clamp(t);return 1-t*t*t},out4:t=>{t=1-clamp(t);return 1-t**4},out5:t=>{t=1-clamp(t);return 1-t**5},
  inOut3:t=>{t=clamp(t);return t<.5?4*t*t*t:1-(-2*t+2)**3/2},inOut4:t=>{t=clamp(t);return t<.5?8*t**4:1-(-2*t+2)**4/2},inOut5:t=>{t=clamp(t);return t<.5?16*t**5:1-(-2*t+2)**5/2},
  outExpo:t=>{t=clamp(t);return t>=1?1:1-2**(-10*t)},inExpo:t=>{t=clamp(t);return t<=0?0:2**(10*t-10)},
  // critically soft spring: settles like a real object, slight overshoot set by z
  spring:(t,f=2.2,z=.62)=>{if(t<=0)return 0;const w=2*Math.PI*f,wd=w*Math.sqrt(1-z*z);return 1-Math.exp(-z*w*t)*(Math.cos(wd*t)+z*w/wd*Math.sin(wd*t))}
};
export const hash=n=>{const s=Math.sin(n*127.1+311.7)*43758.5453;return s-Math.floor(s)};
export function rng(seed){let s=seed>>>0||1;return()=>{s=Math.imul(s^s>>>15,s|1);s^=s+Math.imul(s^s>>>7,s|61);return((s^s>>>14)>>>0)/4294967296}}
export const srgb=h=>{const c=[h>>16&255,h>>8&255,h&255].map(v=>{v/=255;return v<=.04045?v/12.92:((v+.055)/1.055)**2.4});return c};
export const COL={lime:srgb(0xd7ff5f),rail:srgb(0xb4e61e),gate:srgb(0xffaf00),bad:srgb(0xff4a2b),white:[1,1,1],black:[0,0,0],soft:srgb(0x595959),dim:srgb(0x8d8d8d)};
// GLSL noise shared by every scene
export const NOISE=`
vec3 h33(vec3 p){p=fract(p*vec3(.1031,.1030,.0973));p+=dot(p,p.yxz+33.33);return fract((p.xxy+p.yxx)*p.zyx)*2.-1.;}
float gn(vec3 p){vec3 i=floor(p),f=fract(p),u=f*f*f*(f*(f*6.-15.)+10.);
 return mix(mix(mix(dot(h33(i),f),dot(h33(i+vec3(1,0,0)),f-vec3(1,0,0)),u.x),mix(dot(h33(i+vec3(0,1,0)),f-vec3(0,1,0)),dot(h33(i+vec3(1,1,0)),f-vec3(1,1,0)),u.x),u.y),
  mix(mix(dot(h33(i+vec3(0,0,1)),f-vec3(0,0,1)),dot(h33(i+vec3(1,0,1)),f-vec3(1,0,1)),u.x),mix(dot(h33(i+vec3(0,1,1)),f-vec3(0,1,1)),dot(h33(i+vec3(1,1,1)),f-vec3(1,1,1)),u.x),u.y),u.z);}
vec3 n3(vec3 p){return vec3(gn(p),gn(p+vec3(31.4,17.2,5.1)),gn(p+vec3(-11.7,43.1,27.9)));}
vec3 curl(vec3 p){const float e=.12;vec3 dx=vec3(e,0,0),dy=vec3(0,e,0),dz=vec3(0,0,e);
 vec3 x0=n3(p-dx),x1=n3(p+dx),y0=n3(p-dy),y1=n3(p+dy),z0=n3(p-dz),z1=n3(p+dz);
 return vec3(y1.z-y0.z-z1.y+z0.y,z1.x-z0.x-x1.z+x0.z,x1.y-x0.y-y1.x+y0.x)/(2.*e);}
float hash11(float p){p=fract(p*.1031);p*=p+33.33;p*=p+p;return fract(p);}
`;
