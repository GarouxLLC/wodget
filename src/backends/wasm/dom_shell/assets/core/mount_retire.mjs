
  function brokerRetireActor(actorIdx) {
    if (brokerDisposed || !brokerEx || typeof brokerEx.broker_retire_actor !== 'function') {
      return 0;
    }
    return brokerEx.broker_retire_actor(actorIdx >>> 0);
  }

  function isolateActorFault(actorIdx, code, message) {
    recordError(code, message);
    const slot = actorSlots[actorIdx];
    if (!slot || slot.faulted) return;
    slot.faulted = true;
    stats.isolatedActorFaults += 1;
    try { clearPendingListenersForActor(actorIdx); } catch {}
    try { removeAllDomListeners(slot.nodes, slot.listeners); } catch {}
    slot.listeners.clear();
    slot.nodeListeners.clear();
    clearFrameState(slot);
    try { brokerRetireActor(actorIdx); } catch {}
