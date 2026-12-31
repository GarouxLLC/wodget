
  function isolateActorFault(actorIdx, code, message) {
    recordError(code, message);
    const slot = actorSlots[actorIdx];
    if (!slot || slot.faulted) return;
    slot.faulted = true;
    stats.isolatedActorFaults += 1;
    try { clearPendingListenersForActor(actorIdx); } catch {}
    if (isHydrationGateBlocked()) clearPendingDeferredForActor(actorIdx);
    try { removeAllDomListeners(slot.nodes, slot.listeners); } catch {}
    slot.listeners.clear();
    slot.nodeListeners.clear();
    clearFrameState(slot);
    try { brokerRetireActor(actorIdx); } catch {}
    for (const hv of slot.hostViews.values()) { try { hv.inst.dispose(); } catch {} }
    slot.hostViews.clear();
    try { cancelDragForActor(actorIdx); } catch {}
    clearActorEffects(actorIdx);
  }
