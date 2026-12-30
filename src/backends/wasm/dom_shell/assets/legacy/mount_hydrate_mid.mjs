        const res = deliverReplayEntry(ef.id, entry);
        if (!res || res.rc !== 0) {
          throw new HydrationMismatchError(`hydration replay delivery failed for ${ef.op} (rc=${res ? res.rc : 'invalid'})`);
        }
        ingestEffects(decodeHydrateEffects(res.out));
        if (consumed) {
          // Use the effect selected by the actor, after successful delivery.
          consumed.push(Object.freeze({
            ...entry, effect_id: ef.id, actor: ef.actor, op: ef.op, body: ef.body
          }));
        }
      }
      const deferredEffects = [...activeEffects.values(), ...deferredTimers.values(), ...otherDeferred];
      const hydrateRes = callWasm(actorEx, 'actor', 'actor_hydrate', null);
      if (hydrateRes.rc !== 0) {
        throw new HydrationMismatchError(`actor_hydrate rc=${hydrateRes.rc}`);
      }
      adoptSubtreeBeforeHydrateFrame(null, hydrateRes.out);
      const hydrateEffects = applyFrame(hydrateRes.out, null, true, null, true);
      for (let a = 0; a < sharedActorCount; a++) {
        if (brokerEx.broker_hydration_mark_actor_bound(a >>> 0) !== 1) {
          throw new HydrationMismatchError(`HYDRATION_GATE_FAILED: broker_hydration_mark_actor_bound rejected actor ${a}`);
        }
      }
      wirBytes = null;
      let strictSavedFocus = savedFocus;
      if (confirmReplay) {
        // Check pre-hydration queue bounds before confirmation without blinding
        // preHydrateJournal, so form edits typed during confirmReplay and
        // preloadWasmCapabilities() continue to be captured until immediately
        // before flushPendingListeners().
        assertStrictQueueWithinBounds();
        // `receipt.pending` counts actor effects deferred from prepare/replay
        // plus effects emitted by `actor_hydrate` awaiting dispatch upon
        // confirmation (`deferredEffects.length + hydrateEffects.length`).
        const pending = deferredEffects.length + hydrateEffects.length;
        const receipt = Object.freeze({
          version: 1, prefix: domPrefix, consumed: Object.freeze(consumed), pending
        });
        if (confirmReplay(receipt) !== true) throw new Error('SSR replay not confirmed');
        assertStrictQueueWithinBounds();
        if (typeof preloadWasmCapabilities === 'function') {
          await preloadWasmCapabilities();
        }
        if (stats.disposed) return;
        strictSavedFocus = preHydrateJournal.captureFocus(rootEl) || savedFocus;
        ingestPreHydrateJournalIntoStrictQueue();
        assertStrictQueueWithinBounds();
        if (brokerEx.broker_hydration_confirm(1) !== 1 || !brokerHydrationIsLive()) {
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
        if (brokerEx.broker_hydration_confirm(1) !== 1 || !brokerHydrationIsLive()) {
          throw new Error('HYDRATION_GATE_FAILED: broker_hydration_confirm(1) rejected');
        }
        hydrationGateHold = false;
      }
      stats.hydrated = true;
      flushPendingDeferredDomOps();
      flushPendingListeners();
      flushDeferredHostViews();
      flushDeferredImgNotifies();
      flushPendingDomActivations();
      dispatchEffects(deferredEffects, null);
      dispatchEffects(hydrateEffects, null);
      if (confirmReplay) {
        flushPendingStrictEvents(strictSavedFocus);
      } else {
        preHydrateJournal.replayEdits(rootEl, listeners, savedFocus);
        flushPendingStrictEvents();
      }
    } catch (err) {
      try { if (brokerEx && typeof brokerEx.broker_hydration_confirm === 'function') brokerEx.broker_hydration_confirm(0); } catch {}
      if (confirmReplay || !(err instanceof HydrationMismatchError)) {
        discardStrictHydrationHold();
        if (confirmReplay) preHydrateJournal.clearRoot(rootEl);
        wirBytes = null;
        throw err;
      }
      hydrationGateActive = false;
      hydrationGateHold = false;
      discardAllPendingListeners();
      deferredHostViewSyncs.length = 0;
      deferredImgNotifies.length = 0;
      pendingDomActivations.length = 0;
      clearAllPendingDeferredState();
      brokerResetActorDom(SHARED_MULTI_ACTOR_SENTINEL);
      stats.patchTotal = prevPatchTotal;
      recordError('hydration_fallback', String(err && err.message || err));
      for (const hv of hostViews.values()) { try { hv.inst.dispose(); } catch {} }
      hostViews.clear();
      try { removeAllDomListeners(nodes, listeners); } catch {}
      nodes.clear();
      nodeChildren.clear();
      nodeParent.clear();
      actorRoots.clear();
      listeners.clear();
      nodeListeners.clear();
