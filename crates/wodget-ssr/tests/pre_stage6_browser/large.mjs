async (k,grid)=>{
  const root=document.querySelector('main');
  const {mount}=await import(k?'/dom-shell.mjs':'/reference.mjs');
  const app=await mount(root,{config:k?'/manifest.json':'/reference.json'});
  const samples=[];
  if(!grid)root.querySelector('.seed-btn').click();
  const buttons=(grid?['.bump-btn']:['.ins-btn','.rev-btn','.rem-btn']).map(q=>root.querySelector(q));
  for(let i=0;i<10;i++){
    const now=performance.now();
    for(const b of buttons)b.click();
    samples.push(performance.now()-now);
  }
  const stats=app.getStats(),nodes=root.querySelectorAll(grid?'.cell':'.row-item');
  const last=grid?root.querySelector('.tick-out').textContent:nodes[0]?.textContent;
  app.unmount();
  return {samples,length:nodes.length,last,retained:stats.activeEffectMappings+stats.terminalEffectMappings,
    children:root.childNodes.length,memory:stats.actorMemoryBytes+stats.brokerMemoryBytes};
}
