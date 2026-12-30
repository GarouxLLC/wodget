  const MAX_ACTOR_REPLAY_STEPS = 1024;

  function storeUpdateBatchKey(item) {
    if (!item || typeof item !== 'object') return null;
    if (typeof item.relay_batch === 'number' && Number.isInteger(item.relay_batch) && item.relay_batch > 0) {
      return `b:${item.relay_batch}`;
    }
    return null;
  }

  function seedLiveStoreSnapshot(store, field, relaySeq, valueJson) {
    if (typeof store !== 'string' || typeof field !== 'string' || typeof valueJson !== 'string') return;
    const key = `${store}.${field}`;
    const seq = Number.isInteger(Number(relaySeq)) ? Number(relaySeq) : 0;
    const prev = liveStoreSnapshots.get(key);
    if (!prev || seq >= prev.relaySeq) {
      liveStoreSnapshots.set(key, { store, field, relaySeq: seq, valueJson });
    }
  }

  function clearRecoveryIndexes(slot){slot.nodeChildren.clear();slot.nodeParent.clear();}
  function resetRecoveryDom(idx){brokerResetActorDom(idx);}
  function resetRecoverySequence(slot){slot.storeRelaySeqOffset=0;}
  function recordSnapshot(actorIdx,item){
    if(isStoreApprovedForActor(actorIdx,item.store))seedLiveStoreSnapshot(item.store,item.field,item.relay_seq,item.value_json);
  }
  function recordRevision(actorIdx,k,rev){
    const existing=liveStoreSnapshots.get(k);
    if(existing && rev>existing.relaySeq)existing.relaySeq=rev;
  }
  function decodeHydrateEffects(bytes, ownerIdx = null) {
    const r = new BR(bytes);
    if (r.u32() !== WFRM) throw new Error('bad actor response frame magic');
    const pCount = r.u32();
    if (pCount !== 0) {
      throw new HydrationMismatchError(`expected 0 patches during hydrate prepare/replay, got ${pCount}`);
    }
    const eCount = r.u32();
    const effects = [];
    for (let i = 0; i < eCount; i++) {
      const ek = r.u8v();
      if (ek === 1) {
        const rawId = r.u32(), rawActor = r.u32(), opKind = r.u8v(), op = r.str(), body = r.str();
        const actor = ownerIdx !== null ? ownerIdx : rawActor;
        const id = ownerIdx !== null ? allocShellEffectId(ownerIdx, rawId, opKind === 2) : rawId;
        effects.push({ k: 1, id, localId: rawId, actor, opKind, op, body });
      } else if (ek === 2) {
        const rawId = r.u32();
        const id = ownerIdx !== null ? lookupShellEffectForCancel(ownerIdx, rawId) : rawId;
        effects.push({ k: 2, id, localId: rawId, actor: ownerIdx });
      } else if (ek === 3) {
        const rawId = r.u32(), ms = r.u32();
        const id = ownerIdx !== null ? allocShellEffectId(ownerIdx, rawId, false) : rawId;
        effects.push({ k: 3, id, localId: rawId, actor: ownerIdx, ms });
      } else if (ek === 4) {
        // P9: Suppress/discard outbound EFFECT_RELAY_STORE during hydration prepare/replay.
        r.u32(); r.str(); r.str(); r.str(); r.str();
      } else if (ek === 5) {
        // P9: Suppress/discard outbound EFFECT_RELAY_INVALIDATE during hydration prepare/replay.
        r.u32(); r.str(); const hasWhen = r.u8v(); if (hasWhen) r.str();
      } else if (ek === 6) {
        // P9: Suppress/discard outbound EFFECT_RELAY_STORE_TX during hydration prepare/replay.
        r.u32(); r.u32(); r.str(); r.str(); r.str(); r.str();
      }
    }
    for (let i = 0; i < 7; i++) stats.telemetry[i] = r.u32();
    return effects;
  }

