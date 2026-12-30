(async()=>{
  const {mount}=await import('/dom-shell.mjs'),root=document.querySelector('main');
  const pause=()=>new Promise(r=>setTimeout(r,10));
  const summaries=[];
  const bytes=new Uint8Array(await (await fetch('/gateway.wasm')).arrayBuffer());
  const expectedDigest=await (await fetch('/gateway.digest')).text();
  const plan={version:1,ops:[{op_id:0,kind:'stream',origin_id:1,method:'POST',
    credentials:0,path_template:'/demo-api/chat',fixed_headers:[['content-type','application/json']],
    body_mode:'json_arg',max_body_bytes:65536,max_response_bytes:262144}]};
  for(const confined of [false,true])for(const mode of ['split','bad','cancel','neutral','rejected','chunks','items','empty','staging','partial','slices']){
    const capabilities=confined?{respond:{kind:'wasm',bytes,plan,expectedDigest,opId:0}}:{};
    const config=await (await fetch('/manifest.json')).json();
    if(mode==='chunks'||mode==='items'){
      config.routes[config.op_to_slot.respond].stream_limits={max_chunks:mode==='chunks'?1:10,max_items:mode==='items'?1:10};
    }
    const route=config.routes[config.op_to_slot.respond];
    if(mode==='empty')route.stream_limits={max_chunks:2};
    if(mode==='staging')route.stream_limits={staging_bytes:10};
    if(mode==='partial'||mode==='slices'){
      route.stream_limits={max_chunk_bytes:16,max_chunks:mode==='partial'?1:2};
    }
    if(mode==='neutral'||mode==='rejected'){
      const route=config.routes[config.op_to_slot.respond];
      route.transport='neutral';
      route.neutral_responses=[{status:200,headers:{'x-test':'local'},
        verdict:'applied',completion:{tag:'end'}}];
    }
    let calls=0,reader,cancels=0,atAbort;
    const fetcher=async(url,options)=>{
      if(!new URL(url,location.href).pathname.endsWith('/chat'))return fetch(url,options);
      calls++;
      if(mode==='cancel')options.signal.addEventListener('abort',()=>{
        atAbort=app.getStats();
      },{once:true});
      return new Response(new ReadableStream({start(c){
        reader=c;
        const data=new TextEncoder().encode('{"text":"🌱"}\n{"text":"x"}');
        if(mode==='partial'||mode==='slices'){
          c.enqueue(data);
          if(mode==='slices')c.close();
          return;
        }
        if(mode==='empty')c.enqueue(new Uint8Array());
        c.enqueue(data.slice(0,11));
        if(mode==='staging')return;
        if(mode==='bad'){c.close();return;}
        c.enqueue(data.slice(11));
        if(mode!=='cancel')c.close();
      },cancel(){cancels++;}}),{headers:{'X-Test':mode==='rejected'?'wrong':'local'}});
    };
    const app=await mount(root,{config,capabilities,assetBase:location.origin+'/',transport:{fetch:fetcher}});
    for(let i=0;i<100 && (!calls || (mode==='cancel'?app.getStats().streamItems<1:app.getStats().activeEffectMappings));i++)await pause();
    if(mode==='cancel'){
      root.querySelector('button').click();
      try{reader.close();}catch{}
      await pause();
    }
    const s=app.getStats();
    if(mode==='cancel'){
      for(const key of ['frameApplyCount','patchTotal','actionsTotal','rendersTotal','stateCommitsTotal',
        'activeEffectMappings','terminalEffectMappings','orphanedLocalMappings']){
        if(atAbort?.[key]!==s[key])throw Error('inconsistent abort snapshot '+key+': '+atAbort?.[key]+' vs '+s[key]);
      }
    }
    summaries.push({mode,confined,calls,cancels,items:s.streamItems,active:s.activeEffectMappings,terminal:s.terminalEffectMappings,
      errors:s.lastErrors,completed:s.wasmCapCalls,faults:s.isolatedActorFaults,received:root.textContent.includes('🌱x')});
    app.unmount();
  }
  return summaries;
})()
