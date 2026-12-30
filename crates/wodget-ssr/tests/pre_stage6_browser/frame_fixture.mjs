// Equal-length replies can reuse the reader but must always replace
// both tag and contents. Observe must leave a pending Prepare intact.
function checkReplyLifetime(){
  const memory=new WebAssembly.Memory({initial:1});
  let base=256,kind=APPLY,value=1;
  const metrics={calls:0,copied:0};
  const channel=new HostChannel({
    memory,
    broker_host_abi_version:()=>ABI,
    broker_host_input_ptr:()=>32,
    broker_host_step(){
      const view=new DataView(memory.buffer,base,48);
      view.setUint32(0,0x54534857,true);
      view.setUint16(4,ABI,true);
      view.setUint16(6,kind,true);
      view.setUint32(8,kind===WORK?36:4,true);
      view.setUint32(12,value,true);
      if(kind===WORK)view.setUint32(20,1,true);
      return 1;
    },
    broker_output_ptr:()=>base,
    broker_output_len:()=>kind===WORK?48:16,
  },metrics);
  const prepare=()=>channel.prepare(new Uint8Array(20),1n,new Uint8Array());
  const pending=prepare();
  kind=WORK;value=2;
  const observed=channel.counts();
  guard(observed.pending===2 && observed.totals[0]===4294967296);
  guard(pending.tag===APPLY && pending.u()===1);
  pending.end();
  for(const change of ['same','move','grow']){
    if(change==='move')base+=64;
    if(change==='grow')memory.grow(1);
    kind=kind===RETIRE?APPLY:RETIRE;
    value++;
    const next=prepare();
    guard(next===pending && next.tag===kind && next.u()===value);
    next.end();
  }
  guard(channel.hostResult(99,HOST_LIVE).tag===STALE && metrics.calls===5);
}

window.runHost=async function(){
  checkReplyLifetime();
  const owner=new Uint8Array(20).fill(7);
  function ticket(size){
    const check=new Read(size);
    check.bytes.set(owner,12);
    check.view.setBigUint64(32,1n,true);
    check.pos=12;
    return check;
  }
  guard(decodeBatch(ticket(52),1024,null,owner,1n).ops.length===0);
  for(const size of [47,48,51,52]){
    const check=ticket(size);
    let invalid=false;
    try{decodeBatch(check,1024,null,owner,size===52?2n:1n);}catch{invalid=true;}
    guard(invalid);
  }
  const check=ticket(40);
  check.bytes[31]^=1;
  let wrongActor=false;
  try{check.retirement(owner);}catch{wrongActor=true;}
  guard(wrongActor);
  for(const value of ['', 'A\0B', '12345678', '123456789', 'abcé', '\uFEFFa', '🙂']){
    const bytes=new TextEncoder().encode(value);
    const r=new Read(5+bytes.length);
    r.view.setUint32(0,bytes.length,true);
    r.bytes.set(bytes,4);
    r.bytes[4+bytes.length]=42;
    guard(r.s()===value && r.y()===42);
    r.end();
  }
  for(const bytes of [[2,0,0,0,65],[2,0,0,0,65,255],[1,0,0,0,195]]){
    const r=new Read(bytes.length);
    r.bytes.set(bytes);
    let invalid=false;
    try{r.s();}catch{invalid=true;}
    guard(invalid);
  }
  const module=await WebAssembly.compileStreaming(fetch('/broker.wasm'));
  const [slots,mount,click,update,remove]=frames;
  const long=new Uint8Array(await (await fetch('/long.frame')).arrayBuffer());
  async function attempt(fail){
    const root=document.querySelector('main');
    const timers=[];
    let events=0,accepted=null;
    const ex=(await WebAssembly.instantiate(module,{})).exports;
    const host=createFixtureHost(ex,root,slots,(id,flags,e)=>{
      guard(id===17 && e.type==='click');
      events++;
      accepted=host.run(click);
    },(id,delay)=>timers.push([id,delay]));
    const initial=host.metrics.calls;
    guard(host.run(mount));
    const button=root.firstChild;
    // Removing the anchor externally makes the final insert fail after a text write.
    if(fail)button.firstChild.remove();
    button.click();
    guard(accepted===!fail);
    const text=root.textContent;
    const calls=host.metrics.calls-initial;
    const copied=host.metrics.copied;
    let meanUs=0,textChars=0,textCopyBytes=0;
    if(!fail){
      guard(host.run(long));
      textCopyBytes=host.metrics.copied-copied;
      textChars=button.lastChild.data.length;
      guard(button.lastChild.data==='é'.repeat(131072));
      for(let i=0;i<100;i++)guard(host.run(update));
      const start=performance.now();
      for(let i=0;i<1000;i++)guard(host.run(update));
      meanUs=performance.now()-start;
      guard(host.run(remove));
    }
    button.click();
    host.close();
    return {events,timers,text,calls,copied,live:root.childNodes.length,meanUs,textChars,textCopyBytes};
  }
  return {ok:await attempt(false),failed:await attempt(true)};
};
