  function registerBrokerDomSlots() {
    registerFrameSlots(encodeNamedSlots(actorSlots.length, slotOwners));
    domSlotsInitialized = true;
  }
