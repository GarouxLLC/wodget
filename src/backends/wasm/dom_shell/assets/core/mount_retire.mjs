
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
    try { brokerResetActorDom(actorIdx); } catch {}
    for (const hv of slot.hostViews.values()) { try { hv.inst.dispose(); } catch {} }
    slot.hostViews.clear();
    try { cancelDragForActor(actorIdx); } catch {}
    clearActorEffects(actorIdx);
  }

  function getAllListeners() {
    return (el, ev) => {
      if (!el || el._wid === undefined) return false;
      const ownerActor = nodeActorIdx(el);
      if (ownerActor < 0) return false;
      return actorListenersMap(ownerActor).has(`${el._wid}:${ev}`);
    };
  }
