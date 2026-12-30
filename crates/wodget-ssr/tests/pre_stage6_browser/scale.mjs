async (k,dense)=>{
  if(!crossOriginIsolated)throw Error('timing unavailable');
  const root=document.querySelector('main');
  const {mount}=await import(k?'/dom-shell.mjs':'/reference.mjs');
  const t=performance.now(),app=await mount(root,{config:k?'/manifest.json':'/reference.json'});
  const ms=performance.now()-t,nodes=root.querySelectorAll(dense?'button,span':'button'),clicks=[];
  const button=root.querySelector('button');
  for(let i=0;i<10;i++){
    const start=performance.now();button.click();clicks.push((performance.now()-start)*1000);
  }
  const stats=app.getStats(),last=nodes[nodes.length-1].textContent;
  app.unmount();
  return {count:nodes.length,last,mount:ms,clicks,live:root.childNodes.length,
    frames:stats.frameApplyCount,memory:stats.actorMemoryBytes+stats.brokerMemoryBytes,
    retained:stats.activeEffectMappings+stats.terminalEffectMappings};
}
