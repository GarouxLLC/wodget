  function resetActorDomSlots(actorIdx) {
    const slot = actorSlots[actorIdx];
    clearPendingListenersForActor(actorIdx);
    for (let i = deferredHostViewSyncs.length - 1; i >= 0; i--) {
      if (deferredHostViewSyncs[i][4] === actorIdx) deferredHostViewSyncs.splice(i, 1);
    }
    for (let i = deferredImgNotifies.length - 1; i >= 0; i--) {
      const entry = deferredImgNotifies[i];
      if (entry && typeof entry === 'object' && entry.actorIdx === actorIdx) {
        deferredImgNotifies.splice(i, 1);
      }
    }
    for (let i = pendingDomActivations.length - 1; i >= 0; i--) {
      const entry = pendingDomActivations[i];
      if (entry && typeof entry === 'object' && entry.actorIdx === actorIdx) {
        pendingDomActivations.splice(i, 1);
      }
    }
    clearPendingDeferredForActor(actorIdx);
    if (slot) {
      try { removeAllDomListeners(slot.nodes, slot.listeners); } catch {}
      for (const hv of slot.hostViews.values()) { try { hv.inst.dispose(); } catch {} }
      slot.hostViews.clear();
      slot.listeners.clear();
      slot.nodeListeners.clear();
      clearRecoveryIndexes(slot);
      slot.nodes.clear();
    }
    clearActorEffects(actorIdx);
    const ownedDeclaredSlots = [];
    for (const [sId, owner] of slotOwners.entries()) {
      if (owner === actorIdx) ownedDeclaredSlots.push(sId);
    }
    const handled = new Set();
    for (const sId of ownedDeclaredSlots) {
      let sEl = hostSurfaceSlots.get(sId) || layoutSlots.get(sId) || null;
      if (!sEl && rootEl && typeof rootEl.querySelectorAll === 'function') {
        for (const cand of rootEl.querySelectorAll(`[data-wodget-slot="${sId}"]`)) {
          if (hasSlotAncestorWithin(cand, rootEl)) continue;
          sEl = cand;
          break;
        }
      }
      if (sEl) {
        handled.add(sEl);
        try { sEl.replaceChildren(); } catch {}
        delete sEl._actorIdx;
        delete sEl._isActorRoot;
        delete sEl._slotId;
        if (!hostSurfaceSlots.has(sId)) layoutSlots.set(sId, sEl);
      }
    }
    const prevRoots = actorRoots.get(actorIdx);
    if (prevRoots) {
      for (const rEl of prevRoots) {
        if (handled.has(rEl)) continue;
        handled.add(rEl);
        try { rEl.replaceChildren(); } catch {}
        delete rEl._actorIdx;
        delete rEl._isActorRoot;
        delete rEl._slotId;
        if (rEl.parentNode === rootEl && !hostSurfaceElements.has(rEl)) {
          try { rootEl.removeChild(rEl); } catch {}
        }
      }
    }
    if (rootEl && rootEl.children) {
      const defaultSlotName = `a${actorIdx}`;
      for (const cand of Array.from(rootEl.children)) {
        if (handled.has(cand)) continue;
        if (cand.getAttribute && cand.getAttribute('data-wodget-slot') === defaultSlotName) {
          handled.add(cand);
          try { rootEl.removeChild(cand); } catch {}
        }
      }
    }
    actorRoots.delete(actorIdx);
    resetRecoveryDom(actorIdx);
  }

