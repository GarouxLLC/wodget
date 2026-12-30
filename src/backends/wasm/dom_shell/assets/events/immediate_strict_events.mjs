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
