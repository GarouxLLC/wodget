  const isolationStats = {
    perActorIsolation: true,
    actorInstanceCount: actorSlots.length,
    relayStoreWrites: 0,
    relayInvalidations: 0,
    relaySlotLookups: 0,
    relayQueueOps: 0,
    isolatedActorFaults: 0,
  };
