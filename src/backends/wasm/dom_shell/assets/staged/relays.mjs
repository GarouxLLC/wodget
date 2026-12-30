
  const relayCfg=config.relays;
  let relaySessionReady=false;
  const networkEnabled=typeof routeTable==='function' && config.routes.length>0;
  const relayEnabled=networkEnabled || typeof inspectHydration==='function' || Boolean(relayCfg?.declared_writes?.length || relayCfg?.declared_invalidations?.length);

  function relayNames(){
    const w=new BW(256);
    function dictionary(names){
      const entries=Object.entries(names||{});
      w.u32(entries.length);
      for(const [name,id] of entries){w.str(name);w.u32(id);}
    }
    dictionary(relayCfg.cap_ids);
    dictionary(relayCfg.store_ids);
    const fields=Object.entries(relayCfg.field_ids||{});
    w.u32(fields.length);
    for(const [store,names] of fields){w.str(store);dictionary(names);}
    dictionary(relayCfg.op_ids);
    dictionary(relayCfg.when_tag_ids);
    dictionary(relayCfg.query_ids);
    return w.out();
  }

  const emptyResources=Object.freeze([]);
  function readResources(work,limit){
    const count=work.u();
    if(!count)return emptyResources;
    const effects=[];
    guard(count<=limit);
    for(let i=0;i<count;i++){
      const kind=work.short(),len=work.u(),end=work.pos+len;
      guard(kind>=1 && kind<=5);
      if(kind===4){
        const id=work.u(),slot=work.u(),opKind=work.y(),driver=work.y();
        guard(networkEnabled && slot<routes.length && opKind<=2 && driver<=DRIVER_DENIED);
        effects.push([kind,id,work.s(),work.s(),slot,opKind,driver]);
      }else if(kind===1 || kind===5)effects.push([kind,work.u(),work.s(),work.s()]);
      else effects.push([kind,work.u(),kind===3?work.u():0]);
      guard(work.pos===end);
    }
    return effects;
  }

  function nextDelivery(cursor){
    const [tag,r]=hostStep.next(cursor);
    guard(tag===WORK);
    const writes=r.u(),invalidations=r.u();
    stats.relayStoreWrites+=writes;
    stats.relayQueueOps+=r.u();
    stats.relayInvalidations+=invalidations;
    stats.relaySlotLookups+=r.u();
    const next=r.wide();
    if(!next){r.end();return null;}
    const kind=r.y(),slot=actorSlots[r.u()];
    guard(slot && kind>=1 && kind<=5);
    const item={next,kind,slot};
    if(kind<=2)item.bytes=r.take(r.bytes.length-r.pos);
    if(kind===5){
      item.origin=r.wide();
      item.effects=readResources(r,65536);
    }
    r.end();
    return item;
  }

  function deliverRelay(slot,kind,cursor,bytes){
    const mode=kind===1?PREPARE_STORE:PREPARE_INVALIDATION;
    const fn=kind===1?'actor_deliver_store_update_batch':'actor_deliver_invalidation';
    executeActorDelivery(slot,mode,cursor,fn,bytes);
  }

  // Stream completion is the only scalar delivery. Capture the output
  // before any other call on the instance can invalidate the view.
  function streamResult(ex,local){
    const rc=ex.actor_stream_complete(local);
    const out=new Uint8Array(ex.memory.buffer,ex.actor_output_ptr()>>>0,ex.actor_output_len()>>>0).slice();
    return {rc,out};
  }

  function executeActorDelivery(slot,mode,cursor,fn,input){
    let res,failure;
    try{
      res=fn==='actor_stream_complete'?streamResult(slot.ex,input):callWasm(slot.ex,'actor',fn,input);
    }catch(err){failure=err;}
    try{
      return settleActorDelivery(slot,mode,cursor,fn,res,failure);
    }catch(err){hostFrameFault(null,err);return false;}
  }

  function settleActorDelivery(slot,mode,cursor,fn,res,failure){
    if(res && res.rc<0)recordError(fn,String(res.rc));
    if(!res || res.rc<0 || res.out.length===0){
      const outcome=!res?2:res.rc<0?1:0;
      const [tag,r]=hostStep.deliveryResult(mode,slot.binding,cursor,outcome);
      if(outcome){
        guard(tag===RETIRE);
        r.retirement(slot.binding);
        hostFrameFault(slot,failure||Error(fn+' rc='+res.rc));
      }else{
        guard(tag===WORK);
        r.end();
      }
      return outcome===0;
    }
    const prepared=hostStep.prepare(slot.binding,slot.turn,res.out,mode,cursor);
    try{applyFrame(res.out,null,false,slot.idx,prepared);}
    catch(err){if(!slot.faulted || !hostStep)throw err;return false;}
    return true;
  }

  function executeDeliveries(cursor,origin,event){
    while(cursor && !stats.disposed && hostStep){
      let item;
      try{item=nextDelivery(cursor);}
      catch(err){hostFrameFault(null,err);throw err;}
      if(!item)return;
      const {next,kind,slot,bytes,effects}=item;
      cursor=next;
      if(slot.faulted || !slot.binding)continue;
      if(kind===5){
        reserveResources(slot,effects);
        startResources(slot,effects,item.origin===origin?event:null);
      }else if(kind===3 || kind===4){
        stats.blockedAttacks++;
        if(kind===3)hostFrameFault(slot,new Error('relay_tx_denied'));
        else recordError('denied','relay invalidation denied');
      }else{
        try{deliverRelay(slot,kind,cursor,bytes);}
        catch(err){hostFrameFault(null,err);throw err;}
      }
    }
  }
