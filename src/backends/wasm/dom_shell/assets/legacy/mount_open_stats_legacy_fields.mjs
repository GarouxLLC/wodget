  const isolationStats = {
    perActorIsolation: false,
    actorInstanceCount: declaredIsolation === 'not_applicable' ? 0 : 1,
    relayStoreWrites: 0,
    relayInvalidations: 0,
    relaySlotLookups: 0,
    relayQueueOps: 0,
    isolatedActorFaults: 0,
  };
