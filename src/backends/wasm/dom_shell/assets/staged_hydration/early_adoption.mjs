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
  if (callWasm(ex, 'broker', 'broker_init_dom_slots', bytes).rc !== 1) return false;

  function admitSwap(slot, fragment) {
    const actor = owners.get(slot) ?? Number(/^a(0|[1-9]\d*)$/.exec(slot)?.[1]);
    if (!Number.isInteger(actor) || actor < 0 || actor >= actorCount) {
      throw new HydrationMismatchError(`SSR_SWAP_REJECTED: unknown swap slot ${slot}`);
    }
    const payload = serializeAdoptSubtree(slot, 0x7fffffff, fragment, null);
    const ptr = ex.broker_wfrm_input_ptr(payload.length) >>> 0;
    if (!ptr) throw new HydrationMismatchError(`SSR_SWAP_REJECTED: no buffer for slot ${slot}`);
    new Uint8Array(ex.memory.buffer, ptr, payload.length).set(payload);
    let rc;
    try {
      rc = ex.broker_adopt_subtree(actor, payload.length);
    } finally {
      ex.broker_reset_actor_dom(actor);
    }
    if (rc !== 1) {
      throw new HydrationMismatchError(`SSR_SWAP_REJECTED: tampered template[data-wodget-swap="${slot}"] rejected (rc=${rc})`);
    }
  }
  globalThis.__WODGET_REGISTER_SWAP_ADMITTER__(root, admitSwap);
  return true;
}
