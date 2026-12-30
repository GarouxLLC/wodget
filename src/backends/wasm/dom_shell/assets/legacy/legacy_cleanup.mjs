
  function clearMountReferences() {
    actorEx = null;
    aMem = null;
    brokerEx = null;
    bMem = null;
    actorLoaded = null;
    brokerLoaded = null;
    wirBytes = null;
    lastDisp = null;
    activeNativeEvent = null;
    disposeOnMountError = null;
    actorTelemetryByIdx.clear();
    clearGrantMaps();
  }

  function unmount() {
    if (unmountStarted || stats.disposed) return;
    unmountStarted = true;
    mountAborted = true;
    stats.disposed = true;
    try { discardStrictHydrationHold(); } catch {}
    try {
      if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ === 'function') {
        globalThis.__WODGET_REGISTER_SWAP_ADMITTER__(rootEl, null);
      }
    } catch {}
    try { shellDomAbort.abort(); } catch {}
    for (const effectId of Array.from(liveBrokerCalls.keys())) { try { cancelBrokerEffect(effectId); } catch {} }
    liveBrokerCalls.clear();
    for (const hv of hostViews.values()) { try { hv.inst.dispose(); } catch {} }
    hostViews.clear();
    if (actorEx && typeof actorEx.actor_dispose === 'function') try { actorEx.actor_dispose(); } catch {}
    try { brokerResetActorDom(SHARED_MULTI_ACTOR_SENTINEL); } catch {}
    wirBytes = null;
    try { brokerDispose(); } catch {}
    releaseAdapters();
    actorApiSlots.clear();
    releaseHydrationResources();
    releaseHistoryResources();
    releaseCapabilityResources();
    releaseMountResources();
  }
