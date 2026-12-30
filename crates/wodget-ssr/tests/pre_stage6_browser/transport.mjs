(async()=>{
  const {mount}=await import('/dom-shell.mjs'), root=document.querySelector('main');
  const pause=()=>new Promise(r=>setTimeout(r,10));
  const summaries=[];
  const bytes=new Uint8Array(await (await fetch('/gateway.wasm')).arrayBuffer());
  const expectedDigest=await (await fetch('/gateway.digest')).text();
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
      'direct-cred-digest','cap-cred-override','wasm-cred-missing',
      'direct-cred-duplicate','direct-cred-invalid','direct-cred-large',
      'cap-cred-accessor','cap-cred-name','direct-cred-late','direct-cred-declaration',
      'direct-cred-width','direct-cred-rejected']){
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
        route.wire_plan={schema_version:2,body:{},responses:[{
          status:mode==='wire-missing'?201:200,body:'empty',variant:'saved',
          effect:mode==='wire-negative-invalid'?'not_applied':'applied',
        }]};
      }
    }
    if(mode.endsWith('-budget')){
      for(const route of config.routes)if(route.kind==='mutation')route.request_bytes=1;
    }
    const confined=mode.startsWith('wasm-');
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
        if(path==='/api/load'){
          if(mode==='direct-load-unavailable')return new Response('{}',{status:503});
          if(mode==='disposed')await new Promise(resolve=>{release=resolve;});
          return Response.json(injected?{data:{label:'loaded'}}:{label:'loaded'});
        }
        if(mode.endsWith('lost'))throw Error('synthetic transport error');
        if(mode.endsWith('-invalid'))return new Response('{');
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
      summaries.push({mode,calls,armed,badHeaders,acquired,attached,checks:s.brokerValidatedCredentials,
        timers:timers.size,inFlight:s.inFlight,
        clicks:root.querySelector('.alpha-clicks')?.textContent,
        active:s.activeEffectMappings,terminal:s.terminalEffectMappings,faults:s.isolatedActorFaults,
        error:s.error,last:s.lastErrors,dispatches:s.dispatches});
      app.unmount();
    }finally{window.setTimeout=schedule;window.clearTimeout=clear;}
  }
  return summaries;
})()
