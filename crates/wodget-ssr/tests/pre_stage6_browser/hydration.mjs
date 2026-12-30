(async()=>{
  const {mount}=await import('/dom-shell.mjs');
  const html=await (await fetch('/fixture')).text();
  const summaries=[];
  for(const mode of ['strict','reject','mismatch','recover','exact','overflow','late','latePhysical']){
    const doc=new DOMParser().parseFromString(html,'text/html');
    for(const script of doc.body.querySelectorAll('script[type=module]'))script.remove();
    const main=document.querySelector('main');
    main.innerHTML=doc.body.innerHTML;
    const root=main.querySelector('[data-wodget-ssr=true]');
    // The streamed result legitimately replaces the loading template.
    // Capture the adopted button before the second actor can recover.
    let alpha=null,early=null;
    if(mode==='recover'||mode==='mismatch')root.querySelector('.beta-msg').textContent='different';
    const swaps = [];
    let provisional, current;
    const probe = (admit, slot, tag) => {
      const fragment = document.createDocumentFragment();
      fragment.append(document.createElement(tag));
      try {
        admit(slot, fragment);
        return 'ok';
      } catch (error) {
        return String(error).includes('SSR_SWAP_REJECTED') ? 'denied' : String(error);
      }
    };
    globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ = (target, admit) => {
      if (target !== root) return;
      current = admit;
      if (!admit) return;
      if (!admit.resolveSlot) {
        provisional = admit;
        swaps.push(probe(admit, 'a0', 'span'), probe(admit, 'ghost', 'span'),
          probe(admit, 'a1', 'script'), probe(admit, 'a1', 'span'));
      }
    };
    let calls=0,inside=null,count=-1,confirmed=0;
    const opts={config:'/manifest.json',onFrameCommit:event=>{
      if(event.actorIdx===0 && !alpha){
        alpha=root.querySelector('.alpha-btn');
        alpha.click();
        early=root.querySelector('.alpha-clicks').textContent;
      }
    },transport:{fetch:async(url,init)=>{
      if(String(url).includes('/api/')){calls++;throw Error('unexpected dispatch');}
      return fetch(url,init);
    }}};
    opts.validateContext = async () => {
      await Promise.resolve();
      if (mode === 'recover') {
        swaps.push(current?.resolveSlot ? 'mounted' : 'stale',
          probe(current, 'a0', 'span'), probe(current, 'a1', 'script'));
      } else if (current) {
        swaps.push('premature registration');
      }
      return true;
    };
    if(mode!=='recover')opts.confirmReplay=receipt=>{
      confirmed++;
      if(!Object.isFrozen(receipt)||!Object.isFrozen(receipt.consumed))throw Error('mutable receipt');
      count=receipt.consumed.length;
      if(['exact','overflow','late','latePhysical'].includes(mode)){
        const input=document.createElement('textarea');
        input.dataset.wodgetCid='synthetic-edit';
        root.append(input);
        input.value='é'.repeat(32768)+(mode==='overflow'?'x':'');
        input.dispatchEvent(new Event('input',{bubbles:true}));
        if(mode==='late'||mode==='latePhysical')root.contains=function(node){
          delete root.contains;
          input.value+=mode==='latePhysical'?'x'.repeat(1048577):'x';
          input.dispatchEvent(new Event('input',{bubbles:true}));
          input.remove();
          return root.contains(node);
        };
        else input.remove();
      }
      alpha.click();
      inside=root.querySelector('.alpha-clicks').textContent;
      return mode!=='reject';
    };
    try{
      const app=await mount(root,opts);
      if (provisional) swaps.push(probe(provisional, 'a0', 'span'));
      alpha.click();
      const stats=app.getStats();
      summaries.push({mode,swaps,early,inside,calls,count,confirmed,clicks:root.querySelector('.alpha-clicks')?.textContent,
        label:root.querySelector('.alpha-label')?.textContent,beta:root.querySelector('.beta-msg')?.textContent,
        same:alpha===root.querySelector('.alpha-btn'),fallback:stats.hydrationFallback,terminal:stats.terminalEffectMappings,
        faults:stats.isolatedActorFaults,hydrated:stats.hydrated});
      app.unmount();
    }catch(err){summaries.push({mode,inside,calls,count,confirmed,code:err.code,error:String(err),trace:String(err.stack).slice(0,480)});}
  }
  delete globalThis.__WODGET_REGISTER_SWAP_ADMITTER__;
  return summaries;
})()
