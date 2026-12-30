
  let hostStep=null, frameActive=false, maxHostFrame=0, maxHostCommands=0;
  const hostMetrics={calls:0,copied:0};
  const observations=[];
  let closedTotals=null;
  // Nested native input is queued until acknowledgement, so this belongs
  // exclusively to the active frame and can be cleared at either exit.
  const frameSync=new Map();
  let interrupted=false, drainingObservations=false;

  let activeTicket=null, capturing=false;
  // DOM writes can transfer focus between actors. Ask the pending
  // session before retaining a snapshot. Never keep the native Event.
  function deferObservation(actor,key,lid,within,event,name,flags){
    if(!frameActive)return false;
    if(capturing || interrupted || !activeTicket){
      interrupted=true;
      return true;
    }
    capturing=true;
    try{
      const slot=actorSlots[actor],owner=slot.binding,listener=slot.listeners.get(key);
      const type=within===null?name:'focuswithin';
      const r=hostStep.nested(activeTicket,owner,lid,observations.length,event?.cancelable,type);
      if(r.tag===REJECT)closedTotals=r.totals();
      else r.end();
      if(r.tag!==WORK){
        interrupted=true;
        return true;
      }
      const bytes=within===null?encodeDomEvent(lid,name,flags,event):null;
      observations.push({slot,key,lid,within,bytes,owner,listener});
    }catch{
      // A listener exception does not propagate through dispatchEvent.
      interrupted=true;
    }finally{
      capturing=false;
      // The setter can still call getStats before it returns. Detach the
      // interrupted channel now, before the outer write unwinds.
      if(interrupted)disposeFrameSession();
    }
    return true;
  }

  function drainObservations(){
    if(drainingObservations)return;
    drainingObservations=true;
    try{
      for(let i=0;i<observations.length && !stats.disposed;i++){
        const {slot,key,lid,within,bytes,owner,listener}=observations[i];
        if(!listener || slot.faulted || slot.binding!==owner || slot.listeners.get(key)!==listener)continue;
        if(!bytes){dispatchJsonEventForActor(slot.idx,lid,{within});continue;}
        try{
          const res=callWasm(slot.ex,'actor','actor_dispatch_event',bytes);
          stats.eventCount++;
          if(res.rc>=0)applyFrame(res.out,null,false,slot.idx);
        }catch(err){hostFrameFault(slot,err);}
      }
    }finally{
      observations.length=0;
      drainingObservations=false;
    }
  }

  function newFrameState(){ return { binding:null, turn:1n, resources:new Set() }; }

  function registerFrameSlots(bytes){
    if(config.host_abi_version!==ABI || hostStep)throw Error('HOST_ABI_MISMATCH');
    const step=new HostChannel(brokerEx,hostMetrics);
    guard(!relayEnabled || relaySessionReady);
    const flags=confirmReplay?STRICT:0;
    const r=networkEnabled?step.bind(bytes,flags|4,relayNames(),routeTable(step)):
      relayEnabled?step.bind(bytes,flags|3,relayNames()):step.bind(bytes,flags|2);
    if(r.tag===REJECT){
      const duplicate=r.b();
      r.end();
      if(duplicate)conflictingSurface('duplicate declared slot');
      invalidSurface('invalid surface declaration');
    }
    guard(r.tag===BOUND && r.u()===actorSlots.length);
    for(const slot of actorSlots){
      const owner=r.take(20).slice();
      guard(new DataView(owner.buffer).getUint32(8,true)===slot.idx);
      slot.binding=owner;
    }
    maxHostFrame=r.u();
    maxHostCommands=r.u();
    const explicit=r.u(),total=r.u(),declared=[];
    for(let i=0;i<total;i++){
      const slot_id=r.s(),actor_idx=r.u();
      swapOwners.set(slot_id,actor_idx);
      if(i<explicit){
        slotOwners.set(slot_id,actor_idx);
        declared.push({slot_id,actor_idx});
      }
    }
    r.end();
    hostStep=step;
    return declared;
  }

  function clearFrameState(slot){
    const owner=slot.binding;
    slot.binding=null;
    if(!owner || !hostStep)return;
    try{
      const r=hostStep.retire(owner);
      if(r.tag===CLEANUP){
        guard(r.y()===1);
        for(const byte of owner)guard(r.y()===byte);
      }else guard(r.tag===STALE);
      r.end();
    }catch(err){
      // The slot is already fenced. Stop its siblings before continuing
      // local view, timer and reader cleanup in isolateActorFault.
      hostFrameFault(null,err);
    }
  }

  function disposeFrameSession(){
    observations.length=0;
    const step=hostStep;
    hostStep=null;
    if(!step)return;
    const r=step.dispose();
    if(r.tag===CLEANUP){
      guard(r.y()===0);
      closedTotals=r.totals();
    }else{
      guard(r.tag===STALE);
      r.end();
    }
  }

  function canClearFaultRoot(root,actor){
    if(!isActiveActorRoot(root) || subtreeHasForeignActor(root,actor))return false;
    // A setter can move the entire root inside another actor. Walking
    // upward from one of its children would stop at the inner root.
    return root===rootEl || nodeActorIdx(root.parentNode)<0;
  }

  function ownsFaultRoots(slot){
    // Only walk the live handles on a fault. A moved node may no longer
    // be under any of the original roots, so checking roots alone misses it.
    for(const root of actorRoots.get(slot.idx)||[]){
      if(!canClearFaultRoot(root,slot.idx))return false;
    }
    for(const node of slot.nodes.values()){
      if((node.isConnected || rootEl.contains(node)) && !canMutateActorNode(node,slot.idx))return false;
    }
    return true;
  }

  function quarantineActor(slot,err){
    isolateActorFault(slot.idx,'frame',String(err.message||err));
    try{
      for(const el of actorRoots.get(slot.idx)||[]){
        if(!canClearFaultRoot(el,slot.idx))continue;
        if(el._slotId)el.replaceChildren();
        else el.remove();
      }
    }finally{
      actorRoots.delete(slot.idx);
      slot.nodes.clear();
    }
  }

  function hostFrameFault(slot,err){
    if(slot && hostStep){
      try{
        const isolated=ownsFaultRoots(slot);
        const r=hostStep.request(OBSERVE,22,(_,a,p)=>{
          a[p]=FAULT_SCOPE;
          a.set(slot.binding,p+1);
          a[p+21]=isolated?1:0;
        });
        r.end();
        if(r.tag===RETIRE)return quarantineActor(slot,err);
      }catch(failure){err=failure;}
    }
    // A lost acknowledgement or ambiguous live ownership fences the
    // entire session before any disposal callback can reenter it.
    try{disposeFrameSession();}catch{}
    for(const other of actorSlots){
      try{quarantineActor(other,err);}catch(failure){recordError('quarantine',String(failure));}
    }
  }
