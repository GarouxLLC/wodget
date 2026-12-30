
  async function resetActorInstance() {
    if (actorEx && typeof actorEx.actor_dispose === 'function') {
      try { actorEx.actor_dispose(); } catch {}
    }
    actorEx = null;
    aMem = null;
    if (stats.disposed || mountAborted || !actorLoaded) return;
    let freshInst;
    try {
      freshInst = await WebAssembly.instantiate(actorLoaded.mod, makeWasiImports(() => aMem, null));
    } catch (err) {
      if (isWasmMemoryAllocationError(err)) {
        throw makeWasmAllocationError(err, 'actor', 1, 0);
      }
      throw err;
    }
    const freshEx = freshInst && freshInst.exports ? freshInst.exports : null;
    if (stats.disposed || mountAborted) {
      if (freshEx && typeof freshEx.actor_dispose === 'function') {
        try { freshEx.actor_dispose(); } catch {}
      }
      return;
    }
    actorEx = freshEx;
    aMem = actorEx ? actorEx.memory : null;
  }

  function collectReplayEntries(domPrefix, preIndexedScripts = null) {
    const strict = Boolean(confirmReplay);
    const entries = [];
    if (typeof document === 'undefined') return entries;
    const pushEntry = (entry) => {
      if (!entry || typeof entry !== 'object') return;
      entries.push(entry);
    };
    const scripts = preIndexedScripts
      ? preIndexedScripts
      : indexReplayScripts(domPrefix, false, 0).sharedScripts;
    for (const scriptEl of scripts) {
      const raw = scriptEl.textContent || '';
      if (!raw.trim()) {
        if (strict) throw new HydrationMismatchError(`empty replay script block for prefix "${domPrefix}"`);
        continue;
      }
      let parsed;
      try {
        parsed = JSON.parse(raw);
      } catch (err) {
        recordError('hydrate_replay_parse', String(err && err.message || err));
        if (strict) {
          throw new HydrationMismatchError(`malformed replay JSON: ${String(err && err.message || err)}`);
        }
        continue;
      }
      if (strict) {
        if (!Array.isArray(parsed)) {
          throw new HydrationMismatchError('strict replay batch must be a JSON array');
        }
        for (const item of parsed) {
          validateStrictReplayEffectEntry(item, null);
          entries.push(item);
        }
      } else if (Array.isArray(parsed)) {
        for (const item of parsed) pushEntry(item);
      } else {
        pushEntry(parsed);
      }
    }
    return entries;
  }

  function deliverReplayEntry(effectId, entry) {
    return deliverReplayEntryForActor(actorEx, effectId, entry);
  }

  function decodeHydrateEffects(bytes) {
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
        effects.push({ k: 1, id: rawId, localId: rawId, actor: rawActor, opKind, op, body });
      } else if (ek === 2) {
        const rawId = r.u32();
        effects.push({ k: 2, id: rawId, localId: rawId, actor: null });
      } else if (ek === 3) {
        const rawId = r.u32(), ms = r.u32();
        effects.push({ k: 3, id: rawId, localId: rawId, actor: null, ms });
      }
    }
    for (let i = 0; i < 7; i++) stats.telemetry[i] = r.u32();
    return effects;
  }

  async function hydrateSsr() {
    hydrationGateActive = true;
    hydrationGateHold = true;
    if (confirmReplay) strictHydrationHold = true;
    const sharedActorCount = Math.max(1, Number(config.actor_count) || 1);
    if (!brokerEx || typeof brokerEx.broker_hydration_begin !== 'function' || brokerEx.broker_hydration_begin(sharedActorCount >>> 0) !== 1) {
      throw new HydrationMismatchError('HYDRATION_GATE_FAILED: broker_hydration_begin rejected');
    }
    try {
      flushSwaps(!confirmReplay);
    } catch (swapErr) {
      if (confirmReplay || !(swapErr instanceof HydrationMismatchError)) {
        try { if (brokerEx && typeof brokerEx.broker_hydration_confirm === 'function') brokerEx.broker_hydration_confirm(0); } catch {}
        discardStrictHydrationHold();
        if (confirmReplay) preHydrateJournal.clearRoot(rootEl);
        throw swapErr;
      }
      recordError('hydration_swap_rejected', String(swapErr && swapErr.message || swapErr));
      try { brokerEx.broker_hydration_confirm(0); } catch {}
      hydrationGateActive = false;
      hydrationGateHold = false;
      brokerResetActorDom(SHARED_MULTI_ACTOR_SENTINEL);
      const savedFocus = preHydrateJournal.captureFocus(rootEl);
      const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
      rootEl.replaceChildren();
      clearHostSurfaceElements(false);
      layoutSlots.clear();
      await resetActorInstance();
      stats.hydrationFallback = true;
      mountCsrFallback(domPrefix, savedFocus);
      return;
    }
