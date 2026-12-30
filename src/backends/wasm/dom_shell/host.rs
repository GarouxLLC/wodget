//! The candidate is emitted only on explicit request by the Rust browser harness.
//! All DOM commands use the shared operand schema. This code never reads WFRM.

use std::fmt::Write;
use wodget_dom_vocab::host::*;

pub fn emit() -> String {
    let mut out = codec();
    out.push_str(FIXTURE);
    out
}

pub(super) fn codec() -> String {
    let mut out = String::new();
    writeln!(out, "const ABI={VERSION}, BIND={BIND}, PREPARE={PREPARE}, FINISH={FINISH}, DISPOSE={DISPOSE}, BOUND={BOUND}, APPLY={APPLY}, WORK={WORK}, RETIRE={RETIRE}, CLEANUP={CLEANUP};").unwrap();
    out.push_str("function command(tag,r,frame){ switch(tag){\n");
    for &op in RANGED_COMMANDS {
        let fields = COMMANDS[usize::from(op)]
            .strip_suffix('s')
            .expect("range requires a final string");
        write!(out, "case {}:return [{op}", u16::from(op) | TEXT_REF).unwrap();
        for field in fields.chars() {
            write!(out, ",r.{field}()").unwrap();
        }
        out.push_str(",r.textRange(frame)];\n");
    }
    for (tag, fields) in COMMANDS.iter().enumerate() {
        write!(out, "case {tag}:return [{tag}").unwrap();
        for field in fields.chars() {
            write!(out, ",r.{field}()").unwrap();
        }
        out.push_str("];\n");
    }
    out.push_str("default:throw Error('unknown command');}}\n");
    writeln!(out,"const OBSERVE={OBSERVE},OBSERVE_TIMER={OBSERVE_TIMER},EFFECT_COUNTS={EFFECT_COUNTS},STALE={STALE};").unwrap();
    writeln!(
        out,
        "const HOST_VALUE={HOST_VALUE},HOST_FAILURE={HOST_FAILURE},HOST_LIVE={HOST_LIVE};"
    )
    .unwrap();
    writeln!(out, "const NEXT_RELAY={NEXT_RELAY},PREPARE_STORE={PREPARE_STORE},PREPARE_INVALIDATION={PREPARE_INVALIDATION},PREPARE_EFFECT={PREPARE_EFFECT},DELIVERY_RESULT={DELIVERY_RESULT};").unwrap();
    writeln!(
        out,
        "const HOST_SEND={HOST_SEND},HOST_REFUSED={HOST_REFUSED},HOST_COMPLETE={HOST_COMPLETE},HOST_BODY={HOST_BODY},HOST_EVALUATE={HOST_EVALUATE},HOST_MATCH={HOST_MATCH},HOST_STREAM_START={HOST_STREAM_START};"
    )
    .unwrap();
    writeln!(out,"const STRICT={STRICT},ADOPT={ADOPT},INSPECT={INSPECT},REJECT={REJECT},PREPARE_INSPECT={PREPARE_INSPECT},PREPARE_REPLAY={PREPARE_REPLAY},MATCH_REPLAY={MATCH_REPLAY},RELEASE_HELD={RELEASE_HELD},REPLACE_ACTOR={REPLACE_ACTOR},SEED_SNAPSHOT={SEED_SNAPSHOT},RESTORE_SNAPSHOTS={RESTORE_SNAPSHOTS},CHECK_SWAP={CHECK_SWAP},PLAN_REPLAY={PLAN_REPLAY},MAX_REPLAY_STEPS={MAX_REPLAY_STEPS};").unwrap();
    writeln!(out,"const RESPONSE_VALUE={RESPONSE_VALUE},RESPONSE_FAILED={RESPONSE_FAILED},RESPONSE_END={RESPONSE_END},RESPONSE_MISMATCH={RESPONSE_MISMATCH},RESPONSE_UNKNOWN={RESPONSE_UNKNOWN};").unwrap();
    out.push_str(BRIDGE);
    writeln!(out, "const DRIVER_DENIED={DRIVER_DENIED};").unwrap();
    out
}

