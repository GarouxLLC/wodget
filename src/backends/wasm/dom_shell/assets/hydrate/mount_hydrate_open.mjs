
  let fallbackRecovery = null;

  function endFallbackRecovery() {
    if (!fallbackRecovery) return;
    const rec = fallbackRecovery;
    fallbackRecovery = null;
    if (rec.timer !== null) clearTimeout(rec.timer);
    if (rec.onControlEdit) {
      rootEl.removeEventListener('input', rec.onControlEdit, true);
      rootEl.removeEventListener('change', rec.onControlEdit, true);
    }
    if (rec.onFocusChange) {
      rootEl.removeEventListener('focusin', rec.onFocusChange, true);
    }
    preHydrateJournal.clearRoot(rootEl);
  }

  function advanceFallbackRecovery() {
    if (!fallbackRecovery || fallbackRecovery.active) return;
    const rec = fallbackRecovery;
    rec.active = true;
    rec.steps += 1;
    let remaining = 0;
    try {
      remaining = preHydrateJournal.replayPendingEdits(rootEl, getAllListeners(), rec.focus);
    } finally {
      rec.active = false;
    }
    if (
      remaining === 0 ||
      rec.steps >= 16 ||
      Date.now() >= rec.deadline ||
      (inFlightCtrl.size === 0 && liveBrokerCalls.size === 0 && timers.size === 0)
    ) {
      endFallbackRecovery();
    }
  }

  function settleFallbackRecoveryIfIdle() {
    if (
      fallbackRecovery &&
      !fallbackRecovery.active &&
      inFlightCtrl.size === 0 &&
      liveBrokerCalls.size === 0 &&
      timers.size === 0
    ) {
      endFallbackRecovery();
    }
  }

  function finalizeHydratedRoot() {
    if (rootEl.dataset) rootEl.dataset.wodgetHydrated = 'true';
    if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_STOP_STREAM_SWAP__ === 'function') {
      globalThis.__WODGET_STOP_STREAM_SWAP__(rootEl);
    }
    preHydrateJournal.cleanupIfDone();
  }

  function callBrokerReplay(actorIdx, payload) {
    if (!brokerEx || typeof brokerEx.broker_replay_input_ptr !== 'function' || typeof brokerEx.broker_admit_replay_entry !== 'function') {
      const err = new Error('BROKER_MISSING: broker_admit_replay_entry / broker_replay_input_ptr unavailable');
      err.code = 'BROKER_MISSING';
      throw err;
    }
    const len = payload ? payload.length : 0;
    if (len > 0) {
      const p = brokerEx.broker_replay_input_ptr(len) >>> 0;
      if (p === 0) {
        const err = new Error(`SSR_REPLAY_DENIED: broker_replay_input_ptr(${len}) rejected oversized replay input`);
        err.code = 'budget';
        throw new HydrationMismatchError(err.message);
      }
      new Uint8Array(brokerEx.memory.buffer, p, len).set(payload);
    } else {
      brokerEx.broker_replay_input_ptr(0);
    }
    const rc = brokerEx.broker_admit_replay_entry(actorIdx >>> 0, len >>> 0);
    const op = brokerEx.broker_output_ptr() >>> 0;
    const ol = brokerEx.broker_output_len() >>> 0;
    const out = new Uint8Array(ol);
    if (ol) out.set(new Uint8Array(brokerEx.memory.buffer, op, ol));
    return { rc, out };
  }

  function brokerAdmitReplayEffect(actorIdx, ef, entry) {
    if (!brokerEx || typeof brokerEx.broker_hydration_state !== 'function') {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError('SSR_REPLAY_DENIED: broker missing for replay admission');
    }
    if (brokerHydrationState() !== 1) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_REPLAY_DENIED: HydrationGate not in Hydrating state (${brokerHydrationState()})`);
    }
    const effectId = Number.isInteger(ef && ef.localId)
      ? ef.localId
      : (Number.isInteger(entry && entry.effect_id) ? entry.effect_id : 0);
    const hostOp = config.host_ops && Object.prototype.hasOwnProperty.call(config.host_ops, ef.op)
      ? config.host_ops[ef.op]
      : null;
    if (hostOp) {
      const replayKind = hostOp.adapter === 'history_watch'
        ? 4
        : (hostOp.adapter === 'session_info' ? 5 : 255);
      if (replayKind === 255) {
        stats.blockedAttacks += 1;
        throw new HydrationMismatchError(`SSR_REPLAY_DENIED: host op ${ef.op} (${hostOp.adapter}) not permitted in SSR replay`);
      }
      const opKindId = hostOpNameToId.get(ef.op);
      if (opKindId === undefined) {
        stats.blockedAttacks += 1;
        throw new HydrationMismatchError(`SSR_REPLAY_DENIED: unregistered host op ${ef.op} for SSR replay`);
      }
      const outcomeCode = entry.kind === 'ok' ? 0 : (entry.kind === 'error' ? 1 : 255);
      if (outcomeCode === 255) {
        stats.blockedAttacks += 1;
        throw new HydrationMismatchError(`SSR_REPLAY_DENIED: unsupported host-op replay kind ${String(entry.kind)}`);
      }
      const errCode = outcomeCode === 1 ? String(entry.code ?? '') : '';
      const payloadOrMsg = outcomeCode === 1
        ? String(entry.message ?? '')
        : (typeof entry.payload === 'string' ? entry.payload : JSON.stringify(entry.payload ?? null));
      const hw = new BW(64 + ef.op.length + errCode.length + payloadOrMsg.length);
      hw.u8(replayKind);
      hw.u8(outcomeCode);
      hw.u32(effectId >>> 0);
      hw.u32(opKindId >>> 0);
      hw.u32(0);
      hw.str(ef.op);
      hw.str(errCode);
      hw.str(payloadOrMsg);
      const hRes = callBrokerReplay(actorIdx, hw.out());
      if (hRes.rc !== 1) {
        stats.blockedAttacks += 1;
        throw new HydrationMismatchError(`SSR_REPLAY_DENIED: broker_admit_replay_entry rejected host op ${ef.op} (rc=${hRes.rc})`);
      }
      stats.brokerAdmittedReplayEntries += 1;
      return;
    }
    const routeSlot = config.op_to_slot && Object.prototype.hasOwnProperty.call(config.op_to_slot, ef.op)
      ? config.op_to_slot[ef.op]
      : undefined;
    const route = routeSlot !== undefined ? routes[routeSlot] : null;
    const grantEntry = findActorGrant(actorIdx + 1, ef.op, route);
    if (!grantEntry || !grantEntry.grant) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_REPLAY_DENIED: unauthorized replay op ${ef.op} for actor ${actorIdx}`);
    }
    const kindCode = entry.kind === 'ok' ? 0 : (entry.kind === 'tagged' ? 1 : (entry.kind === 'error' ? 2 : 255));
    if (kindCode === 255) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_REPLAY_DENIED: unsupported replay kind ${String(entry.kind)}`);
    }
    const variantOrCode = kindCode === 1
      ? String(entry.variant ?? '')
      : (kindCode === 2 ? String(entry.code ?? '') : '');
    const payloadOrMsg = kindCode === 2
      ? String(entry.message ?? '')
      : (typeof entry.payload === 'string' ? entry.payload : JSON.stringify(entry.payload ?? null));
    const rw = new BW(96 + ef.op.length + variantOrCode.length + payloadOrMsg.length);
    rw.u8(kindCode);
    rw.u32(effectId >>> 0);
    rw.grant(grantEntry.grant);
    rw.u32(grantEntry.declared_slot >>> 0);
    rw.u32(grantEntry.approved_slot >>> 0);
    rw.str(ef.op);
    rw.str(variantOrCode);
    rw.str(payloadOrMsg);
    const res = callBrokerReplay(actorIdx, rw.out());
    if (res.rc !== 1) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_REPLAY_DENIED: broker_admit_replay_entry rejected ${ef.op} (rc=${res.rc})`);
    }
    stats.brokerAdmittedReplayEntries += 1;
  }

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

  function allocAdoptSynthId(nsKey) {
    const ns = nsKey >>> 0;
    const id = adoptSynthIdCounters.has(ns) ? adoptSynthIdCounters.get(ns) : SYNTH_ADOPT_ID_MIN;
    if (!Number.isSafeInteger(id) || id < SYNTH_ADOPT_ID_MIN || id > SYNTH_ADOPT_ID_MAX) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError('SSR_ADOPT_REJECTED: synthetic adopt node ID space exhausted');
    }
    adoptSynthIdCounters.set(ns, id + 1);
    return id >>> 0;
  }

  function makeTransientSynthIdAllocator() {
    let next = SYNTH_ADOPT_ID_MIN;
    return () => {
      if (!Number.isSafeInteger(next) || next < SYNTH_ADOPT_ID_MIN || next > SYNTH_ADOPT_ID_MAX) {
        stats.blockedAttacks += 1;
        throw new HydrationMismatchError('SSR_ADOPT_REJECTED: synthetic adopt node ID space exhausted');
      }
      const id = next;
      next = id + 1;
      return id >>> 0;
    };
  }

  function serializeAdoptSubtree(slotName, rootNodeId, containerEl, bindByParentAndIndex, allocSynthId = makeTransientSynthIdAllocator()) {
    const outNodes = [];
    const walk = (parentEl, parentId) => {
      const boundMap = bindByParentAndIndex ? (bindByParentAndIndex.get(parentId) || null) : null;
      const flatChildren = [];
      const rawChildren = parentEl.childNodes || [];
      for (let i = 0; i < rawChildren.length; i++) {
        const ch = rawChildren[i];
        const nextIdx = flatChildren.length;
        const bound = boundMap ? boundMap.get(nextIdx) : null;
        if (
          parentEl.nodeType === 1
          && parentEl.tagName === 'TABLE'
          && ch.nodeType === 1
          && ch.tagName === 'TBODY'
          && ch.attributes.length === 0
          && bound
          && bound.kind === 0
          && bound.ltag === 'tr'
        ) {
          for (const tr of ch.childNodes) flatChildren.push(tr);
        } else {
          flatChildren.push(ch);
        }
      }
      for (let idx = 0; idx < flatChildren.length; idx++) {
        const ch = flatChildren[idx];
        const bound = boundMap ? boundMap.get(idx) : null;
        const nodeId = bound ? bound.nodeId : allocSynthId();
        if(bound)bound.el=ch;
        if (ch.nodeType === 1) {
          const isSvg = ch.namespaceURI === SVG_NS;
          const kind = isSvg ? 1 : 0;
          const tag = isSvg ? ch.tagName : ch.tagName.toLowerCase();
          const attrs = [];
          const attrList = ch.attributes || [];
          for (let ai = 0; ai < attrList.length; ai++) {
            const a = attrList[ai];
            attrs.push([a.name, a.value]);
          }
          outNodes.push({ nodeId, parentId, kind, isOpaque: false, tag, attrs });
          if(!bound?.opaque)walk(ch, nodeId);
        } else if (ch.nodeType === 3) {
          outNodes.push({ nodeId, parentId, kind: 2, isOpaque: false, tag: '', attrs: [] });
        } else if (ch.nodeType === 8) {
          if (ch.nodeValue === 'wte' || ch.nodeValue === 'wt') {
            outNodes.push({ nodeId, parentId, kind: 3, isOpaque: false, tag: '', attrs: [] });
          } else {
            throw new HydrationMismatchError('SSR_ADOPT_REJECTED: unexpected comment node in SSR slot subtree');
          }
        } else {
          throw new HydrationMismatchError(`SSR_ADOPT_REJECTED: unsupported DOM nodeType ${ch.nodeType} in SSR slot subtree`);
        }
      }
      if (boundMap) {
        for (const expectedIdx of boundMap.keys()) {
          if (expectedIdx >= flatChildren.length) {
            throw new HydrationMismatchError(`SSR_HYDRATION_MISMATCH: missing child[${expectedIdx}] under parent ${parentId} in observed SSR DOM`);
          }
        }
      }
    };
    walk(containerEl, rootNodeId);
    const bw = new BW(128 + outNodes.length * 48);
    bw.str(slotName);
    bw.u32(rootNodeId >>> 0);
    bw.u32(outNodes.length);
    for (const n of outNodes) {
      bw.u32(n.nodeId >>> 0);
      bw.u32(n.parentId >>> 0);
      bw.u8(n.kind);
      bw.u8(n.isOpaque ? 1 : 0);
      bw.str(n.tag);
      bw.u32(n.attrs.length);
      for (const [ak, av] of n.attrs) {
        bw.str(ak);
        bw.str(av);
      }
    }
    return bw.out();
  }

