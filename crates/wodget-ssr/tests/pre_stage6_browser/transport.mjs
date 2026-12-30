(async()=>{
  const {mount}=await import('/dom-shell.mjs'), root=document.querySelector('main');
  const pause=()=>new Promise(r=>setTimeout(r,10));
  const summaries=[];
  const credentialSizes=new Map();
  const bytes=new Uint8Array(await (await fetch('/gateway.wasm')).arrayBuffer());
  const expectedDigest=await (await fetch('/gateway.digest')).text();
  const chunks=new Uint8Array(await (await fetch('/chunks.wasm')).arrayBuffer());
  const chunkDigest=await (await fetch('/chunks.digest')).text();
  const names=WebAssembly.Module.exports(await WebAssembly.compile(chunks)).map(e=>e.name);
  if(names.includes('cap_on_response') || !names.includes('cap_on_chunk')) throw Error('chunk fixture');
  const plan={version:1,ops:[{op_id:0,kind:'http',origin_id:1,method:'POST',
    credentials:0,path_template:'/api/load',fixed_headers:[['content-type','application/json']],
    body_mode:'json_arg',max_body_bytes:65536,max_response_bytes:262144,response_unwrap:'data'}]};
  for(const mode of ['ok','lost','refused','disposed','cap','cap-lost','cap-header-throw',
      'neutral-ok','neutral-refused','neutral-unknown','neutral-mismatch',
      'cap-neutral-ok','cap-neutral-refused','cap-neutral-mismatch',
      'cap-neutral-throw','cap-neutral-wrong-code','cap-neutral-thrown-code',
      'cap-neutral-suppressed','cap-neutral-second-denied','cap-local-denial',
      'direct-budget','direct-neutral-invalid','direct-neutral-negative-invalid',
      'direct-load-unavailable','wire-negative-invalid','wire-applied-invalid','wire-missing',
      'direct-neutral-headers-refused','direct-neutral-negative-mismatch',
      'wasm-ok','wasm-budget','wasm-lost','wasm-refused','wasm-unknown',
      'wasm-neutral-ok','wasm-neutral-mismatch','wasm-neutral-refused',
      'wasm-neutral-wrong-refused','wasm-neutral-headers-refused',
      'direct-cred-ok','wasm-cred-ok','cap-cred-ok','direct-cred-origin',
      ...['direct','wasm','cap'].flatMap(driver=>
        ['exact-ok','short','base','overflow'].map(kind=>driver+'-cred-'+kind)),
      'direct-cred-digest','cap-cred-override','wasm-cred-missing',
      'direct-cred-duplicate','direct-cred-invalid','direct-cred-large',
      'cap-cred-accessor','cap-cred-name','direct-cred-late','direct-cred-declaration',
      'direct-cred-width','direct-cred-rejected','cap-duplicate-issue','cap-buffer-parallel-ok',
      'wasm-single-ok','wasm-single-neutral-ok','wasm-single-tail',
      'wasm-single-empty','wasm-single-two','wasm-single-limit',
      ...['direct','wasm','cap'].flatMap(driver=>
        ['ok','bytes','staging','chunks'].map(kind=>driver+'-buffer-'+kind))]){
    // Synthetic host metadata exercises WHST independently of policy lowering.
    const config=await (await fetch('/manifest.json')).json();
    const credential=mode.includes('-cred-');
    const marker='local-fixture-value';
    let acquired=0, attached=0, release=null;
    if(credential){
      const save=config.routes.find(route=>route.kind==='mutation');
      Object.assign(save,{
        origin:location.origin,
        destination:mode.endsWith('-origin')?'https://example.invalid':location.origin,
        plan_digest:mode.endsWith('-digest')?'bad':'1'.repeat(64),
        credential_headers:{'x-local-key':marker.length},
      });
      if(mode.endsWith('-declaration'))save.credential_headers={'Bad Header':10};
      if(mode.endsWith('-width'))save.credential_headers={'x-local-key':2**32+marker.length};
      if(mode.endsWith('-base'))save.request_bytes=1;
      if(mode.endsWith('-overflow'))save.request_bytes=2**32+65536;
      if(mode.endsWith('-exact-ok') || mode.endsWith('-short')){
        const size=credentialSizes.get(mode.split('-')[0]);
        if(!size)throw Error('missing measured credential request');
        save.request_bytes=size-Number(mode.endsWith('-short'));
      }
    }
    function getCredentials(req){
      acquired++;
      if(!credential || !Object.isFrozen(req) || !Object.isFrozen(req.headers) ||
         req.headers['x-local-key']!==marker.length || req.signal.aborted)
        throw Error('invalid credential request');
      if(mode.endsWith('-late'))return new Promise(resolve=>{
        release=()=>resolve({'x-local-key':marker});
      });
      if(mode.endsWith('-rejected'))throw Error(marker);
      if(mode.endsWith('-missing'))return {};
      if(mode.endsWith('-duplicate'))return {'x-local-key':marker,'X-Local-Key':marker};
      if(mode.endsWith('-invalid'))return {'x-local-key':'line\nbreak'};
      if(mode.endsWith('-large'))return {'x-local-key':marker+'!'};
      if(mode.endsWith('-accessor'))return {get 'x-local-key'(){badHeaders++;return marker;}};
      if(mode.endsWith('-name'))return {'x-other':marker};
      return {'X-Local-Key':marker};
    }
    if(mode.includes('neutral')){
      for(const route of config.routes){
        route.transport='neutral';
        route.neutral_responses=[
          {status:200,verdict:'applied',completion:{tag:'ok'}},
          {status:403,verdict:'not_applied',completion:{tag:'failed',code:'denied'}},
          {status:502,verdict:'indeterminate',completion:{tag:'failed',code:'unavailable'}}
        ];
        if(route.kind!=='mutation')continue;
        if(mode.endsWith('mismatch'))
          route.neutral_responses[0].completion.variant='saved';
        if(mode.includes('-negative-'))route.neutral_responses[0].verdict='not_applied';
        if(mode==='wasm-neutral-refused')route.neutral_responses[1].completion.code='forbidden';
        if(mode.endsWith('headers-refused'))route.response_bytes=1;
      }
    }
    const injected=mode.startsWith('cap');
    if(mode.startsWith('wire-')){
      for(const route of config.routes)if(route.kind==='mutation'){
        route.transport='wire';
        route.wire_plan={schema_version:2,body:{},responses:[
          {status:mode==='wire-missing'?201:200,body:'empty',variant:'saved',effect:'applied'},
          {status:409,body:'empty',variant:'refused',effect:'not_applied'},
        ]};
      }
    }
    if(mode.endsWith('-budget')){
      for(const route of config.routes)if(route.kind==='mutation')route.request_bytes=1;
    }
    const confined=mode.startsWith('wasm-');
    const single=mode.startsWith('wasm-single-');
    let beforeEof;
    if(single){
      const save=config.routes.find(route=>route.kind==='mutation');
      save.stream_limits={max_chunk_bytes:3,max_items:mode.endsWith('limit')?1:4};
    }
    const buffered=mode.includes('-buffer-');
    const parallel=mode==='cap-buffer-parallel-ok';
    const completed=[];
    let saves=0;
    let resumeFirst;
    const secondDone=parallel && new Promise(resolve=>{resumeFirst=resolve;});
    const payload=new TextEncoder().encode(JSON.stringify(confined?{data:{ok:true}}:{ok:true}));
    let cancellations=0;
    if(buffered){
      const save=config.routes.find(route=>route.kind==='mutation');
      save.stream_limits={
        max_bytes:mode.endsWith('-bytes')?payload.length:1024,
        staging_bytes:payload.length-Number(mode.endsWith('-staging')),
        max_chunk_bytes:Math.ceil(payload.length/2),
        max_chunks:mode.endsWith('-chunks')?2:3,
      };
    }
    const timers=new Set(), timerMs=59483;
    const schedule=window.setTimeout, clear=window.clearTimeout;
    let armed=0, badHeaders=0;
    for(const route of config.routes)route.deadline_ms=timerMs;
    window.setTimeout=function(fn,ms,...args){
      const id=schedule(fn,ms,...args);
      if(ms===timerMs){timers.add(id);armed++;}
      return id;
    };
    window.clearTimeout=function(id){timers.delete(id);return clear(id);};
    try{
      const capabilities=injected?{
        p_load:{kind:'wasm',bytes,plan,expectedDigest,opId:0},
        p_save:{kind:'js',create(ctx){
          return {async invoke(arg){
            if(mode==='cap-local-denial'){
              try{await ctx.fetch('/api/other',{method:'POST'});}catch{}
              return {ok:true};
            }
            const headers=mode==='cap-header-throw'?{
              entries(){badHeaders++;throw Error('synthetic header conversion');}
            }:{'content-type':'application/json'};
            if(mode==='cap-cred-override')headers['X-Local-Key']='provider';
            if(parallel || mode==='cap-duplicate-issue'){
              const save=async n=>{
                const r=await ctx.transport.fetch('/api/save',{method:'POST',headers,body:JSON.stringify(arg)});
                const value=await r.json();
                completed.push(n);
                return value;
              };
              if(parallel){
                // Distinct invocations. The second releases the first
                // only after spending its own full three-chunk budget.
                const n=++saves;
                try{return await save(n);}
                finally{if(n===2)resumeFirst();}
              }
              // A second mutation on one invocation must fail at Issue.
              const [one,two]=await Promise.allSettled([save(1),save(2)]);
              return {ok:one.status==='fulfilled' && two.status==='rejected'};
            }
            const res=await ctx.transport.fetch('/api/save',{method:'POST',
              headers,body:JSON.stringify(arg)});
            if(mode==='cap-neutral-throw')throw Error('no provider completion');
            if(mode==='cap-neutral-wrong-code')return {tag:'failed',code:'forbidden'};
            if(mode==='cap-neutral-thrown-code')throw Object.assign(Error('declined'),{code:'denied'});
            if(mode==='cap-neutral-suppressed')return {ok:true};
            if(mode==='cap-neutral-second-denied'){
              try{await ctx.fetch('/api/other',{method:'POST'});}catch{}
            }
            if(!res.ok)return {tag:'failed',code:'denied'};
            return res.json();
          }};
        }}
      }:single?{
        p_save:{kind:'wasm',bytes:chunks,expectedDigest:chunkDigest,opId:0,
          plan:{version:1,ops:[{...plan.ops[0],kind:'stream',path_template:'/api/save',response_unwrap:undefined}]}},
      }:confined?{
        p_save:{kind:'wasm',bytes,expectedDigest,opId:0,
          plan:{version:1,ops:[{...plan.ops[0],path_template:'/api/save'}]}},
      }:{};
      const calls=[];
      const fetcher=async(url,options)=>{
        const path=new URL(url,location.href).pathname;
        if(!path.startsWith('/api/'))return fetch(url,options);
        calls.push(path);
        if(new Headers(options.headers).get('x-local-key')===marker)attached++;
        if(path==='/api/save' && mode.endsWith('-cred-ok')){
          const utf8=s=>new TextEncoder().encode(s).length;
          let size=utf8(url)+(options.body?.byteLength||0);
          for(const [name,value] of Object.entries(options.headers))size+=utf8(name)+utf8(value);
          credentialSizes.set(mode.split('-')[0],size);
        }
        if(path==='/api/load'){
          if(mode==='direct-load-unavailable')return new Response('{}',{status:503});
          if(mode==='disposed')await new Promise(resolve=>{release=resolve;});
          return Response.json(injected?{data:{label:'loaded'}}:{label:'loaded'});
        }
        if(single){
          const item='{"ok":true}';
          const body=mode.endsWith('empty')?'':mode.endsWith('tail')?item:
            item+'\n'+(mode.endsWith('ok')?'':item);
          return new Response(new ReadableStream({async start(controller){
            if(body)controller.enqueue(new TextEncoder().encode(body));
            await pause();
            beforeEof=root.querySelector('.alpha-clicks')?.textContent;
            controller.close();
          }}),{headers:{'x-test':'local'}});
        }
        if(buffered){
          const stream=new ReadableStream({
            async start(controller){
              // Three logical chunks across two physical reads.
              controller.enqueue(new Uint8Array());
              if(parallel && calls.length===2)await secondDone;
              controller.enqueue(payload);
              if(!mode.endsWith('-ok'))controller.enqueue(new Uint8Array([32]));
              controller.close();
            },
            cancel(){cancellations++;}
          });
          return new Response(stream,{headers:{'x-test':'local'}});
        }
        if(mode.endsWith('lost'))throw Error('synthetic transport error');
        if(mode.endsWith('-invalid'))return new Response('{',{status:mode==='wire-negative-invalid'?409:200});
        if(mode.endsWith('headers-refused'))return new Response(null,{status:403,headers:{'X-Local':'too large'}});
        if(['cap-neutral-throw','cap-neutral-wrong-code','cap-neutral-thrown-code','cap-neutral-suppressed'].includes(mode))
          return new Response(null,{status:403});
        if(mode.endsWith('refused'))return new Response(null,{status:403});
        if(mode.endsWith('unknown'))return new Response(null,{status:502});
        return Response.json(confined?{data:{ok:true}}:{ok:true});
      };
      const app=await mount(root,{config,assetBase:location.origin+'/',transport:{fetch:fetcher},capabilities,getCredentials});
      if(mode==='disposed'){
        for(let i=0;i<60 && !release;i++)await pause();
        app.unmount();
        if(timers.size)throw Error('retained transport deadline on unmount');
        release();
        await pause();
      }else if(mode!=='direct-load-unavailable'){
        for(let i=0;i<60 && root.querySelector('.alpha-label')?.textContent!=='loaded';i++)await pause();
        if(root.querySelector('.alpha-label')?.textContent!=='loaded')throw Error(JSON.stringify(app.getStats()));
        root.querySelector('.save').click();
        if(parallel)root.querySelector('.save-other').click();
        if(mode==='direct-cred-late'){
          if(!release)throw Error('acquisition never started');
          app.unmount();
          if(timers.size)throw Error('deadline retained during acquisition');
          release();
          await pause();
        }
        for(let i=0;i<60 && app.getStats().activeEffectMappings;i++)await pause();
      }
      const s=app.getStats();
      if(credential && JSON.stringify(s).includes(marker))throw Error('credential in stats');
      summaries.push({mode,beforeEof,calls,completed,armed,badHeaders,acquired,attached,cancellations,checks:s.brokerValidatedCredentials,
        timers:timers.size,inFlight:s.inFlight,
        clicks:root.querySelector('.alpha-clicks')?.textContent,
        other:root.querySelector('.beta-msg')?.textContent,
        active:s.activeEffectMappings,terminal:s.terminalEffectMappings,faults:s.isolatedActorFaults,
        error:s.error,last:s.lastErrors,dispatches:s.dispatches});
      app.unmount();
    }finally{window.setTimeout=schedule;window.clearTimeout=clear;}
  }
  return summaries;
})()