const BRIDGE: &str = r#"
const decoder = new TextDecoder('utf-8',{fatal:true,ignoreBOM:true});
class Read {
  constructor(size){
    this.bytes=new Uint8Array(size);
    this.view=new DataView(this.bytes.buffer);
    this.source=null;
    this.ticket=null;
    this.pos=0;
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
    if(seq===undefined)return [STALE,null];
    const reply=this.#call(OBSERVE,13+n,(v,a,p)=>{
      a[p]=event;v.setUint32(p+1,id,true);v.setBigUint64(p+5,seq,true);
      write(v,a,p+13);
    });
    if(reply[0]===WORK)this.#ordinals.set(id,seq+1n);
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
    return [v.getUint16(6,true),r];
  }
  bind(slots,profile=1,names=null,transport=null){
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
  match(owner,turn,bytes){
    return this.#call(OBSERVE,33+bytes.length,(v,a,p)=>{
      a[p]=MATCH_REPLAY;a.set(owner,p+1);v.setBigUint64(p+21,turn,true);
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
  body(id,eof,bytes){
    return this.#observation(id,HOST_BODY,5+bytes.length,(v,a,p)=>{
      a[p]=eof?1:0;
      v.setUint32(p+1,bytes.length,true);a.set(bytes,p+5);
    });
  }
  counts(){
    return this.#call(OBSERVE,1,(v,a,p)=>{a[p]=EFFECT_COUNTS;});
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

"#;

const FIXTURE: &str = r#"
function executor(root,actor,onEvent){
  const nodes=new Map(), listeners=new Map();
  const node=id=>{const el=nodes.get(id);guard(el && (!el.isConnected || root.contains(el)));return el;};
  function forget(id){
    for(const [name,fn] of listeners.get(id)||[])nodes.get(id)?.removeEventListener(name,fn);
    listeners.delete(id);
    nodes.delete(id);
  }
  function listen(id,name,lid,flags){
    const el=node(id),map=listeners.get(id)||new Map();
    const old=map.get(name);
    if(old){el.removeEventListener(name,old);map.delete(name);}
    if(!lid)return;
    const fn=e=>{
      if(nodes.get(id)!==el||map.get(name)!==fn||!root.contains(el))return;
      onEvent(lid,flags,e);
    };
    map.set(name,fn);
    listeners.set(id,map);
    el.addEventListener(name,fn);
  }
  function apply([tag,id,x,y,z]){
    switch(tag){
      case 0:guard(actor===x && (!nodes.has(id)||nodes.get(id)===root));nodes.set(id,root);break;
      case 1:nodes.set(id,y?document.createElementNS('http://www.w3.org/2000/svg',x):document.createElement(x));break;
      case 2:nodes.set(id,document.createTextNode(x));break;
      case 3:node(id).data=x;break;
      case 7:listen(id,x,y,z);break;
      case 8:node(id).insertBefore(node(x),y?node(y):null);break;
      case 9:node(id).remove();for(const released of x)forget(released);break;
      default:throw Error('unsupported fixture command');
    }
  }
  function dispose(){
    for(const [id,el] of nodes){
      if(el!==root && el.parentNode===root)el.remove();
      forget(id);
    }
  }
  return {apply,dispose};
}

function createFixtureHost(ex,root,slots,onEvent,recordTimer){
  const metrics={calls:0,copied:0};
  const step=new HostChannel(ex,metrics);
  const [result,reply]=step.bind(slots);
  guard(result===BOUND && reply.u()===1);
  const owner=reply.take(20).slice(),maxFrame=reply.u(),maxBytes=reply.u();
  reply.end();
  const dom=executor(root,0,onEvent);
  let turn=1n,busy=false,closed=false;
  function close(){
    if(closed)return;
    closed=true;
    try{guard(step.dispose()[0]===CLEANUP);}finally{dom.dispose();}
  }
  function fail(){closed=true;dom.dispose();}
  function run(frame){
    guard(!busy && !closed && frame.length<=maxFrame);
    busy=true;
    try{
      const [tag,r]=step.prepare(owner,turn,frame);
      if(tag===RETIRE){r.retirement(owner);fail();return false;}
      guard(tag===APPLY);
      const {ticket,ops}=decodeBatch(r,maxBytes,frame,owner,turn);
      let i=0,failed=false;
      try{
        for(;i<ops.length;i++)dom.apply(ops[i]);
      }catch{
        failed=true;
      }
      const [outcome,work]=step.finish(ticket,i,failed);
      if(outcome===RETIRE){work.retirement(owner);fail();return false;}
      guard(outcome===WORK && work.u()===ops.length);
      work.take(28);
      const count=work.u(),timers=[];
      for(let j=0;j<count;j++){
        guard(work.short()===3 && work.u()===8);
        timers.push([work.u(),work.u()]);
      }
      work.end();
      turn++;
      for(const args of timers)recordTimer(...args);
      return true;
    }catch(err){fail();throw err;}
    finally{busy=false;}
  }
  return {run,close,metrics};
}
"#;
