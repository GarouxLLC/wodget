
  const liveStoreSnapshots = new Map();
  const relayQueue = [];
  let relayQueueHead = 0;
  const relayTxBuckets = new Map();
  const pendingNonRelayEffects = [];
  let pendingNonRelayHead = 0;
  const pendingNonRelayById = new Map();
  let relayPumpActive = false;
  let suppressOutboundRelaysDepth = 0;
  let relaySessionReady = false;
  const relayCfg = (config.relays && typeof config.relays === 'object') ? config.relays : null;
  const relayQueryIdToName = new Map();
  const relayStoreIdToName = new Map();
  const approvedReaderStores = new Map();
  const declaredWriteSlotMap = new Map();
  const approvedWriteSlotMap = new Map();
  if (relayCfg) {
    if (relayCfg.query_ids && typeof relayCfg.query_ids === 'object') {
      for (const [qName, qId] of Object.entries(relayCfg.query_ids)) {
        relayQueryIdToName.set(Number(qId), qName);
      }
    }
    if (relayCfg.store_ids && typeof relayCfg.store_ids === 'object') {
      for (const [sName, sId] of Object.entries(relayCfg.store_ids)) {
        relayStoreIdToName.set(Number(sId), sName);
      }
    }
    if (Array.isArray(relayCfg.approved_reads)) {
      for (const g of relayCfg.approved_reads) {
        const sName = relayStoreIdToName.get(Number(g.store_id));
        if (!sName) continue;
        let set = approvedReaderStores.get(Number(g.reader_actor));
        if (!set) {
          set = new Set();
          approvedReaderStores.set(Number(g.reader_actor), set);
        }
        set.add(sName);
      }
    }
    if (Array.isArray(relayCfg.declared_writes)) {
      for (let d = 0; d < relayCfg.declared_writes.length; d++) {
        const g = relayCfg.declared_writes[d];
        if (!g || typeof g !== 'object') continue;
        const k = `${g.writer_actor}|${g.cap_id}|${g.store_id}|${g.field_id}`;
        if (!declaredWriteSlotMap.has(k)) {
          declaredWriteSlotMap.set(k, { slot: d, grant: g });
        }
      }
    }
    if (Array.isArray(relayCfg.approved_writes)) {
      for (let a = 0; a < relayCfg.approved_writes.length; a++) {
        const ag = relayCfg.approved_writes[a];
        if (!ag || typeof ag !== 'object') continue;
        const k = `${ag.writer_actor}|${ag.cap_id}|${ag.store_id}|${ag.field_id}`;
        if (!approvedWriteSlotMap.has(k)) {
          approvedWriteSlotMap.set(k, a);
        }
      }
    }
  }
  function resetRelayQueue() {
    relayQueue.length = 0;
    relayQueueHead = 0;
    relayTxBuckets.clear();
  }

  function clearRelayState(){
    relayQueryIdToName.clear();
    relayStoreIdToName.clear();
    approvedReaderStores.clear();
    resetRelayQueue();
    pendingNonRelayEffects.length = 0;
    pendingNonRelayHead = 0;
    pendingNonRelayById.clear();
    declaredWriteSlotMap.clear();
    approvedWriteSlotMap.clear();
    liveStoreSnapshots.clear();
  }
  function isStoreApprovedForActor(actorIdx, storeName) {
    if (!relayCfg) return false;
    const set = approvedReaderStores.get(actorIdx);
    return Boolean(set && set.has(storeName));
  }
