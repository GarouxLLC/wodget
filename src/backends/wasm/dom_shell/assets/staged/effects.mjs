
  function unlinkResource(slot,id){
    slot.resources.delete(id);
    if(hostStep)hostStep.release(id);
  }

  function cleanupResource(id,cancel){
    if(cancel){
      cancelBrokerEffect(id);
      const ctrl=inFlightCtrl.get(id);
      inFlightCtrl.delete(id);
      if(ctrl)ctrl.abort();
    }
    if(typeof historyWatchers!=='undefined')historyWatchers.delete(id);
    clearTimeout(timers.get(id));
    timers.delete(id);
  }

  function releaseResource(slot,id,cancel=false){
    unlinkResource(slot,id);
    cleanupResource(id,cancel);
  }

  function clearActorEffects(actorIdx){
    const slot=actorSlots[actorIdx];
    if(slot)for(const id of slot.resources)releaseResource(slot,id,true);
  }

  function clearAllEffects(){
    for(const slot of actorSlots)clearActorEffects(slot.idx);
  }

  function effectStats(disposed,n){
    const live=disposed?0:actorSlots.reduce((sum,s)=>sum+s.resources.size,0);
    return {activeEffectMappings:n,localToShellMappings:n,persistentEffectMappings:n,
      terminalEffectMappings:Math.max(0,n-live),orphanedLocalMappings:Math.max(0,live-n)};
  }

  function fireTimer(slot,id){
    if(!slot.faulted && slot.resources.has(id))deliverHost(id,OBSERVE_TIMER,'null');
  }

  function hostTarget(id,event,serial=0){
    if(!hostStep || stats.disposed)return null;
    try{
      const r=hostStep.hostResult(id,event,serial);
      if(r.tag===STALE)return null;
      const owner=r.take(20),local=r.u();
      const deliver=event===OBSERVE_TIMER || event===HOST_FAILURE || event===HOST_VALUE || event===HOST_COMPLETE;
      const cursor=deliver?r.wide():0n;
      const persistent=event!==OBSERVE_TIMER && r.b();
      const ambiguous=event===HOST_FAILURE && r.b();
      const attempt=event===HOST_SEND?r.u():0;
      r.end();
      const slot=actorSlots[new DataView(owner.buffer,owner.byteOffset).getUint32(8,true)];
      guard(r.tag===WORK && slot.binding.every((value,i)=>owner[i]===value) && slot.resources.has(id));
      if(deliver){
        guard(cursor!==0n);
        if(!persistent)releaseResource(slot,id);
      }
      return {slot,local,persistent,ambiguous,attempt,cursor};
    }catch(err){hostFrameFault(null,err);return null;}
  }

  function markShellEffectPersistent(id){
    guard(hostTarget(id,HOST_LIVE)?.persistent);
  }

  function deliverHost(id,event,value,message,tagged=false){
    const target=hostTarget(id,event);
    if(!target)return false;
    const {slot,local}=target;
    const error=event===HOST_FAILURE;
    if(error && target.ambiguous)value='unknown_completion';
    if(error)recordError(value,message);
    try{
      const w=new BW(128);
      w.u32(local);
      w.str(value);
      if(error||tagged)w.str(message);
      const fn=error?'actor_deliver_error':tagged?'actor_deliver_tagged_response':'actor_deliver_response';
      return executeActorDelivery(slot,PREPARE_EFFECT,target.cursor,fn,w.out());
    }catch(err){hostFrameFault(slot,err);return false;}
  }

  function deliverJson(id,val){
    return deliverHost(id,HOST_VALUE,typeof val==='string'?val:JSON.stringify(val));
  }
  function deliverError(id,code,message){return deliverHost(id,HOST_FAILURE,code,message);}

  function reserveResources(slot,effects){
    // Publish every mapping before a synchronous abort can reenter.
    for(const [kind,id] of effects){
      if(kind===2)unlinkResource(slot,id);
      else {hostStep.reserve(id);slot.resources.add(id);}
    }
    for(const [kind,id] of effects)if(kind===2)cleanupResource(id,true);
  }

  function startResources(slot,effects,triggerEvent){
    for(const [kind,id,arg,body,routeSlot,opKind,driver] of effects){
      if(kind===2 || !slot.resources.has(id))continue;
      if(kind===4){
        void startTransport({id,actor:slot.idx,op:arg,body,routeSlot,opKind,driver});
      }else if(kind===1 || kind===5){
        if(!brokerAdmitHostOp(slot.idx,arg) || !Object.hasOwn(config.host_ops,arg)){
          stats.blockedAttacks++;
          deliverError(id,'denied','host operation denied for actor');
          continue;
        }
        if(kind===5){
          guard(config.host_ops[arg].adapter==='history_watch' && typeof historyWatchers!=='undefined');
          historyWatchers.set(id,{op:arg,cfg:config.host_ops[arg].configuration||{}});
          markShellEffectPersistent(id);
          continue;
        }
        runHostOp({id,actor:slot.idx,op:arg,body},config.host_ops[arg],triggerEvent)
          .catch(err=>deliverError(id,'unavailable',String(err)));
      }else{
        try{timers.set(id,setTimeout(()=>fireTimer(slot,id),arg));}
        catch(err){hostFrameFault(slot,err);throw err;}
      }
    }
  }

  function applyFrameForActor(actor,bytes,event,defer){
    return applyFrame(bytes,event,defer,actor);
  }
