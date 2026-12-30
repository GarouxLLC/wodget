
  function ingestReplay(slot,result){
    if(!result || result.rc!==0)mismatch('actor replay failed '+slot.name);
    const [tag,r]=hostStep.prepare(slot.binding,slot.turn,result.out,PREPARE_REPLAY);
    if(tag!==WORK)throw Error('SSR_REPLAY_FRAME_REJECTED');
    for(let i=0;i<7;i++)stats.telemetry[i]=r.u();
    r.end();
  }

  function replayEffect(slot,entry,consumed){
    const actor=slot.idx,body=String(entry.body??'');
    if(entry.actor!==undefined && entry.actor!==actor)throw Error('SSR_REPLAY_DENIED: actor mismatch');
    if(entry.effect_id!==undefined && !isValidPosU32(entry.effect_id))throw Error('SSR_REPLAY_DENIED: invalid ID');
    const w=new BW(128);
    w.u32(entry.effect_id??0);w.str(entry.op);w.str(body);
    w.str(typeof entry.kind==='string' ? entry.kind : '');
    w.str(entry.kind==='error' ? String(entry.code??'') : entry.kind==='tagged' ? String(entry.variant??'') : '');
    w.str(entry.kind==='error' ? String(entry.message??'') :
      typeof entry.payload==='string' ? entry.payload : JSON.stringify(entry.payload??null));
    const [tag,r]=hostStep.match(slot.binding,slot.turn,w.out());
    if(tag!==WORK){
      stats.blockedAttacks++;
      throw Error('SSR_REPLAY_DENIED: unmatched or denied effect '+entry.op);
    }
    const deliver=['actor_deliver_response','actor_deliver_tagged_response','actor_deliver_error'][r.y()];
    const start=r.pos,localId=r.u();
    guard(deliver && localId>0);
    r.take(r.u());
    if(deliver!=='actor_deliver_response')r.take(r.u());
    r.end();
    stats.brokerAdmittedReplayEntries++;
    ingestReplay(slot,callWasm(slot.ex,'actor',deliver,r.bytes.subarray(start)));
    if(consumed)consumed.push(Object.freeze({...entry,effect_id:localId,actor,body}));
  }

  function replayStores(slot,items,consumed){
    const actor=slot.idx;
    const batch=items.length>1,w=new BW(128);
    if(batch)w.u32(items.length);
    for(const item of items){
      w.str(item.store);w.str(item.field);w.u32(item.relay_seq);w.str(item.value_json);
    }
    const bytes=w.out();
    const [tag,r]=hostStep.match(slot.binding,slot.turn,bytes,MATCH_STORES);
    if(tag!==WORK){
      stats.blockedAttacks++;
      throw Error('SSR_REPLAY_DENIED: store update');
    }
    r.end();
    stats.brokerAdmittedReplayEntries+=items.length;
    const fn=batch?'actor_deliver_store_update_batch':'actor_deliver_store_update';
    ingestReplay(slot,callWasm(slot.ex,'actor',fn,bytes));
    if(consumed)for(const item of items)consumed.push(Object.freeze({...item,kind:'store_update',actor}));
  }

  function planReplay(slot,block,strict){
    const {storeUpdates,entries}=block;
    if(storeUpdates.length+entries.length>MAX_REPLAY_STEPS)throw Error('SSR_REPLAY_DENIED: step limit');
    const w=new BW(128);
    for(const list of [storeUpdates,entries]){
      w.u32(list.length);
      for(const e of list){
        if(list===entries && e.kind!=='store_update')w.u8(0);
        else {
          w.u8(1);
          w.u32(e.relay_batch??0);
          if(strict)w.u32(e.tx_id??0);
        }
      }
    }
    const [tag,r]=hostStep.prepare(slot.binding,slot.turn,w.out(),PLAN_REPLAY);
    if(tag===REJECT){
      const reason=r.b()?'inconsistent tx_id within relay_batch':'non-contiguous relay_batch';
      const id=r.u();
      r.end();
      throw new HydrationMismatchError(reason+' '+id+' in per-actor replay for a'+slot.idx);
    }
    guard(tag===WORK);
    const count=r.u();
    guard(count<=storeUpdates.length+entries.length);
    // Consume the entire reply before any nested actor delivery.
    const widths=Array.from({length:count},()=>r.u());
    r.end();
    return widths;
  }

  function replayBlock(slot,block,consumed){
    const widths=block.widths??planReplay(slot,block,false);
    const items=block.storeUpdates.concat(block.entries);
    let at=0;
    for(const width of widths){
      guard(at<items.length && width<=items.length-at);
      if(width===0)replayEffect(slot,items[at++],consumed);
      else {replayStores(slot,items.slice(at,at+width),consumed);at+=width;}
    }
    guard(at===items.length);
  }

  function hydrateActor(slot,block,consumed,prefix){
    slot.hydrating=true;
    try{
      setActorSlotDomPrefix(slot,prefix || resolveDomPrefix(null));
      ingestReplay(slot,callWasm(slot.ex,'actor','actor_hydrate_prepare',null));
      replayBlock(slot,block,consumed);
      const res=callWasm(slot.ex,'actor','actor_hydrate',null);
      if(res.rc!==0)mismatch('actor_hydrate '+slot.name);
      const prepared=inspectHydration(slot,res.out);
      applyFrame(res.out,null,true,slot.idx,prepared);
    }finally{
      slot.observed=null;
      slot.hydrating=false;
    }
  }

  async function recoverActor(slot,prefix,savedFocus){
    const owner=slot.binding,step=hostStep;
    resetActorDomSlots(slot.idx);
    await resetActorSlot(slot);
    guard(!stats.disposed && !mountAborted && slot.ex && owner===slot.binding && step===hostStep);
    loadActorSlotProgram(slot);
    const [tag,r]=step.replace(owner,slot.idx);
    guard(tag===BOUND);
    slot.binding=r.take(20).slice();
    r.end();
    slot.turn=1n;
    setActorSlotDomPrefix(slot,prefix || resolveDomPrefix(null));
    if((preHydrateJournal.hasEdits(rootEl)||savedFocus?.cid) && typeof slot.ex.actor_set_ssr_context==='function')
      guard(callWasm(slot.ex,'actor','actor_set_ssr_context',new Uint8Array(20)).rc>=0);
    const result=callWasm(slot.ex,'actor','actor_mount',null);
    guard(result.rc===0);
    applyFrame(result.out,null,true,slot.idx);
    const [reply,snap]=step.snapshots(slot.binding);
    guard(reply===WORK);
    const payload=snap.take(snap.u()).slice();
    snap.end();
    if(payload.length){
      const batch=callWasm(slot.ex,'actor','actor_deliver_store_update_batch',payload);
      guard(batch.rc===0);
      applyFrame(batch.out,null,true,slot.idx);
    }
  }

  function releaseHydration(savedFocus){
    const batches=[];
    for(const slot of actorSlots){
      const [tag,r]=hostStep.held(slot.binding);
      guard(tag===WORK);
      const effects=readResources(r,131072);
      r.end();
      reserveResources(slot,effects);
      batches.push([slot,effects]);
    }
    flushPendingListeners();
    flushDeferredHostViews();
    flushDeferredImgNotifies();
    flushPendingDomActivations();
    for(const [slot,effects] of batches){
      if(!stats.disposed && !slot.faulted)startResources(slot,effects,null);
    }
    if(confirmReplay)flushPendingStrictEvents(savedFocus);
    else{
      preHydrateJournal.replayEdits(rootEl,getAllListeners(),savedFocus);
      flushPendingStrictEvents();
    }
  }

  async function confirmHydration(prefix,consumed,savedFocus){
    const step=hostStep;
    const [tag,r]=step.counts();
    guard(tag===WORK);
    const pending=r.u();
    r.end();
    assertStrictQueueWithinBounds();
    const receipt=Object.freeze({version:1,prefix,consumed:Object.freeze(consumed),pending});
    if(confirmReplay(receipt)!==true)throw Error('SSR replay not confirmed');
    assertStrictQueueWithinBounds();
    if(typeof preloadWasmCapabilities==='function')await preloadWasmCapabilities();
    guard(!stats.disposed && !mountAborted && step===hostStep);
    const focus=preHydrateJournal.captureFocus(rootEl)||savedFocus;
    ingestPreHydrateJournalIntoStrictQueue();
    assertStrictQueueWithinBounds();
    return focus;
  }

  function prepareSwaps(strict){
    try{
      flushSwaps(!strict);
      return true;
    }catch(err){
      if(strict || !(err instanceof HydrationMismatchError))throw err;
      // Scratch validation never published a root. No actor has run yet.
      recordError('hydration_swap_rejected',String(err.message));
      const focus=preHydrateJournal.captureFocus(rootEl);
      const prefix=rootEl.dataset.wodgetDomPrefix||'';
      clearReplayScripts(prefix);
      clearSwapTemplates(prefix);
      finalizeHydratedRoot();
      rootEl.replaceChildren();
      clearHostSurfaceElements(false);
      layoutSlots.clear();
      stats.hydrationFallback=true;
      mountCsrFallback(prefix,focus);
      return false;
    }
  }

  async function hydrateSsr(){
    const strict=Boolean(confirmReplay),consumed=strict?[]:null;
    if(!prepareSwaps(strict))return;
    hydrationGateActive=true;
    hydrationGateHold=true;
    strictHydrationHold=strict;
    guard(actorSlots.length && brokerEx.broker_hydration_begin(actorSlots.length)===1);
    try{
      let focus=preHydrateJournal.captureFocus(rootEl);
      const prefix=rootEl.dataset.wodgetDomPrefix||'';
      const replay=indexReplayScripts(prefix,true,actorSlots.length);
      const blocks=actorSlots.map(slot=>{
        try{
          const block=collectActorReplayBlock(slot.idx,replay.perActorScripts.get(slot.idx)||[],strict);
          if(strict)block.widths=planReplay(slot,block,true);
          return block;
        }
        catch(err){if(strict || !(err instanceof HydrationMismatchError))throw err;return {error:err};}
      });
      for(const slot of actorSlots)loadActorSlotProgram(slot);
      let bound=0;
      for(const slot of actorSlots){
        const block=blocks[slot.idx];
        try{
          if(block.error)throw block.error;
          hydrateActor(slot,block,consumed,prefix);
          bound++;
        }catch(err){
          if(strict || !(err instanceof HydrationMismatchError) || slot.faulted || String(err.message).includes('SSR_REPLAY_DENIED'))throw err;
          recordError('hydration_fallback',String(err.message));
          stats.hydrationFallback=true;
          await recoverActor(slot,prefix,focus);
        }
        guard(brokerEx.broker_hydration_mark_actor_bound(slot.idx)===1);
        slot.wirBytes=null;
      }
      if(strict)focus=await confirmHydration(prefix,consumed,focus);
      guard(!stats.disposed && !mountAborted && brokerEx.broker_hydration_confirm(1)===1 && brokerHydrationIsLive());
      strictHydrateCommentSwaps.length=0;
      strictSwapRollbacks.length=0;
      if(strict){finalizeHydratedRoot();delete rootEl._wodgetStrictBound;}
      strictHydrationHold=false;
      hydrationGateHold=false;
      stats.hydrated=bound>0;
      releaseHydration(focus);
    }catch(err){
      try{brokerEx.broker_hydration_confirm(0);}catch{}
      discardStrictHydrationHold();
      preHydrateJournal.clearRoot(rootEl);
      throw err;
    }finally{
      for(const slot of actorSlots)slot.wirBytes=null;
      wirBytes=null;
    }
  }
