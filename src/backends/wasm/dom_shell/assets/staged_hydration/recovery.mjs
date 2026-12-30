  function clearRecoveryIndexes(slot){slot.observed=null;}
  // HostSession.replace owns the generation reset before publication.
  function resetRecoveryDom(){}
  function resetRecoverySequence(slot){slot.turn=1n;}
  function recordSnapshot(actor,item){
    if(!item || !isValidPosU32(item.relay_seq) || typeof item.store!=='string' || typeof item.field!=='string' ||
      typeof item.value_json!=='string')throw Error('SSR_REPLAY_DENIED: invalid snapshot');
    const w=new BW(128);
    w.str(item.store);w.str(item.field);w.u32(item.relay_seq);w.str(item.value_json);
    guard(observeHostSubtree(hostStep,actorSlots[actor].binding,SEED_SNAPSHOT,w.out()).tag===WORK);
  }
  function recordRevision(actor,k,rev){
    if(isValidPosU32(rev))recordSnapshot(actor,{store:'',field:k,relay_seq:rev,value_json:''});
  }
  function validateSwapFragmentWithBroker(slotId, fragment) {
    if (!domSlotsInitialized || !brokerEx || typeof brokerEx.broker_adopt_subtree !== 'function') {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_SWAP_REJECTED: broker_adopt_subtree unavailable for swap slot ${slotId}`);
    }
    let slotActorIdx = slotOwners.has(slotId) ? slotOwners.get(slotId) : -1;
    if (slotActorIdx < 0) {
      const m = /^a(0|[1-9]\d*)$/.exec(slotId);
      if (m) slotActorIdx = Number(m[1]);
    }
    if (!Number.isInteger(slotActorIdx) || slotActorIdx < 0) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_SWAP_REJECTED: unknown swap slot ${slotId}`);
    }
    const payload = serializeAdoptSubtree(slotId, 0x7fffffff, fragment, null, makeTransientSynthIdAllocator(stats));
    const reply=observeHostSubtree(hostStep,actorSlots[slotActorIdx].binding,CHECK_SWAP,payload);
    if(reply.tag!==WORK){
      stats.blockedAttacks++;
      throw new HydrationMismatchError('SSR_SWAP_REJECTED: invalid fragment for '+slotId);
    }
  }
