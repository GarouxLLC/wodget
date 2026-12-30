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

