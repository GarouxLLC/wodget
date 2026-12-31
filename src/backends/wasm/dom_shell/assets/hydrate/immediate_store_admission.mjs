  function brokerAdmitReplayStoreUpdate(actorIdx, su) {
    if (!brokerEx || typeof brokerEx.broker_hydration_state !== 'function') {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError('SSR_REPLAY_DENIED: broker missing for store_update replay');
    }
    const storeId = (typeof relayCfg !== 'undefined' && relayCfg && relayCfg.store_ids && Object.prototype.hasOwnProperty.call(relayCfg.store_ids, su.store))
      ? relayCfg.store_ids[su.store]
      : undefined;
    if (storeId === undefined) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_REPLAY_DENIED: unapproved store ${String(su.store)} for actor ${actorIdx}`);
    }
    const storeName = String(su.store ?? '');
    const fieldName = String(su.field ?? '');
    const valueJson = String(su.value_json ?? '');
    const relaySeq = Number(su.relay_seq) >>> 0;
    const sw = new BW(64 + storeName.length + fieldName.length + valueJson.length);
    sw.u8(3);
    sw.u32(storeId >>> 0);
    sw.u32(relaySeq);
    sw.str(storeName);
    sw.str(fieldName);
    sw.str(valueJson);
    const res = callBrokerReplay(actorIdx, sw.out());
    if (res.rc !== 1) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_REPLAY_DENIED: broker_admit_replay_entry rejected store_update ${storeName}.${fieldName} (rc=${res.rc})`);
    }
    stats.brokerAdmittedReplayEntries += 1;
  }

