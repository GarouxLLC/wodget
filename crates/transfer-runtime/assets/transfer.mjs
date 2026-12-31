// Trusted shell only. Never endow an actor with the helper, port or buffers.
const encode = new TextEncoder(), decode = new TextDecoder("utf-8", {fatal:true});
const gestures = new WeakSet();
const deny = () => { throw new Error("TRANSFER_REJECTED"); };
const prototype = Object.freeze(Object.create(null, {
  toJSON: {value:deny}, [Symbol.toPrimitive]: {value:deny}
}));
async function pinned(bytes, expected) {
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  if (expected.length !== hash.length || !hash.every((n,i) => n === expected[i])) deny();
}

// The loader pins this module and supplies an independent deployment record.
// No lazy fallback to an ordinary actor when the helper cannot be installed.
export async function installTransfer(pins, moduleBytes, packageBytes, root, render) {
  const image = new Uint8Array(packageBytes).slice();
  const module = new Uint8Array(moduleBytes).slice();
  const init = encode.encode(JSON.stringify(pins));
  pins = JSON.parse(decode.decode(init));
  await Promise.all([pinned(module,pins.module),pinned(image,pins.image)]);
  const {instance:{exports:w}} = await WebAssembly.instantiate(module,{});
  if (w.transfer_version() !== 1) deny();
  function write(bytes, rest) {
    const n = bytes.length + (rest?.length || 0);
    const p = w.transfer_buffer(n);
    if (!p) deny();
    const b = new Uint8Array(w.memory.buffer,p,n);
    b.set(bytes);
    if (rest) b.set(rest,bytes.length);
  }
  write(init,image);
  if (w.transfer_install(init.length) !== 0) deny();
  const start = 12 + new DataView(image.buffer).getUint32(8,true);
  let project = null;
  if (pins.path === "WebSes") {
    if (typeof Compartment !== "function" || typeof harden !== "function") deny();
    project = new Compartment().evaluate(decode.decode(image.subarray(start)));
  } else if (pins.path === "WebStatic") {
    // Static builds supply the compiler's own function. No dynamic evaluation.
    project = render.projection;
    if (Function.prototype.toString.call(project) !== decode.decode(image.subarray(start)).trim()) deny();
  }
  let live=false, applying=false, closed=false, sequence=0, picking=null;
  let aliases=new WeakMap();
  const steps=new WeakMap();
  let timer;
  function send(message, step) {
    if (closed) deny();
    const predecessor=step===undefined ? 0n : steps.get(step);
    if (predecessor===undefined) deny();
    write(encode.encode(JSON.stringify(message)));
    const n = w.transfer_step(BigInt(Math.floor(performance.now()/1000)),predecessor);
    if (n<0) deny();
    const result = JSON.parse(decode.decode(new Uint8Array(w.memory.buffer,w.transfer_buffer(0),n)));
    live=result.live;
    if (result.cursor) steps.set(result,BigInt(result.cursor));
    delete result.cursor;
    clearTimeout(timer);
    if (live && !result.frame && result.deadline!==null) {
      timer=setTimeout(pump,Math.max(0,result.deadline*1000-performance.now()));
    }
    if(result.status==="retired") { closed=true; aliases=new WeakMap(); picking=null; }
    return result;
  }
  function pump() {
    if(closed || applying || !live) return;
    for(;;) {
      const result=send({op:"Poll"});
      if(result.status==="quiet") return;
      if(result.status==="refused") picking=null;
      render.observe?.(result);
      if(closed || !live) return;
    }
  }
  function turn(message, state, step) {
    if (applying || (message.op!=="Mount" && !live)) deny();
    const result=send(message,step);
    if (!result.frame) return result;
    const {key,count,bytes}=result.frame;
    const leaves=result.rows.map(()=>Object.freeze(Object.create(prototype)));
    const rows=result.rows.map(({metadata,field},i)=>Object.freeze({...metadata,[field]:leaves[i]}));
    let outcome=0, applied=0, retained=0, tx;
    applying=true;
    try {
      // prepare must have no external effects. apply reports the actual
      // synchronous patch count. An exception after entry means partial DOM.
      const candidate=state?.(rows);
      tx=render.prepare(project ? project(candidate) : new Uint8Array(bytes),count,candidate);
      retained=tx.retained ?? 0;
      if (!Number.isInteger(retained) || retained<0 || retained>=2**rows.length) deny();
      outcome=2;
      applied=tx.apply();
      if (applied===count) outcome=1;
      else applied=0;
    } catch {
      retained=0;
    }
    try {
      const ack=send({op:"Ack",key,result:outcome,applied,retained});
      if (outcome===1 && ack.live) {
        if (ack.status==="published") {
          aliases=new WeakMap();
          let slot=0;
          leaves.forEach((leaf,i)=>{if (retained & (1<<i)) aliases.set(leaf,[key,slot++]);});
        }
        tx.commit();
      } else tx?.rollback?.();
      return ack;
    } catch (error) {
      if (!closed) send({op:"Close"});
      closed=true; aliases=new WeakMap(); picking=null;
      throw error;
    } finally { applying=false; queueMicrotask(pump); }
  }
  return Object.freeze({
    mount:state=>turn({op:"Mount"},state),
    choose(event,port,multiple) {
      if (!live || applying || picking || !root.isConnected || !(event instanceof Event) ||
          !event.isTrusted || event.type!=="click" || !event.currentTarget ||
          !root.contains(event.currentTarget) || !navigator.userActivation.isActive ||
          gestures.has(event)) deny();
      gestures.add(event);
      const result=send({op:"Pick",serial:++sequence,trusted:true,active:true,port,multiple});
      if (result.status!=="open") deny();
      const request={};
      picking=request;
      return (rows,projection,state)=>{
        if(picking!==request) deny();
        picking=null;
        return turn({op:"Offer",rows,projection},state);
      };
    },
    begin:action=>turn({op:"Begin",action}),
    stage(run,port,file,context,bytes,projection,state){
      const slot=file===null ? null : aliases.get(file);
      if(slot===undefined) deny();
      return turn({op:"Stage",port,slot,context,bytes,projection},state,run);
    },
    cancel:step=>turn({op:"Cancel"},null,step),
    resume:step=>turn({op:"Resume"},null,step),
    finish:(step,projection,state)=>turn({op:"Finish",projection},state,step),
    recover:(step,projection,state)=>turn({op:"Recover",projection},state,step),
    poll(){
      const r=turn({op:"Poll"});
      if(r.status==="refused") picking=null;
      return r;
    },
    close(){
      if (!closed) send({op:"Close"});
      closed=true; picking=null; aliases=new WeakMap();
    }
  });
}
