  function registerBrokerDomSlots() {
    registerFrameSlots(encodeNamedSlots(actorSlots.length, slotOwners));
    domSlotsInitialized = true;
  }

  function brokerResetActorDom(actorIdx) {
    if (!domSlotsInitialized || !brokerEx) return;
    try { brokerEx.broker_reset_actor_dom(actorIdx >>> 0); } catch {}
  }
