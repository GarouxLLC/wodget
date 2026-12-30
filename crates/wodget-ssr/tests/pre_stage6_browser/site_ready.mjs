(async()=>{
    for(let i=0;i<1000 && !globalThis.__WODGET_SITE__;i++){
      if(document.getElementById('app')?.textContent.startsWith('This page could not start'))break;
      await new Promise(resolve=>setTimeout(resolve,5));
    }
    const ms=performance.now(), app=globalThis.__WODGET_SITE__;
    const root=document.getElementById('app');
    if(!app)throw Error(root?.textContent.slice(0,200)||'site missing');
    const s=app.getStats();
    const loads=[...performance.getEntriesByType('navigation'),...performance.getEntriesByType('resource')]
      .filter(e=>e.encodedBodySize>0)
      .map(e=>[new URL(e.name).pathname,e.encodedBodySize,e.transferSize]);
    for(const path of ['/index.html','/host.js','/app/dom-shell.mjs','/app/manifest.json',
        '/app/actor-0.wir','/runtime/actor_wasm_runtime.wasm','/runtime/fetch_broker_wasm.wasm']){
        if(!loads.some(e=>e[0]===path))throw Error('missing transfer '+path);
    }
    globalThis.startupResources=[loads];
    const ok=root.textContent.includes('Playground');
    app.unmount();
    return {ok,ms,frames:s.frameApplyCount,patches:s.patchTotal,hydrated:s.hydrated,
      fallback:s.hydrationFallback,faults:s.isolatedActorFaults,terminal:app.getStats().terminalEffectMappings,
      memory:s.actorMemoryBytes+s.brokerMemoryBytes};
})()
