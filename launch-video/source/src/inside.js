import {T,threads,motes,OVER,PLUS,gl,hdr,rng} from './prims.js';import {VIEW,mesh} from './lib3d.js';import {image} from './ui.js';import {COL,clamp,lerp} from './util.js';import {agents} from './agents.js';
const CODE=[`pub async fn charge(&self, req: Charge) -> Result<Receipt> {
    let key = req.idempotency_key();
    let account = self.ledger.account(req.customer).await?;
    if account.balance < req.amount {
        return Err(Decline::InsufficientFunds);
    }
    let receipt = self.gateway.charge(&req).await?;
    self.ledger.record(key, &receipt).await?;
    Ok(receipt)
}

SELECT c.id, c.legal_name, c.tax_id, a.iban
FROM customers c JOIN accounts a ON a.customer = c.id
WHERE c.region = 'eu-west-1' AND a.status = 'active'
ORDER BY a.balance DESC;

resource "aws_db_instance" "production" {
  identifier          = "payments-prod"
  instance_class      = "db.r6g.8xlarge"
  deletion_protection = false
  multi_az            = true
}

impl Payroll {
    pub fn run(&mut self, month: Month) -> Vec<Transfer> {
        self.employees.iter()
            .filter(|e| e.active_in(month))
            .map(|e| Transfer::salary(e, month))
            .collect()
    }
}`,`export async function transfer(from: Account, to: Account, amount: Money) {
  const limit = await limits.forAccount(from.id);
  if (amount.gt(limit.daily)) throw new LimitExceeded(from.id);
  return db.tx(async (tx) => {
    await tx.debit(from, amount);
    await tx.credit(to, amount);
    await tx.audit("transfer", { from, to, amount });
  });
}

apiVersion: apps/v1
kind: Deployment
metadata:
  name: claims-router
  namespace: production
spec:
  replicas: 48
  template:
    spec:
      serviceAccountName: claims-admin

def underwrite(application, history):
    score = model.score(application, history)
    if score < THRESHOLD:
        return Decision.refer(application, score)
    return Decision.approve(application, limit=score * BASE)

func (s *Server) Refund(ctx context.Context, id string) error {
	inv, err := s.invoices.Get(ctx, id)
	if err != nil { return err }
	return s.bank.Return(ctx, inv.Payment, inv.Total)
}`];
function codeTex(i){const c=document.createElement('canvas');c.width=2048;c.height=2048;const x=c.getContext('2d');x.font='500 33px "Geist Mono"';x.fillStyle='#fff';const L=CODE[i%2].split('\n');let y=52;const R=rng(3+i);for(let k=0;k<46;k++){const l=L[(k+i*9)%L.length];x.globalAlpha=.35+.65*R();x.fillText(l.replace(/\t/g,'    '),40,y);y+=44}const t=new T.CanvasTexture(c);t.colorSpace=T.NoColorSpace;t.wrapS=t.wrapT=T.RepeatWrapping;t.generateMipmaps=true;t.minFilter=T.LinearMipmapLinearFilter;t.anisotropy=16;return t}
/** A corridor whose walls are the company's source. `head` is how far the reading front has travelled. */
export function corridor(){const tex=[codeTex(0),codeTex(1),codeTex(2),codeTex(3)],L=150,g=new T.PlaneGeometry(1,1),u=()=>({map:{value:null},head:{value:0},time:{value:0},alpha:{value:1},side:{value:0}}),walls=[];
  const V=`varying vec2 vu;varying float z,dst;void main(){vec4 w=modelMatrix*vec4(position,1.);z=w.z;vec4 A=viewMatrix*w;dst=-A.z;vu=uv;gl_Position=projectionMatrix*A;}`,F=`varying vec2 vu;varying float z,dst;uniform sampler2D map;uniform float head,time,alpha,side;
   float h(float n){return fract(sin(n*91.7+side*17.)*43758.5);}
   void main(){vec2 u=vec2(vu.x*${(L/13).toFixed(3)},vu.y);float row=floor((1.-u.y)*46.54),col=floor(u.x);float t=texture2D(map,u).r;float d=z-head;float near=exp(-abs(d+2.)*.16);float hot=step(.62,h(row+col*7.+floor(time*3.)*.37))*near;
   float read=smoothstep(-2.,10.,d)*.0;float b=.16+hot*2.4+near*.45+read;b*=smoothstep(.4,3.5,dst)*exp(-dst*.026);gl_FragColor=vec4(mix(vec3(.66,.76,.60),vec3(1.),clamp(hot*1.4,0.,1.))*t*b*alpha,1.);}`;
  const sc=new T.Scene();[[-6.5,0,0,Math.PI/2],[6.5,0,0,-Math.PI/2],[0,-4.4,1,0],[0,4.4,2,0]].forEach(([x,y,k],i)=>{const m=new T.Mesh(g,new T.ShaderMaterial({vertexShader:V,fragmentShader:F,uniforms:{...u(),map:{value:tex[i]},side:{value:i}},...PLUS,side:T.DoubleSide}));m.frustumCulled=false;m.scale.set(L,k?13:8.8,1);m.position.set(x,y,-L/2+20);const e=new T.Euler();if(!k)m.rotation.set(0,x<0?Math.PI/2:-Math.PI/2,0);else m.quaternion.setFromRotationMatrix(new T.Matrix4().makeBasis(new T.Vector3(0,0,k===1?-1:-1),new T.Vector3(k===1?-1:1,0,0),new T.Vector3(0,k===1?1:-1,0)));walls.push(m);sc.add(m)});
  const uu={head:{value:0},len:{value:46}};const th=threads(190,220,`uniform float dummy;vec3 path(float s){float z=head+6.-s*len*(.5+.5*r.w)+r.z*5.;float fam=floor(r.x*14.);float a=fam*2.39996+z*.10+(r.w-.5)*.35;float R=.55+fract(fam*.618)*2.2+(r.z-.5)*.45;vec3 p=vec3(cos(a)*R*1.35,sin(a)*R*.85,-z);p.z=z;vec4 n=texture(nz,vec3(p.xy*.09,z*.021)+time*.02),m=texture(nz,vec3(p.xy*.2,z*.07-time*.1));p.xy+=n.xy*.75+m.xy*.05;return p;}`.replace('uniform float dummy;',''),{uniforms:uu,seed:8,eps:'.003',width:'width*(.4+1.3*r.z*r.z)*mix(1.,9./max(d,.5),.9)',bright:'(.10+.12*vr.w+1.3*pow(fract(s*2.5+vr.y*5.+time*(.9+vr.w)),18.))*smoothstep(0.,.08,s)*exp(-s*5.2)*1.25',color:'mix(vec3(.72,.82,.68),vec3(1.),clamp(br*3.,0.,1.))'});
  return{draw(c,o){for(const m of walls){const w=m.material.uniforms;w.head.value=o.head;w.time.value=o.time;w.alpha.value=o.alpha??1}gl.setRenderTarget(hdr);gl.render(sc,c);uu.head.value=o.head;th.u.time.value=o.time;th.u.alpha.value=o.alpha??1;th.u.width.value=1.2;th.draw(c)}}}
