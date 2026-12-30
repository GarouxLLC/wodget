    const consumed = confirmReplay ? [] : null;
    const savedFocus = preHydrateJournal.captureFocus(rootEl);
    const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
    const prevPatchTotal = stats.patchTotal;
    try {
      const sharedReplayIdx = indexReplayScripts(domPrefix, false, 0);
      const replayEntries = collectReplayEntries(domPrefix, sharedReplayIdx.sharedScripts);
      loadActorProgramIfNeeded();
      setActorDomPrefix(domPrefix || null);
      const activeEffects = new Map();
      const deferredTimers = new Map();
      const otherDeferred = [];
      const ingestEffects = (effects) => {
        for (const ef of effects) {
          if (ef.k === 1) {
            activeEffects.set(ef.id, ef);
          } else if (ef.k === 2) {
            if (!activeEffects.delete(ef.id) && !deferredTimers.delete(ef.id)) {
              otherDeferred.push(ef);
            }
          } else if (ef.k === 3) {
            deferredTimers.set(ef.id, ef);
          } else {
            otherDeferred.push(ef);
          }
        }
      };
      if (typeof actorEx.actor_hydrate_prepare === 'function') {
        const prepRes = callWasm(actorEx, 'actor', 'actor_hydrate_prepare', null);
        if (prepRes.rc !== 0) {
          throw new HydrationMismatchError(`actor_hydrate_prepare rc=${prepRes.rc}`);
        }
        ingestEffects(decodeHydrateEffects(prepRes.out));
      }
      let replaySteps = 0;
      for (const entry of replayEntries) {
        if (++replaySteps > 1024) {
          throw new HydrationMismatchError('hydration replay exceeded step limit');
        }
        const entryBody = String(entry.body ?? '');
        let ef = null;
        if (typeof entry.effect_id === 'number') {
          const cand = activeEffects.get(entry.effect_id);
          if (
            cand &&
            cand.actor === entry.actor &&
            cand.op === entry.op &&
            cand.body === entryBody
          ) {
            ef = cand;
          } else {
            brokerAdmitReplayEffect(Number.isInteger(entry.actor) ? entry.actor : 0, { localId: entry.effect_id, op: entry.op, opKind: 0 }, entry);
            throw new HydrationMismatchError(
              `hydration replay effect_id ${entry.effect_id} mismatch for ${entry.op}`
            );
          }
        } else {
          for (const cand of activeEffects.values()) {
            if (cand.actor === entry.actor && cand.op === entry.op && cand.body === entryBody) {
              ef = cand;
              break;
            }
          }
          if (!ef) {
            brokerAdmitReplayEffect(Number.isInteger(entry.actor) ? entry.actor : 0, { localId: Number.isInteger(entry.effect_id) ? entry.effect_id : 1, op: entry.op, opKind: 0 }, entry);
            throw new HydrationMismatchError(`hydration replay unmatched entry for ${entry.op}`);
          }
        }
        activeEffects.delete(ef.id);
        brokerAdmitReplayEffect(ef.actor, ef, entry);
