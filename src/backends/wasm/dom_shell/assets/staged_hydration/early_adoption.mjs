function makeTransientSynthIdAllocator(stats) {
  let next = 0x80000000;
  return () => {
    if (next > 0xffffffff) {
      if (stats) stats.blockedAttacks++;
      throw new HydrationMismatchError('SSR_ADOPT_REJECTED: synthetic adopt node ID space exhausted');
    }
    return next++;
  };
}

function registerEarlyBrokerSwapAdmitter(root, ex, config, isolation, actorCount) {
  if (!root || root.dataset?.wodgetSsr !== 'true' || isolation === 'not_applicable' ||
      !ex || typeof globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ !== 'function') return false;
  validateBrokerInstanceExports(ex, config);
  if (!Number.isInteger(actorCount) || actorCount < 1 || actorCount>4096) return false;
  const bytes = encodeNamedSlots(actorCount,config.actor_names,config.surfaces);
  const channel = new HostChannel(ex, {calls: 0, copied: 0});
  if (!earlyObservation(channel, EARLY_SLOTS, bytes)) return false;

  function admitSwap(slot, fragment) {
    const payload = serializeAdoptSubtree(slot, 0x7fffffff, fragment, null);
    if (!earlyObservation(channel, EARLY_SWAP, payload)) {
      throw new HydrationMismatchError(`SSR_SWAP_REJECTED: invalid fragment for ${slot}`);
    }
  }
  globalThis.__WODGET_REGISTER_SWAP_ADMITTER__(root, admitSwap);
  return true;
}
