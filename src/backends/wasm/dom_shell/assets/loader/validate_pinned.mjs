
  function validateInstances() {
    validateBrokerInstanceExports(brokerEx, config);
    validateIsolatedBrokerExports(brokerEx);
    for (const slot of actorSlots) {
      slot.capFlags = validateActorInstanceExports(slot.ex, {
        label:slot.name, requiredCapabilities:slot.requiredCapabilities, needsWir:slot.needsWir,
        requireHydration:requireHydrationSurface, requireIsolated:true,
        validateIsolated:validateIsolatedActorExports, requireCapsExport:true,
      });
    }
    actorEx = actorSlots[0].ex;
    aMem = actorSlots[0].mem;
    capFlags = actorSlots.reduce((acc, s) => (acc & s.capFlags) >>> 0, 0xffffffff);
    if (!actorSlots.every(s => typeof s.ex.actor_hydrate === 'function')) capFlags &= ~CAP_HYDRATE;
  }
  await instantiateModules();
  validateInstances();
