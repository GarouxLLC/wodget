(async()=>{
  const root=document.querySelector('main'),observations=[];
  for(const staged of [false,true]){
    const {mount}=await import(staged?'/dom-shell.mjs':'/reference.mjs');
    const config=staged?'/manifest.json':'/reference.json';
    const results=[];
    for(const [status,body] of [
      [200,'{"seq":9007199254740993}'],[409,' \n'],[409,'unexpected'],
      [403,''],[200,new Uint8Array([255])],[409,new Uint8Array([255])]
    ]){
      let calls=0;
      const transport={async fetch(url,init){
        if(new URL(url,location.href).pathname!=='/api/edits')return fetch(url,init);
        if(init.method!=='PATCH')throw Error('wrong method');
        calls++;
        return new Response(body,{status});
      }};
      const app=await mount(root,{config,transport});
      const button=root.querySelector('button');
      button.click();
      for(let i=0;i<60 && button.textContent==='idle';i++)
        await new Promise(resolve=>setTimeout(resolve,0));
      const stats=app.getStats();
      results.push(button.textContent);
      app.unmount();
      if(calls!==1 || root.childNodes.length || stats.isolatedActorFaults ||
         stats.activeEffectMappings || stats.terminalEffectMappings)
        throw Error(JSON.stringify({staged,status,calls,results,last:stats.lastErrors}));
    }
    observations.push(results);
  }
  return observations;
})()
