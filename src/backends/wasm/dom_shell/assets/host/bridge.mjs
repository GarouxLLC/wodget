
const decoder = new TextDecoder('utf-8',{fatal:true,ignoreBOM:true});
class Read {
  constructor(size){
    this.bytes=new Uint8Array(size);
    this.view=new DataView(this.bytes.buffer);
    this.source=null;
    this.ticket=null;
    this.pos=0;
    this.tag=0;
  }
  snapshot(buffer,offset){
    // Broker output can move independently of memory growth. Cache only
    // the view. Always copy fresh bytes before exposing a reply.
    const src=this.source;
    if(!src || src.buffer!==buffer.buffer || src.byteOffset!==offset)
      this.source=buffer.subarray(offset,offset+this.bytes.length);
    this.bytes.set(this.source);
  }
  checkOwner(owner){
    guard(this.pos===12 && owner.length===20);
    for(let i=0;i<20;i++)if(this.bytes[12+i]!==owner[i])throw Error('binding');
  }
  retirement(owner){
    this.checkOwner(owner);
    this.pos+=20;
    const status=this.u()|0,index=this.u();
    this.end();
    return {status,index};
  }
  readTicket(owner,turn){
    this.checkOwner(owner);
    guard(this.bytes.length>=48 && this.view.getBigUint64(32,true)===turn);
    this.pos=48;
    return this.ticket??=this.bytes.subarray(12,48);
  }
  take(n){const p=this.pos;if(n>this.bytes.length-p)throw Error('truncated');this.pos+=n;return this.bytes.subarray(p,p+n);}
  end(){if(this.pos!==this.bytes.length)throw Error('trailing bytes');}
  wide(){const n=this.view.getBigUint64(this.pos,true);this.pos+=8;return n;}
  total(){
    const low=this.u(),high=this.u();
    guard(high<=0x1fffff);
    return low+high*4294967296;
  }
  totals(){
    const values=[this.total(),this.total(),this.total(),this.total()];
    this.end();
    return values;
  }
  u(){const n=this.view.getUint32(this.pos,true);this.pos+=4;return n;}
  short(){const n=this.view.getUint16(this.pos,true);this.pos+=2;return n;}
  y(){return this.view.getUint8(this.pos++);}
  b(){const v=this.y();if(v>1)throw Error('bool');return v!==0;}
  s(){return decoder.decode(this.take(this.u()));}
  textRange(frame){
    const offset=this.u(),len=this.u();
    guard(offset<=frame.length && len<=frame.length-offset);
    return decoder.decode(frame.subarray(offset,offset+len));
  }
  v(){const k=this.y();if(k>7)throw Error('prop');return [k,k===0?this.s():this.b()];}
  r(){const count=this.u();if(count>(this.bytes.length-this.pos)/4)throw Error('count');return Array.from({length:count},()=>this.u());}
}
function guard(ok){if(!ok)throw Error('host protocol');}

