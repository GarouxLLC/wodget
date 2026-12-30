//! Browser event capture and release during replay and confirmation.
pub(super) const HYDRATION_EVENTS: &str = r#"
  function measureStrictEventBytes(item) {
    if (!item || typeof item !== 'object') return 16;
    if (item.kind === 'encoded') {
      return item.payload && typeof item.payload.byteLength === 'number'
        ? Math.max(16, item.payload.byteLength)
        : 16;
    }
    if (item.kind === 'json') {
      try {
        return Math.max(16, enc.encode(JSON.stringify(item.json ?? null)).byteLength);
      } catch {
        return 64;
      }
    }
    if (item.kind === 'journal_edit') {
      const e = item.entry;
      if (!e || typeof e !== 'object') return 16;
      if (e.kind === 'text' && typeof e.value === 'string') {
        return Math.max(16, enc.encode(e.value).byteLength);
      }
      if (e.kind === 'select' && Array.isArray(e.values)) {
        let total = 16;
        for (const v of e.values) total += enc.encode(String(v)).byteLength;
        return total;
      }
      return 32;
    }
    return 16;
  }

  function queueStrictEvent(item, prepend = false) {
    if (stats.disposed || !strictHydrationHold) return false;
    const itemBytes = measureStrictEventBytes(item);
    if (pendingStrictEvents.length >= MAX_PENDING_STRICT_EVENTS) {
      if (!pendingStrictOverflowReason) {
        pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_EVENTS} entries`;
        recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
      }
      return false;
    }
    if (pendingStrictBytes + itemBytes > MAX_PENDING_STRICT_BYTES) {
      if (!pendingStrictOverflowReason) {
        pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_BYTES} bytes`;
        recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
      }
      return false;
    }
    pendingStrictBytes += itemBytes;
    if (prepend) pendingStrictEvents.unshift(item);
    else pendingStrictEvents.push(item);
    return true;
  }

  function assertStrictQueueWithinBounds() {
    if (!pendingStrictOverflowReason && strictHydrationHold) {
      const peeked = typeof preHydrateJournal !== 'undefined' && typeof preHydrateJournal.peekEdits === 'function'
        ? preHydrateJournal.peekEdits(rootEl)
        : [];
      if (peeked.length > 0) {
        if (pendingStrictEvents.length + peeked.length > MAX_PENDING_STRICT_EVENTS) {
          pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_EVENTS} entries`;
          recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
        } else {
          let extraBytes = 0;
          for (let i = 0; i < peeked.length; i++) {
            extraBytes += measureStrictEventBytes({ kind: 'journal_edit', entry: peeked[i] });
            if (pendingStrictBytes + extraBytes > MAX_PENDING_STRICT_BYTES) {
              pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_BYTES} bytes`;
              recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
              break;
            }
          }
        }
      }
    }
    if (pendingStrictOverflowReason) {
      const err = new Error(pendingStrictOverflowReason);
      err.code = 'STRICT_HYDRATION_QUEUE_OVERFLOW';
      throw err;
    }
  }

  function ingestPreHydrateJournalIntoStrictQueue() {
    if (!strictHydrationHold) return;
    const preEdits = typeof preHydrateJournal !== 'undefined' && typeof preHydrateJournal.takeEdits === 'function'
      ? preHydrateJournal.takeEdits(rootEl)
      : [];
    for (let i = preEdits.length - 1; i >= 0; i--) {
      queueStrictEvent({ kind: 'journal_edit', entry: preEdits[i] }, true);
    }
    if (rootEl) rootEl._wodgetStrictBound = true;
  }

  function flushPendingListeners() {
    if (stats.disposed || strictHydrationHold || isHydrationGateBlocked()) return;
    if (pendingListeners.size > 0) {
      const staged = Array.from(pendingListeners.values());
      pendingListeners.clear();
      for (const rec of staged) {
        if (stats.disposed) break;
        if (isActorFaulted(rec.actorIdx)) continue;
        if (actorNodesMap(rec.actorIdx).get(rec.id) !== rec.el) continue;
        installDomListener(rec.actorIdx, rec.id, rec.ev, rec.lid, rec.flags, rec.el);
      }
    }
    if (pendingCompositionEls.size > 0) {
      const compList = Array.from(pendingCompositionEls.values());
      pendingCompositionEls.clear();
      for (const rec of compList) {
        if (stats.disposed) break;
        if (isActorFaulted(rec.actorIdx)) continue;
        if (actorNodesMap(rec.actorIdx).get(rec.id) !== rec.el) continue;
        attachCompositionListeners(rec.el);
      }
    }
    if (pendingAuxBindings.size > 0) {
      const auxList = Array.from(pendingAuxBindings.values());
      pendingAuxBindings.clear();
      for (const rec of auxList) {
        if (stats.disposed) break;
        if (rec.actorIdx !== null && rec.actorIdx >= 0 && isActorFaulted(rec.actorIdx)) continue;
        if (!rec.el || !rec.el.isConnected) continue;
        try { rec.bindFn(rec.el); } catch {}
      }
    }
  }

  function flushDeferredHostViews() {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked() || deferredHostViewSyncs.length === 0) return;
    const list = deferredHostViewSyncs.splice(0, deferredHostViewSyncs.length);
    for (const [hid, hop, hlid, harg, hActor] of list) {
      if (stats.disposed) break;
      syncHostView(hid, hop, hlid, harg, hActor);
    }
  }

  function flushDeferredImgNotifies() {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked() || deferredImgNotifies.length === 0) return;
    const list = deferredImgNotifies.splice(0, deferredImgNotifies.length);
    for (const entry of list) {
      if (stats.disposed) break;
      try { (typeof entry === 'function' ? entry : entry.run)(); } catch {}
    }
  }

  function flushPendingDomActivations() {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked() || pendingDomActivations.length === 0) return;
    const list = pendingDomActivations.splice(0, pendingDomActivations.length);
    for (const entry of list) {
      if (stats.disposed) break;
      try { (typeof entry === 'function' ? entry : entry.run)(); } catch {}
    }
  }

  function flushPendingStrictEvents(savedFocus = undefined) {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked()) return;
    if (pendingStrictEvents.length > 0) {
      const queued = pendingStrictEvents.splice(0, pendingStrictEvents.length);
      pendingStrictBytes = 0;
      pendingStrictOverflowReason = null;
      for (const item of queued) {
        if (stats.disposed) break;
        if (item.kind === 'journal_edit') {
          if (typeof preHydrateJournal !== 'undefined' && typeof preHydrateJournal.replaySingleEdit === 'function') {
            preHydrateJournal.replaySingleEdit(rootEl, item.entry, getAllListeners());
          }
          continue;
        }
        if (item.kind === 'dom_activation') {
          item.run();
          continue;
        }
        if (isActorFaulted(item.actorIdx)) continue;
        if (item.kind === 'json') {
          dispatchJsonEventForActor(item.actorIdx, item.lid, item.json, true);
        } else if (item.kind === 'focuswithin') {
          const targetEl = actorNodesMap(item.actorIdx).get(item.nodeId);
          if (!targetEl || !targetEl.isConnected) continue;
          if (item.within) {
            if (!targetEl._fw) {
              targetEl._fw = true;
              dispatchJsonEventForActor(item.actorIdx, item.lid, { within: true });
            }
          } else if (targetEl._fw) {
            targetEl._fw = false;
            dispatchJsonEventForActor(item.actorIdx, item.lid, { within: false });
          }
        } else if (item.kind === 'encoded') {
          const slotEx = getActorExports(item.actorIdx);
          if (!slotEx) continue;
          try {
            const res = callWasm(slotEx, 'actor', 'actor_dispatch_event', item.payload);
            stats.eventCount += 1;
            if (res.rc >= 0) applyFrame(res.out, null, false, item.actorIdx);
          } catch (err) {
            if (isPerActor && item.actorIdx !== null && item.actorIdx !== undefined) {
              isolateActorFault(item.actorIdx, 'actor_dispatch_event', String(err && err.message || err));
            } else {
              throw err;
            }
          }
        }
      }
    }
    if (
      savedFocus !== undefined
      && !stats.disposed
      && typeof preHydrateJournal !== 'undefined'
      && typeof preHydrateJournal.finishStrictReplay === 'function'
    ) {
      preHydrateJournal.finishStrictReplay(rootEl, savedFocus);
    }
    if (pendingStrictHistoryNotify && !stats.disposed) {
      pendingStrictHistoryNotify = false;
      if (typeof notifyHistoryWatchers === 'function') notifyHistoryWatchers();
    }
  }
"#;
