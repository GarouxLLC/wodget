
  function replayReply(r){
    if(r.tag===REJECT){
      const message=r.s();
      r.end();
      if(message.startsWith('SSR_REPLAY_DENIED'))throw Error(message);
      throw new HydrationMismatchError(message);
    }
    guard(r.tag===WORK);
    return r;
  }

  function indexReplayScripts(prefix){
    const scripts=document.querySelectorAll('script[type="application/json"][data-wodget-replay], script[type="application/wodget-replay+json"]');
    const others=Array.from(document.querySelectorAll('[data-wodget-ssr="true"][data-wodget-dom-prefix]')).filter(el=>el!==rootEl);
    const w=new BW(128);
    w.u8(INDEX_REPLAY);
    w.str(prefix);
    w.u8(rootEl===document.getElementById('app'));
    w.u32(others.length);
    for(const el of others)w.str(el.getAttribute('data-wodget-dom-prefix'));
    w.u32(scripts.length);
    for(const el of scripts){
      w.u8(el.hasAttribute('data-wodget-prefix'));
      w.str(el.getAttribute('data-wodget-prefix'));
      w.str(el.getAttribute('data-wodget-replay'));
    }
    const bytes=w.out();
    const r=replayReply(hostStep.request(OBSERVE,bytes.length,(_,a,p)=>a.set(bytes,p)));
    const groups=actorSlots.map(()=>[]);
    for(let i=r.u();i;i--)groups[r.u()].push(scripts[r.u()]);
    r.end();
    return groups;
  }

  function collectActorReplayBlock(slot,scripts){
    const w=new BW(128);
    w.u32(scripts.length);
    for(const el of scripts)w.str(el.textContent);
    const r=replayReply(observeHostSubtree(hostStep,slot.binding,READ_REPLAY,w.out()));
    const plan=r.take(r.u()).slice();
    const items=Array.from({length:r.u()},()=>JSON.parse(r.s()));
    r.end();
    return {plan,items};
  }