class HostChannel {
  #ex;
  #metrics;
  #memory=null;
  #buffer=null;
  #view=null;
  // Stats observations during a write cannot overwrite a pending ticket.
  #scratch=[];
  // Only the broker decides which observation is legal or terminal.
  #ordinals=new Map();
  constructor(ex,metrics){
    guard(ex.broker_host_abi_version()===ABI);
    this.#ex=ex;
    this.#metrics=metrics;
  }
  #observation(id,event,n,write){
    const seq=this.#ordinals.get(id);
    if(seq===undefined)return {tag:STALE};
    const reply=this.#call(OBSERVE,13+n,(v,a,p)=>{
      a[p]=event;v.setUint32(p+1,id,true);v.setBigUint64(p+5,seq,true);
      write(v,a,p+13);
    });
    if(reply.tag===WORK)this.#ordinals.set(id,seq+1n);
    return reply;
  }
  // Refresh the views on growth, including growth inside a broker step.
  #refresh(){
    if(this.#memory===this.#ex.memory.buffer)return;
    this.#memory=this.#ex.memory.buffer;
    this.#buffer=new Uint8Array(this.#memory);
    this.#view=new DataView(this.#memory);
  }
  #begin(tag,bodyLen){
    const len=12+bodyLen;
    const p=this.#ex.broker_host_input_ptr(len)>>>0;
    guard(p!==0);
    this.#refresh();
    this.#view.setUint32(p,0x54534857,true);
    this.#view.setUint16(p+4,ABI,true);
    this.#view.setUint16(p+6,tag,true);
    this.#view.setUint32(p+8,bodyLen,true);
    return p+12;
  }
  #call(tag,bodyLen,write){
    const p=this.#begin(tag,bodyLen);
    write(this.#view,this.#buffer,p);
    return this.#send(tag,bodyLen);
  }
  #send(tag,bodyLen){
    const len=bodyLen+12;
    const rc=this.#ex.broker_host_step(len);
    if(rc!==1)throw Error('host step '+tag+' rejected ('+rc+')');
    const offset=this.#ex.broker_output_ptr()>>>0, size=this.#ex.broker_output_len()>>>0;
    this.#refresh();
    guard(offset<=this.#buffer.length && size<=this.#buffer.length-offset);
    let r=this.#scratch[tag];
    if(!r || r.bytes.length!==size){
      r=new Read(size);
      if(size<=1024)this.#scratch[tag]=r;
    }
    r.snapshot(this.#buffer,offset);
    this.#metrics.calls++;this.#metrics.copied+=size+len;
    const v=r.view;
    guard(v.getUint32(0,true)===0x54534857 && v.getUint16(4,true)===ABI && v.getUint32(8,true)===size-12);
    r.pos=12;
    // Consume before the next call with this request tag. The reply
    // and its tag share the lifetime of the checked snapshot.
    r.tag=v.getUint16(6,true);
    return r;
  }
  bind(slots,profile,names=null,transport=null){
    return this.#call(BIND,13+slots.length+(names?4+names.length:0)+(transport?4+transport.length:0),(v,a,p)=>{
      v.setBigUint64(p,1n,true);a[p+8]=profile;
      if(names){v.setUint32(p+9,names.length,true);a.set(names,p+13);p+=4+names.length;}
      if(transport){v.setUint32(p+9,transport.length,true);a.set(transport,p+13);p+=4+transport.length;}
      v.setUint32(p+9,slots.length,true);a.set(slots,p+13);
    });
  }
  next(cursor){
    return this.#call(OBSERVE,9,(v,a,p)=>{a[p]=NEXT_RELAY;v.setBigUint64(p+1,cursor,true);});
  }
  deliveryResult(mode,owner,cursor,outcome){
    return this.#call(OBSERVE,31,(v,a,p)=>{
      a[p]=DELIVERY_RESULT;a[p+1]=mode;a.set(owner,p+2);
      v.setBigUint64(p+22,cursor,true);a[p+30]=outcome;
    });
  }
  adopt(ticket,roots){
    return this.#call(ADOPT,36+roots.length,(_,a,p)=>{a.set(ticket,p);a.set(roots,p+36);});
  }
  match(owner,turn,bytes,kind=MATCH_REPLAY){
    return this.#call(OBSERVE,33+bytes.length,(v,a,p)=>{
      a[p]=kind;a.set(owner,p+1);v.setBigUint64(p+21,turn,true);
      v.setUint32(p+29,bytes.length,true);a.set(bytes,p+33);
    });
  }
  replace(owner,idx){
    return this.#call(OBSERVE,25,(v,a,p)=>{a[p]=REPLACE_ACTOR;a.set(owner,p+1);v.setUint32(p+21,idx,true);});
  }
  held(owner){return this.#call(OBSERVE,21,(_,a,p)=>{a[p]=RELEASE_HELD;a.set(owner,p+1);});}
  snapshots(owner){return this.#call(OBSERVE,21,(_,a,p)=>{a[p]=RESTORE_SNAPSHOTS;a.set(owner,p+1);});}
  observeSubtree(owner,event,bytes){
    return this.#call(OBSERVE,25+bytes.length,(v,a,p)=>{
      a[p]=event;a.set(owner,p+1);v.setUint32(p+21,bytes.length,true);a.set(bytes,p+25);
    });
  }
  prepare(owner,turn,frame,mode=0,cursor=null){
    const n=34+frame.length+(cursor===null?0:8);
    let p=this.#begin(PREPARE,n);
    this.#buffer.set(owner,p);this.#view.setBigUint64(p+20,turn,true);this.#view.setUint16(p+28,mode,true);
    if(cursor!==null){this.#view.setBigUint64(p+30,cursor,true);p+=8;}
    this.#view.setUint32(p+30,frame.length,true);this.#buffer.set(frame,p+34);
    return this.#send(PREPARE,n);
  }
  finish(ticket,i,failed){
    const n=failed?49:41,p=this.#begin(FINISH,n);
    this.#buffer.set(ticket,p);this.#view.setUint32(p+36,i,true);this.#buffer[p+40]=failed?1:0;
    if(failed){this.#view.setUint32(p+41,i,true);this.#view.setUint32(p+45,1,true);}
    return this.#send(FINISH,n);
  }
  reserve(id){guard(!this.#ordinals.has(id));this.#ordinals.set(id,1n);}
  release(id){this.#ordinals.delete(id);}
  hostResult(id,event,attempt){
    return this.#observation(id,event,event===HOST_REFUSED?4:0,(v,a,p)=>{
      if(event===HOST_REFUSED)v.setUint32(p,attempt,true);
    });
  }
  response(id,event,attempt,bytes){
    return this.#observation(id,event,4+bytes.length,(v,a,p)=>{
      v.setUint32(p,attempt,true);a.set(bytes,p+4);
    });
  }
  body(id,phase,bytes){
    return this.#observation(id,HOST_BODY,5+bytes.length,(v,a,p)=>{
      a[p]=phase;
      v.setUint32(p+1,bytes.length,true);a.set(bytes,p+5);
    });
  }
  nested(ticket,target,lid,queued,cancelable,name){
    const bytes=new TextEncoder().encode(name);
    const r=this.#call(OBSERVE,66+bytes.length,(v,a,p)=>{
      a[p]=NESTED_INPUT;
      a.set(ticket,p+1);
      a.set(target,p+37);
      v.setUint32(p+57,lid,true);
      v.setUint32(p+61,queued,true);
      a[p+65]=cancelable?1:0;
      a.set(bytes,p+66);
    });
    return r;
  }
  counts(){
    const r=this.#call(OBSERVE,1,(v,a,p)=>{a[p]=EFFECT_COUNTS;});
    guard(r.tag===WORK);
    return {pending:r.u(),totals:r.totals()};
  }
  retire(owner){
    return this.#call(DISPOSE,25,(v,a,p)=>{a[p]=1;a.set(owner,p+1);v.setUint32(p+21,0,true);});
  }
  dispose(){
    this.#ordinals.clear();
    return this.#call(DISPOSE,5,(v,a,p)=>{a[p]=0;v.setUint32(p+1,0,true);});
  }
}

function decodeBatch(r,maxBytes,frame,owner,turn){
  const ticket=r.readTicket(owner,turn);
  const count=r.u();
  const remaining=r.bytes.length-r.pos;
  guard(count<=262144 && remaining<=maxBytes && count*10<=remaining);
  const ops=new Array(count);
  for(let i=0;i<count;i++){
    const tag=r.short(),size=r.u(),end=r.pos+size;
    guard(end<=r.bytes.length && r.u()===i);
    ops[i]=command(tag,r,frame);
    guard(r.pos===end);
  }
  r.end();
  return {ticket,ops};
}

