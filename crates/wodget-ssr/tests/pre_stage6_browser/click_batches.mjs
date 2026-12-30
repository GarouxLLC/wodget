// Separate diagnostic. Use the actual click path without wrapping exports.
// One clock pair per interval keeps individual timer quantization out of
// the longer batches. Surround the long series with two identical short
// series on new mounts in the same page, using the same module URLs.
async (staged,long)=>{
  if(!crossOriginIsolated)throw Error('high-resolution timing unavailable');
  const root=document.querySelector('main');
  const {mount}=await import(staged?'/dom-shell.mjs':'/reference.mjs');
  const app=await mount(root,{config:staged?'/manifest.json':'/reference.json'});
  try{
    const [counter,sibling]=root.querySelectorAll('button');
    const times=[];
    const count=long?1000:10;
    for(const n of long?[1,9,90,900]:[1,9]){
      const start=performance.now();
      for(let i=0;i<n;i++)counter.click();
      times.push((performance.now()-start)*1000/n);
    }
    const stats=app.getStats();
    if(counter.textContent!==String(count) || sibling.textContent!=='10' ||
       stats.frameApplyCount!==count+2 || stats.terminalEffectMappings!==0 ||
       stats.isolatedActorFaults!==0)throw Error('counter batch mismatch');
    return times;
  }finally{
    app.unmount();
    if(root.childNodes.length)throw Error('retained counter');
  }
}