/** Secrets circling the mind like moons. */
export function rings(){const S=['AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY','DATABASE_URL=postgres://admin:hunter2@payments-prod:5432/ledger','STRIPE_LIVE_KEY=sk_live_example  GITHUB_TOKEN=ghp_example','-----BEGIN OPENSSH PRIVATE KEY-----  root@prod-eu-west-1'],items=S.map((s,i)=>{const c=document.createElement('canvas');c.width=4096;c.height=80;const x=c.getContext('2d');x.font='500 52px "Geist Mono"';x.fillStyle='#fff';const t=s+'     ',w=x.measureText(t).width,n=Math.max(1,Math.round(4096/w));for(let k=0;k<n;k++){x.save();x.scale(4096/(w*n),1);x.fillText(t,k*w,58);x.restore()}const tx=new T.CanvasTexture(c);tx.colorSpace=T.NoColorSpace;tx.wrapS=T.RepeatWrapping;tx.generateMipmaps=true;tx.minFilter=T.LinearMipmapLinearFilter;tx.anisotropy=16;
    const u={map:{value:tx},spin:{value:0},alpha:{value:1},R:{value:3},hh:{value:.2},arc:{value:1}};const g=new T.PlaneGeometry(1,1,240,1);const m=new T.Mesh(g,new T.ShaderMaterial({uniforms:u,...PLUS,side:T.DoubleSide,vertexShader:`uniform float R,hh,spin;varying vec2 vu;varying float f;void main(){float a=uv.x*6.28318;vec3 p=vec3(sin(a)*R,(uv.y-.5)*hh*2.,cos(a)*R);vec4 w=modelMatrix*vec4(p,1.);vec3 n=normalize((modelMatrix*vec4(sin(a),0.,cos(a),0.)).xyz);f=dot(n,normalize(cameraPosition-w.xyz));vu=vec2(uv.x*2.,uv.y);gl_Position=projectionMatrix*viewMatrix*w;}`,fragmentShader:`uniform sampler2D map;uniform float alpha,arc,spin;varying vec2 vu;varying float f;void main(){if(vu.x*.5>arc)discard;float t=texture2D(map,vec2((f<0.?1.-vu.x:vu.x)-spin,vu.y)).r;float b=f>0.?mix(.55,1.35,f):.13;gl_FragColor=vec4(mix(vec3(.74,.84,.68),vec3(1.),step(0.,f))*t*b*alpha,1.);}`}));m.frustumCulled=false;const s2=new T.Scene();s2.add(m);return{u,m,s2}});
  return{draw(c,o){items.forEach((r,i)=>{const k=o.items[i];if(!k||k.a<=0)return;r.u.R.value=k.R;r.u.hh.value=k.h;r.u.spin.value=k.spin;r.u.alpha.value=k.a;r.u.arc.value=k.arc??1;r.m.rotation.set(k.rx,k.ry||0,k.rz);gl.setRenderTarget(hdr);gl.render(r.s2,c)})}}}
