  function validateInstances() {
    const hasLegacyRelays = Boolean(
      config.relays
      && typeof config.relays === 'object'
      && ((Array.isArray(config.relays.declared_writes) && config.relays.declared_writes.length > 0)
        || (Array.isArray(config.relays.declared_invalidations) && config.relays.declared_invalidations.length > 0))
    );
    validateBrokerInstanceExports(brokerEx, config);
    if (explicitPerActor || hasLegacyRelays) {
      validateIsolatedBrokerExports(brokerEx);
    }
    for (let i = 0; i < actorSlots.length; i++) {
      const slot = actorSlots[i];
      slot.capFlags = validateActorInstanceExports(slot.ex, {
        label: slot.name,
        requiredCapabilities: slot.requiredCapabilities,
        needsWir: slot.needsWir,
        requireHydration: declaredIsolation != null && requireHydrationSurface,
        requireIsolated: explicitPerActor,
        validateIsolated: validateIsolatedActorExports,
        requireCapsExport: declaredIsolation != null,
      });
      if (!explicitPerActor && actorSlots.length > 1 && (slot.capFlags & CAP_NEEDS_WIR) !== 0) {
        const hasIsolatedExport = slot.usesSharedWir
          ? typeof slot.ex.actor_load_program_for_actor === 'function'
          : (typeof slot.ex.actor_bind_isolated_actor === 'function' || typeof slot.ex.actor_set_isolated_actor === 'function');
        if (!hasIsolatedExport) {
          shellFailure('MULTI_ACTOR_WASM_UNSUPPORTED', 'actor runtime lacks isolated per-actor exports');
        }
      }
    }
    actorEx = actorSlots[0].ex;
    aMem = actorSlots[0].mem;
    capFlags = actorSlots.reduce((acc, s) => (acc & s.capFlags) >>> 0, 0xffffffff);
    if (actorSlots.length === 0 || !actorSlots.every((s) => typeof s.ex.actor_hydrate === 'function')) {
      capFlags &= ~CAP_HYDRATE;
    }
  }
  await instantiateModules();
  validateInstances();
