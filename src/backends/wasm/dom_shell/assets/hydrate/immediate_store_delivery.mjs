  function deliverStoreUpdateToSlot(slot, store, field, relaySeq, valueJson) {
    if (!slot || !slot.ex || typeof slot.ex.actor_deliver_store_update !== 'function') return null;
    const uw = new BW(store.length + field.length + valueJson.length + 24);
    uw.str(store);
    uw.str(field);
    uw.u32(relaySeq >>> 0);
    uw.str(valueJson);
    return callWasm(slot.ex, 'actor', 'actor_deliver_store_update', uw.out());
  }

  function deliverStoreUpdateBatchToSlot(slot, updates) {
    if (!slot || !slot.ex || !Array.isArray(updates) || updates.length === 0) return null;
    if (typeof slot.ex.actor_deliver_store_update_batch !== 'function') return null;
    let estBytes = 4;
    for (const u of updates) {
      estBytes += u.store.length + u.field.length + u.valueJson.length + 24;
    }
    const bw = new BW(estBytes);
    bw.u32(updates.length);
    for (const u of updates) {
      bw.str(u.store);
      bw.str(u.field);
      bw.u32(u.relaySeq >>> 0);
      bw.str(u.valueJson);
    }
    return callWasm(slot.ex, 'actor', 'actor_deliver_store_update_batch', bw.out());
  }