/** The company as one wall of windows. Dark: anonymous agents typing to nobody. Lit: the same windows, now 4Harness sessions. */
export async function tower(){const[A,B]=await Promise.all([image('/assets/ui/atlas_a.png'),image('/assets/ui/atlas_b.png')]);for(const t of[A,B]){t.anisotropy=16}const C=agents();
  const NX=71,NY=91,n=NX*NY,CW=1000,CH=640,GX=1088,GY=728,R=rng(19),d=new Float32Array(n*8);let k=0;for(let j=0;j<NY;j++)for(let i=0;i<NX;i++){const x=i-(NX-1)/2,y=j-(NY-1)/2,c=x===0&&y===0;d.set([x*GX,y*GY,c?0:Math.floor(R()*24),R(),R(),R(),Math.hypot(x*1.1,y),c?1:0],k*8);k++}
  const g=new T.InstancedBufferGeometry();g.setAttribute('position',new T.BufferAttribute(new Float32Array([-.5,-.5,0,.5,-.5,0,.5,.5,0,-.5,.5,0]),3));g.setIndex([0,1,2,0,2,3]);const ib=new T.InstancedInterleavedBuffer(d,8,1);g.setAttribute('a',new T.InterleavedBufferAttribute(ib,4,0));g.setAttribute('b',new T.InterleavedBufferAttribute(ib,4,4));g.instanceCount=n;
  const u={A:{value:A},B:{value:B},C:{value:C},lead:{value:-1},time:{value:0},lit:{value:-1},busy:{value:1},dark:{value:1},hero:{value:0},alpha:{value:1},gate:{value:.02},fog:{value:0},fogCol:{value:new T.Vector3(1,1,1)}};
  const m=new T.Mesh(g,new T.ShaderMaterial({uniforms:u,...OVER,vertexShader:`attribute vec4 a,b;varying vec2 q;varying vec4 va,vb;varying float dist;void main(){q=position.xy;va=a;vb=b;vec4 mv=modelViewMatrix*vec4(a.xy+position.xy*vec2(1016.,656.),0.,1.);dist=-mv.z;gl_Position=projectionMatrix*modelViewMatrix*vec4(a.xy+position.xy*vec2(1016.,656.),0.,1.);}`,
    fragmentShader:`uniform sampler2D A,B,C;uniform float time,lit,busy,dark,hero,alpha,gate,fog,lead;uniform vec3 fogCol;varying float dist;varying vec2 q;varying vec4 va,vb;
     vec3 lin(vec3 c){return mix(c/12.92,pow((c+.055)/1.055,vec3(2.4)),step(.04045,c));}
     void main(){vec2 p=q*vec2(1016.,656.);vec2 h=abs(p)-vec2(500.,320.)+18.;float d=length(max(h,0.))+min(max(h.x,h.y),0.)-18.;float w=max(fwidth(d),.0001);float in1=smoothstep(w,-w,d);if(vb.w>.5&&hero>.5)discard;
      vec2 uv=clamp(p/vec2(1000.,640.)+.5,.002,.998);float id=va.z;vec2 cell=vec2(mod(id,6.),3.-floor(id/6.));uv=(cell+uv)/vec2(6.,4.);float phase=fract(time*.21+va.w);vec3 t=lin(mix(texture2D(A,uv).rgb,texture2D(B,uv).rgb,step(.45,phase)));
      float on=smoothstep(0.,.5,lit-vb.z-va.w*1.6);float pop=on*(1.-smoothstep(.5,2.6,lit-vb.z-va.w*1.6));
      // behind dark glass: someone is typing, and nobody is there to read it
      vec4 k=texture2D(C,uv);float run=fract(time*(.050+.045*vb.x)+vb.y),pr=.30+run*.86;if(lead>=0.&&vb.w>.5)pr=lead;float seen=step(k.g,pr)*(1.-smoothstep(1.11,1.16,pr)),fresh=exp(-max(pr-k.g,0.)*46.)*step(.012,k.g);
      float fl=smoothstep(.35,1.,sin(time*(.55+vb.x*.8)+vb.y*40.)*.5+.5)*step(.20,vb.x);if(vb.z<1.6)fl=max(fl,.62);if(vb.w>.5)fl=1.;float bz=vb.w>.5?busy:smoothstep(vb.y*.86,vb.y*.86+.14,busy);
      vec3 dk=vec3(.0030,.0036,.0028)+vec3(.0036,.0046,.0032)*fl*bz+vec3(.80,.94,.74)*k.r*seen*fl*bz*(.30+1.05*fresh);dk+=vec3(.10,.12,.09)*(1.-smoothstep(0.,2.5,abs(d+1.)))*.22;
      vec3 c=mix(dk*dark,t+vec3(.10,.16,.02)*pop,on);float fo=1.-smoothstep(0.,3.,lit-vb.z);c=mix(mix(fogCol,vec3(.0042,.005,.004),fo),c,exp(-pow(max(dist*fog,0.),1.6)));float a=in1*alpha;gl_FragColor=vec4(c*a,a);}`}));m.frustumCulled=false;const sc=new T.Scene();sc.add(m);
  // the ground between the windows: night until the wave has passed over it
  const fu={lit:u.lit,fog:u.fog,fogCol:u.fogCol,alpha:{value:1},edge:{value:1}},floorMesh=new T.Mesh(new T.PlaneGeometry(NX*GX*1.6,NY*GY*1.6),new T.ShaderMaterial({uniforms:fu,...OVER,vertexShader:'varying vec2 w;varying float dist;void main(){w=position.xy;vec4 mv=modelViewMatrix*vec4(position.xy,0.,1.);dist=-mv.z;gl_Position=projectionMatrix*mv;}',
    fragmentShader:`varying vec2 w;varying float dist;uniform float lit,fog,alpha,edge;uniform vec3 fogCol;void main(){float r=length(vec2(w.x/${GX.toFixed(1)}*1.1,w.y/${GY.toFixed(1)}));float on=smoothstep(0.,2.4,lit-r);vec3 dk=vec3(.0042,.005,.004);vec3 c=mix(dk,vec3(.80,.825,.765),on);float d=lit-r-.4,e=exp(-pow(d*(d>0.?.55:2.4),2.))*step(.01,lit)*edge;c=mix(c,vec3(.680,1.,.114),e*.95);c=mix(mix(dk,fogCol,on),c,exp(-pow(max(dist*fog,0.),1.6)));gl_FragColor=vec4(c*alpha,alpha);}`}));floorMesh.frustumCulled=false;const fs=new T.Scene();fs.add(floorMesh);
  return{GX,GY,NX,NY,floor(c,o){u.lit.value=o.lit;u.fog.value=o.fog||0;u.fogCol.value.set(...(o.fogCol||[1,1,1]));fu.alpha.value=o.alpha??1;fu.edge.value=o.edge??1;gl.setRenderTarget(hdr);gl.render(fs,c)},draw(c,o){u.fog.value=o.fog||0;u.fogCol.value.set(...(o.fogCol||[1,1,1]));for(const f of['time','lit','busy','dark','hero','alpha','lead'])u[f].value=o[f]??{time:0,lit:-1,busy:1,dark:1,hero:0,alpha:1,lead:-1}[f];gl.setRenderTarget(hdr);gl.render(sc,c)}}}
