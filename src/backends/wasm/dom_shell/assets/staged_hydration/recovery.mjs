  function clearRecoveryIndexes(slot){slot.observed=null;}
  // HostSession.replace owns the generation reset before publication.
  function resetRecoveryDom(){}
  function resetRecoverySequence(slot){slot.turn=1n;}
  function validateSwapFragmentWithBroker(slotId, fragment) {
    if (!domSlotsInitialized || !hostStep) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_SWAP_REJECTED: host channel unavailable for swap slot ${slotId}`);
    }
    const slotActorIdx=swapOwners.get(slotId);
    if (!Number.isInteger(slotActorIdx) || slotActorIdx < 0 || !actorSlots[slotActorIdx]?.binding) {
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
