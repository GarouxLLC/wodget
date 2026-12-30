// Diagnostic page only. Replay a single actual counter update on its own
// broker. Use the original WASM exports inside the timed batches. Each
// staged iteration models a successful text assignment with a fresh ticket.
// No actor, DOM write, shell callbacks or per-export clocks in the loop.
(async (profile,long) => {
  if(!crossOriginIsolated)throw Error('high-resolution timing unavailable');
  async function capture(module,config,staged) {
    const root=document.body.appendChild(document.createElement('main'));
    const {mount}=await import(module);
    const instantiate=WebAssembly.instantiate;
    const reserve=staged?'broker_host_input_ptr':'broker_wfrm_input_ptr';
    const send=staged?'broker_host_step':'broker_validate_frame';
    let broker,ptr,record=false;
    const requests=[];
    try {
      WebAssembly.instantiate=async (...args)=>{
        const instance=await instantiate(...args);
        const ex=instance.exports;
        if(!ex[send])return instance;
        broker=ex;
        const exports=Object.assign(Object.create(null),ex);
        exports[reserve]=n=>(ptr=ex[reserve](n));
        exports[send]=(...params)=>{
          if(record){
            if(!staged && params[0]!==0)throw Error('counter actor');
            requests.push(new Uint8Array(ex.memory.buffer,ptr,params.at(-1)).slice());
          }
          return ex[send](...params);
        };
        return {exports};
      };
      const app=await mount(root,{config});
      const button=root.querySelector('button');
      record=true;
      button.click();
      record=false;
      if(button.textContent!=='1' || requests.length!==(staged?2:1))throw Error('capture');
      return {app,broker,requests,root};
    } finally {
      WebAssembly.instantiate=instantiate;
    }
  }

  function runner({broker:ex,requests:[request,ack]}) {
    const bytes=new Uint8Array(ex.memory.buffer);
    function snapshot(reply){
      if(ex.memory.buffer!==bytes.buffer || ex.broker_output_len()!==reply.length)throw Error('size');
      const start=ex.broker_output_ptr();
      reply.set(bytes.subarray(start,start+reply.length));
    }
    if(!ack){
      const reply=new Uint8Array(5), result=new DataView(reply.buffer);
      return ()=>{
        const p=ex.broker_wfrm_input_ptr(request.length);
        if(!p)throw Error('reserve');
        bytes.set(request,p);
        if(ex.broker_validate_frame(0,request.length)!==1)throw Error('validate');
        snapshot(reply);
        if(reply[0]!==1 || result.getUint32(1,true)!==1)throw Error('count');
      };
    }
    const header=new DataView(request.buffer);
    let turn=header.getBigUint64(32,true);
    const apply=new Uint8Array(71), batch=new DataView(apply.buffer);
    const ticket=apply.subarray(12,48);
    const work=new Uint8Array(61), publication=new DataView(work.buffer);
    function step(input,reply){
      const p=ex.broker_host_input_ptr(input.length);
      if(!p)throw Error('reserve');
      bytes.set(input,p);
      if(ex.broker_host_step(input.length)!==1)throw Error('step');
      snapshot(reply);
    }
    return ()=>{
      header.setBigUint64(32,++turn,true);
      step(request,apply);
      if(batch.getUint16(6,true)!==102 || batch.getBigUint64(32,true)!==turn ||
         batch.getUint32(48,true)!==1 || batch.getUint16(52,true)!==3 ||
         batch.getUint32(66,true)!==1 || apply[70]!==49)throw Error('expected one text update');
      ack.set(ticket,12);
      step(ack,work);
      if(publication.getUint16(6,true)!==104 || publication.getUint32(12,true)!==1 ||
         publication.getUint32(57,true)!==0)throw Error('publication');
    };
  }

  // A fresh instance has already applied the recorded click. Time the next
  // nine transactions before a large replay loop can warm the broker.
  if(profile!==undefined){
    const sample=profile?await capture('/dom-shell.mjs','/manifest.json',true)
                        :await capture('/reference.mjs','/reference.json',false);
    try {
      const execute=runner(sample), times=[];
      for(const n of long?[9,90,900]:[9]){
        const start=performance.now();
        for(let j=0;j<n;j++)execute();
        times.push((performance.now()-start)*1000/n);
      }
      const [request,ack]=sample.requests;
      if(ack && ack.length!==53)throw Error('finish size');
      return {frame:Array.from(request.subarray(profile?46:0)),times};
    } finally {
      sample.app.unmount();
      sample.root.remove();
    }
  }

  const reference=await capture('/reference.mjs','/reference.json',false);
  const staged=await capture('/dom-shell.mjs','/manifest.json',true);
  try {
    const frame=reference.requests[0], [prepare,finish]=staged.requests;
    if(prepare.length!==frame.length+46 || finish.length!==53 ||
       !frame.every((v,i)=>prepare[46+i]===v))throw Error('different frames');
    const run=[runner(reference),runner(staged)], samples=[[],[]];
    const count=10000;
    for(let i=0;i<36;i++)for(const k of [i%2,1-i%2]){
      const execute=run[k], start=performance.now();
      for(let j=0;j<count;j++)execute();
      const elapsed=performance.now()-start;
      if(i>=5)samples[k].push(elapsed*1e6/count);
    }
    return {bytes:frame.length,samples};
  } finally {
    staged.app.unmount();
    reference.app.unmount();
  }
})
