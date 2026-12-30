  async function hydrateSsrPerActor() {
    hydrationGateActive = true;
    hydrationGateHold = true;
    if (confirmReplay) strictHydrationHold = true;
    if (actorSlots.length > 0) {
      if (!brokerEx || typeof brokerEx.broker_hydration_begin !== 'function' || brokerEx.broker_hydration_begin(actorSlots.length >>> 0) !== 1) {
        throw new HydrationMismatchError('HYDRATION_GATE_FAILED: broker_hydration_begin rejected');
      }
    }
    const consumed = confirmReplay ? [] : null;
    try {
      flushSwaps(!confirmReplay);
    } catch (swapErr) {
      if (confirmReplay || !(swapErr instanceof HydrationMismatchError)) {
        try { if (brokerEx && typeof brokerEx.broker_hydration_confirm === 'function') brokerEx.broker_hydration_confirm(0); } catch {}
        discardStrictHydrationHold();
        preHydrateJournal.clearRoot(rootEl);
        throw swapErr;
      }
      recordError('hydration_swap_rejected', String(swapErr && swapErr.message || swapErr));
      try { if (brokerEx && typeof brokerEx.broker_hydration_confirm === 'function') brokerEx.broker_hydration_confirm(0); } catch {}
      hydrationGateActive = false;
      hydrationGateHold = false;
      discardAllPendingListeners();
      for (let r = 0; r < actorSlots.length; r++) {
        brokerResetActorDom(r);
      }
      const savedFocus = preHydrateJournal.captureFocus(rootEl);
      const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
      clearReplayScripts(domPrefix);
      clearSwapTemplates(domPrefix);
      finalizeHydratedRoot();
      rootEl.replaceChildren();
      clearHostSurfaceElements(false);
      layoutSlots.clear();
      stats.hydrationFallback = true;
      mountCsrFallback(domPrefix, savedFocus);
      return;
    }
    const savedFocus = preHydrateJournal.captureFocus(rootEl);
    const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
    const replayBlocks = new Array(actorSlots.length);
    const parseErrors = new Array(actorSlots.length);
    const hydratedDeferredBatches = [];
    let anyHydrated = false;
    let hydratedCount = 0;
    const releasePendingEffects = (activeMap, otherList, timerMap = null) => {
      for (const ef of activeMap.values()) {
        if (ef && ef.id != null && ef.id >= 0) releaseShellEffect(ef.id);
      }
      activeMap.clear();
      if (timerMap) {
        for (const ef of timerMap.values()) {
          if (ef && ef.id != null && ef.id >= 0) releaseShellEffect(ef.id);
        }
        timerMap.clear();
      }
      for (const ef of otherList) {
        if (ef && ef.id != null && ef.id >= 0) releaseShellEffect(ef.id);
      }
      otherList.length = 0;
    };
    const releaseAllHydratedBatches = () => {
      for (const batch of hydratedDeferredBatches) {
        for (const ef of batch) {
          if (ef && ef.id != null && ef.id >= 0) releaseShellEffect(ef.id);
        }
      }
      hydratedDeferredBatches.length = 0;
    };
    try {
    const replayIndex = indexReplayScripts(domPrefix, true, actorSlots.length);
    for (let r = 0; r < actorSlots.length; r++) {
      try {
        replayBlocks[r] = collectActorReplayBlock(r, domPrefix, replayIndex.perActorScripts.get(r) || []);
        parseErrors[r] = null;
      } catch (err) {
        if (!(err instanceof HydrationMismatchError)) throw err;
        replayBlocks[r] = null;
        parseErrors[r] = err;
      }
    }
    if (confirmReplay) {
      for (let r = 0; r < actorSlots.length; r++) {
        if (parseErrors[r]) throw parseErrors[r];
      }
    }
    // Load and bind every actor WIR slice BEFORE any actor hydrates, mounts, or dispatches work.
    for (let r = 0; r < actorSlots.length; r++) {
      const slot = actorSlots[r];
      if (confirmReplay && (!slot || slot.faulted)) {
        throw new Error(`SSR hydration unavailable: actor ${r} unavailable`);
      }
      if (!slot || slot.faulted) continue;
      loadActorSlotProgram(slot);
    }
    for (let r = 0; r < actorSlots.length; r++) {
      const slot = actorSlots[r];
      if (confirmReplay && (!slot || slot.faulted)) {
        throw new Error(`SSR hydration unavailable: actor ${r} unavailable`);
      }
      if (!slot || slot.faulted) continue;
      slot.hydrating = true;
      const activeEffects = new Map();
      const deferredTimers = new Map();
      const otherDeferred = [];
      try {
        if (parseErrors[r]) throw parseErrors[r];
        const block = replayBlocks[r] || { entries: [], storeUpdates: [], storeRevisions: {} };
        setActorSlotDomPrefix(slot, domPrefix || resolveDomPrefix(null));
        const ingestActorEffects = (effects) => {
          for (const ef of effects) {
            if (ef.k === 1) {
              activeEffects.set(ef.localId, ef);
            } else if (ef.k === 2) {
              if (activeEffects.delete(ef.localId) || deferredTimers.delete(ef.localId)) {
                if (ef.id != null && ef.id >= 0 && !(typeof historyWatchers !== 'undefined' && historyWatchers.has(ef.id))) {
                  releaseShellEffect(ef.id);
                }
              } else {
                otherDeferred.push(ef);
              }
            } else if (ef.k === 3) {
              deferredTimers.set(ef.localId, ef);
            }
          }
        };
        if (typeof slot.ex.actor_hydrate_prepare === 'function') {
          const prepRes = callWasm(slot.ex, 'actor', 'actor_hydrate_prepare', null);
          if (prepRes.rc !== 0) {
            throw new HydrationMismatchError(`actor_hydrate_prepare rc=${prepRes.rc} for actor ${slot.name}`);
          }
          ingestActorEffects(decodeHydrateEffects(prepRes.out, r));
        }
        let replaySteps = 0;
        const chargeReplayStep = () => {
          if (++replaySteps > MAX_ACTOR_REPLAY_STEPS) {
            throw new HydrationMismatchError(`hydration replay exceeded step limit (${MAX_ACTOR_REPLAY_STEPS}) for actor ${slot.name}`);
          }
        };
        const deliverReplayStoreBatch = (batch) => {
          for (const su of batch) {
            if (typeof su.store !== 'string' || typeof su.field !== 'string' || typeof su.value_json !== 'string') {
              throw new HydrationMismatchError(`malformed hydration store_update entry on actor ${slot.name}`);
            }
            brokerAdmitReplayStoreUpdate(r, su);
          }
          if (batch.length > 1) {
            if (typeof slot.ex.actor_deliver_store_update_batch !== 'function') {
              throw new HydrationMismatchError(`actor_deliver_store_update_batch unavailable for hydration batch on actor ${slot.name}`);
            }
            const suRes = deliverStoreUpdateBatchToSlot(
              slot,
              batch.map((su) => ({ store: su.store, field: su.field, relaySeq: su.relay_seq, valueJson: su.value_json })),
            );
            if (!suRes || suRes.rc !== 0 || !suRes.out || suRes.out.length < 8) {
              throw new HydrationMismatchError(`hydration store_update batch failed on actor ${slot.name}`);
            }
            ingestActorEffects(decodeHydrateEffects(suRes.out, r));
          } else {
            const su = batch[0];
            const suRes = deliverStoreUpdateToSlot(slot, su.store, su.field, su.relay_seq, su.value_json);
            if (!suRes || suRes.rc !== 0 || !suRes.out || suRes.out.length < 8) {
              throw new HydrationMismatchError(`hydration store_update failed for ${su.store}.${su.field} on actor ${slot.name}`);
            }
            ingestActorEffects(decodeHydrateEffects(suRes.out, r));
          }
          if (consumed) {
            for (const su of batch) {
              consumed.push(Object.freeze({
                ...su, kind: 'store_update', actor: r
              }));
            }
          }
        };
        for (let si = 0; si < block.storeUpdates.length; ) {
          chargeReplayStep();
          const first = block.storeUpdates[si];
          const bKey = storeUpdateBatchKey(first);
          const batch = [first];
          si += 1;
          if (bKey !== null) {
            while (
              si < block.storeUpdates.length
              && storeUpdateBatchKey(block.storeUpdates[si]) === bKey
            ) {
              chargeReplayStep();
              batch.push(block.storeUpdates[si]);
              si += 1;
            }
          }
          deliverReplayStoreBatch(batch);
        }
        for (let ei = 0; ei < block.entries.length; ) {
          chargeReplayStep();
          const entry = block.entries[ei];
          if (entry.kind === 'store_update') {
            const bKey = storeUpdateBatchKey(entry);
            const batch = [entry];
            ei += 1;
            if (bKey !== null) {
              while (
                ei < block.entries.length
                && block.entries[ei].kind === 'store_update'
                && storeUpdateBatchKey(block.entries[ei]) === bKey
              ) {
                chargeReplayStep();
                batch.push(block.entries[ei]);
                ei += 1;
              }
            }
            deliverReplayStoreBatch(batch);
            continue;
          }
          ei += 1;
          const entryBody = String(entry.body ?? '');
          let ef = null;
          if (typeof entry.effect_id === 'number') {
            const cand = activeEffects.get(entry.effect_id);
            if (
              cand &&
              (entry.actor === undefined || entry.actor === r) &&
              cand.op === entry.op &&
              cand.body === entryBody
            ) {
              ef = cand;
            } else {
              brokerAdmitReplayEffect(r, { localId: entry.effect_id, op: entry.op, opKind: 0 }, entry);
              throw new HydrationMismatchError(
                `hydration replay effect_id ${entry.effect_id} mismatch for ${entry.op} on actor ${slot.name}`
              );
            }
          } else {
            for (const cand of activeEffects.values()) {
              if ((entry.actor === undefined || entry.actor === r) && cand.op === entry.op && cand.body === entryBody) {
                ef = cand;
                break;
              }
            }
            if (!ef) {
              brokerAdmitReplayEffect(r, { localId: Number.isInteger(entry.effect_id) ? entry.effect_id : 1, op: entry.op, opKind: 0 }, entry);
              throw new HydrationMismatchError(`hydration replay unmatched entry for ${entry.op} on actor ${slot.name}`);
            }
          }
          activeEffects.delete(ef.localId);
          brokerAdmitReplayEffect(r, ef, entry);
          const registeredHistory = typeof registerReplayHistoryWatcher === 'function'
            ? Boolean(registerReplayHistoryWatcher(ef, entry))
            : false;
          const res = deliverReplayEntryForActor(slot.ex, ef.localId, entry);
          if (!res || res.rc !== 0) {
            throw new HydrationMismatchError(`hydration replay delivery failed for ${ef.op} (rc=${res ? res.rc : 'invalid'})`);
          }
          if (ef.opKind !== 2 && !registeredHistory && !(typeof historyWatchers !== 'undefined' && historyWatchers.has(ef.id))) {
            releaseShellEffect(ef.id);
          }
          ingestActorEffects(decodeHydrateEffects(res.out, r));
          if (consumed) {
            // Use the effect selected by the actor, after successful delivery.
            consumed.push(Object.freeze({
              ...entry, effect_id: ef.localId, actor: r, op: ef.op, body: ef.body
            }));
          }
        }
        const hydrateRes = callWasm(slot.ex, 'actor', 'actor_hydrate', null);
        if (hydrateRes.rc !== 0) {
          throw new HydrationMismatchError(`actor_hydrate rc=${hydrateRes.rc} for actor ${slot.name}`);
        }
        adoptSubtreeBeforeHydrateFrame(r, hydrateRes.out);
        const hydrateEffects = applyFrameForActor(r, hydrateRes.out, null, true, true, true);
        if (brokerEx.broker_hydration_mark_actor_bound(r >>> 0) !== 1) {
          throw new HydrationMismatchError(`HYDRATION_GATE_FAILED: broker_hydration_mark_actor_bound rejected actor ${r}`);
        }
        slot.hydrating = false;
        slot.wirBytes = null;
        anyHydrated = true;
        hydratedCount += 1;
        hydratedDeferredBatches.push([...activeEffects.values(), ...deferredTimers.values(), ...otherDeferred]);
        hydratedDeferredBatches.push(hydrateEffects);
      } catch (err) {
        slot.hydrating = false;
        releasePendingEffects(activeEffects, otherDeferred);
        releasePendingEffects(deferredTimers, []);
        if (confirmReplay || !(err instanceof HydrationMismatchError)) {
          releaseAllHydratedBatches();
          clearActorEffects(r);
          throw err;
        }
        recordError('hydration_fallback', String(err && err.message || err));
        stats.hydrationFallback = true;
        resetActorDomSlots(r);
        await resetActorSlot(slot);
        loadActorSlotProgram(slot);
        slot.wirBytes = null;
        setActorSlotDomPrefix(slot, domPrefix || resolveDomPrefix(null));
        if (
          (preHydrateJournal.hasEdits(rootEl) || Boolean(savedFocus && savedFocus.cid))
          && typeof slot.ex.actor_set_ssr_context === 'function'
        ) {
          const ctxRc = callWasm(slot.ex, 'actor', 'actor_set_ssr_context', new Uint8Array(20)).rc;
          if (ctxRc < 0) {
            throw new Error(`actor_set_ssr_context rc=${ctxRc} during isolated fallback for actor ${slot.name}`);
          }
        }
        const mountRes = callWasm(slot.ex, 'actor', 'actor_mount', null);
        if (mountRes.rc !== 0) {
          throw new Error(`actor_mount rc=${mountRes.rc} during isolated fallback for actor ${slot.name}`);
        }
        const fbActive = new Map();
        const fbOther = [];
        const ingestFallbackEffects = (effects) => {
          for (const ef of effects) {
            if (ef.k === 1) {
              fbActive.set(ef.localId, ef);
            } else if (ef.k === 2) {
              if (fbActive.delete(ef.localId)) {
                if (ef.id != null && ef.id >= 0 && !(typeof historyWatchers !== 'undefined' && historyWatchers.has(ef.id))) {
                  releaseShellEffect(ef.id);
                }
              } else {
                fbOther.push(ef);
              }
            } else if (ef.k === 3) {
              fbOther.push(ef);
            }
          }
        };
        ingestFallbackEffects(applyFrameForActor(r, mountRes.out, null, true, true));
        const orderedSnaps = [...liveStoreSnapshots.values()].sort((a, b) => a.relaySeq - b.relaySeq);
        const approvedSnaps = [];
        let seedSeq = 0;
        for (const snap of orderedSnaps) {
          if (!isStoreApprovedForActor(r, snap.store)) continue;
          seedSeq += 1;
          approvedSnaps.push({ store: snap.store, field: snap.field, relaySeq: seedSeq, valueJson: snap.valueJson });
        }
        let snapSyncErr = null;
        if (approvedSnaps.length > 0) {
          try {
            if (approvedSnaps.length > 1 && typeof slot.ex.actor_deliver_store_update_batch === 'function') {
              const snapRes = deliverStoreUpdateBatchToSlot(slot, approvedSnaps);
              if (!snapRes || snapRes.rc !== 0 || !snapRes.out || snapRes.out.length < 8) {
                snapSyncErr = `hydration snapshot batch sync failed for actor ${slot.name} (rc=${snapRes ? snapRes.rc : 'null'}, len=${snapRes && snapRes.out ? snapRes.out.length : 0})`;
              } else {
                ingestFallbackEffects(applyFrameForActor(r, snapRes.out, null, true, true));
              }
            } else {
              for (const snap of approvedSnaps) {
                const snapRes = deliverStoreUpdateToSlot(slot, snap.store, snap.field, snap.relaySeq, snap.valueJson);
                if (!snapRes || snapRes.rc !== 0 || !snapRes.out || snapRes.out.length < 8) {
                  snapSyncErr = `hydration snapshot sync failed for ${snap.store}.${snap.field} on actor ${slot.name} (rc=${snapRes ? snapRes.rc : 'null'}, len=${snapRes && snapRes.out ? snapRes.out.length : 0})`;
                  break;
                }
                ingestFallbackEffects(applyFrameForActor(r, snapRes.out, null, true, true));
              }
            }
          } catch (syncEx) {
            snapSyncErr = `hydration snapshot sync error for actor ${slot.name}: ${String(syncEx && syncEx.message || syncEx)}`;
          }
        }
        if (snapSyncErr !== null) {
          releasePendingEffects(fbActive, fbOther);
          resetActorDomSlots(r);
          isolateActorFault(r, 'hydration_snapshot_sync', snapSyncErr);
          try { brokerEx.broker_hydration_mark_actor_bound(r >>> 0); } catch {}
          continue;
        }
        slot.storeRelaySeqOffset = seedSeq;
        if (brokerEx.broker_hydration_mark_actor_bound(r >>> 0) !== 1) {
          throw new HydrationMismatchError(`HYDRATION_GATE_FAILED: broker_hydration_mark_actor_bound rejected fallback actor ${r}`);
        }
        if (!slot.faulted) {
          hydratedDeferredBatches.push([...fbActive.values(), ...fbOther]);
        } else {
          releasePendingEffects(fbActive, fbOther);
        }
      }
    }
    } catch (outerErr) {
      try { if (brokerEx && typeof brokerEx.broker_hydration_confirm === 'function') brokerEx.broker_hydration_confirm(0); } catch {}
      if (confirmReplay) {
        discardStrictHydrationHold();
        releaseAllHydratedBatches();
        preHydrateJournal.clearRoot(rootEl);
      } else {
        hydrationGateHold = false;
      }
      throw outerErr;
    } finally {
      for (const slot of actorSlots) {
        slot.wirBytes = null;
      }
      wirBytes = null;
    }
    let strictSavedFocus = savedFocus;
    if (confirmReplay) {
      if (!anyHydrated || actorSlots.length === 0 || hydratedCount !== actorSlots.length) {
        try { brokerEx.broker_hydration_confirm(0); } catch {}
        discardStrictHydrationHold();
        releaseAllHydratedBatches();
        preHydrateJournal.clearRoot(rootEl);
        throw new Error('SSR hydration unavailable');
      }
      // Fail closed before confirmation if pre-mount edits + deferred DOM
      // activations already exceed bounds, while keeping preHydrateJournal
      // actively capturing form edits across confirmReplay and async
      // capability preloading until immediately before flushPendingListeners().
      try {
        assertStrictQueueWithinBounds();
      } catch (boundErr) {
        try { brokerEx.broker_hydration_confirm(0); } catch {}
        discardStrictHydrationHold();
        releaseAllHydratedBatches();
        preHydrateJournal.clearRoot(rootEl);
        throw boundErr;
      }
      // `receipt.pending` counts all actor effects across every hydrated actor
      // awaiting dispatch upon confirmation (`deferredEffects + hydrateEffects`).
      let pending = 0;
      for (const batch of hydratedDeferredBatches) pending += batch.length;
      const receipt = Object.freeze({
        version: 1, prefix: domPrefix, consumed: Object.freeze(consumed), pending
      });
      let approved = false;
      try {
        approved = confirmReplay(receipt) === true;
      } catch (confirmErr) {
        try { brokerEx.broker_hydration_confirm(0); } catch {}
        discardStrictHydrationHold();
        releaseAllHydratedBatches();
        preHydrateJournal.clearRoot(rootEl);
        throw confirmErr;
      }
      if (!approved) {
        try { brokerEx.broker_hydration_confirm(0); } catch {}
        discardStrictHydrationHold();
        releaseAllHydratedBatches();
        preHydrateJournal.clearRoot(rootEl);
        throw new Error('SSR replay not confirmed');
      }
      try {
        assertStrictQueueWithinBounds();
        if (typeof preloadWasmCapabilities === 'function') {
          await preloadWasmCapabilities();
        }
        if (stats.disposed) return;
        strictSavedFocus = preHydrateJournal.captureFocus(rootEl) || savedFocus;
        ingestPreHydrateJournalIntoStrictQueue();
        assertStrictQueueWithinBounds();
      } catch (postConfirmErr) {
        try { brokerEx.broker_hydration_confirm(0); } catch {}
        discardStrictHydrationHold();
        releaseAllHydratedBatches();
        preHydrateJournal.clearRoot(rootEl);
        throw postConfirmErr;
      }
      if (brokerEx.broker_hydration_confirm(1) !== 1 || !brokerHydrationIsLive()) {
        discardStrictHydrationHold();
        releaseAllHydratedBatches();
        preHydrateJournal.clearRoot(rootEl);
        throw new Error('HYDRATION_GATE_FAILED: broker_hydration_confirm(1) rejected');
      }
      strictHydrateCommentSwaps.length = 0;
      strictSwapRollbacks.length = 0;
      finalizeHydratedRoot();
      strictHydrationHold = false;
      hydrationGateHold = false;
      if (rootEl) {
        try { delete rootEl._wodgetStrictBound; } catch {}
      }
    } else {
      if (actorSlots.length > 0 && (brokerEx.broker_hydration_confirm(1) !== 1 || !brokerHydrationIsLive())) {
        discardStrictHydrationHold();
        releaseAllHydratedBatches();
        throw new Error('HYDRATION_GATE_FAILED: broker_hydration_confirm(1) rejected');
      }
      hydrationGateHold = false;
    }
    if (anyHydrated) {
      stats.hydrated = true;
    }
    flushPendingDeferredDomOps();
    flushPendingListeners();
    flushDeferredHostViews();
    flushDeferredImgNotifies();
    flushPendingDomActivations();
    for (const batch of hydratedDeferredBatches) {
      dispatchEffects(batch, null);
    }
    if (confirmReplay) {
      flushPendingStrictEvents(strictSavedFocus);
    } else {
      preHydrateJournal.replayEdits(rootEl, getAllListeners(), savedFocus);
      flushPendingStrictEvents();
    }
  }

  const hydrateSsr = hydrateSsrPerActor;

