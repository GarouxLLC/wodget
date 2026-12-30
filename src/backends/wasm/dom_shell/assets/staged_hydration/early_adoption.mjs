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
  if (!Number.isInteger(actorCount) || actorCount < 1) return false;
  const declared = config.surfaces ?? [];
  if (!Array.isArray(declared) || declared.length > MAX_TOTAL_SURFACES) return false;
  const owners = new Map();
  for (const surface of declared) {
    const name = surface?.slot_id, actor = surface?.actor_idx;
    if (typeof name !== 'string' || !SLOT_ID_RE.test(name) || owners.has(name) ||
        !Number.isInteger(actor) || actor < 0 || actor >= actorCount) return false;
    owners.set(name, actor);
  }
  const bytes = encodeNamedSlots(actorCount, owners);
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
