async (k,alias)=>{
    if(!crossOriginIsolated)throw Error('high-resolution timing unavailable');
    const root=document.querySelector('main');
    const {mount}=await import((k?'/dom-shell.mjs':'/reference.mjs')+alias);
    const start=performance.now();
    const app=await mount(root,{config:k?'/manifest.json':'/reference.json'});
    const ms=performance.now()-start;
    const [a,b]=root.querySelectorAll('button'),clicks=[];
    for(let i=0;i<10;i++){
      const t=performance.now();a.click();clicks.push((performance.now()-t)*1000);
    }
    const stats=app.getStats();
    app.unmount();
    return {ms,clicks,alpha:a.textContent,beta:b.textContent,frames:stats.frameApplyCount,
      terminal:stats.terminalEffectMappings,live:root.childNodes.length,brokerBytes:stats.brokerMemoryBytes};
}
