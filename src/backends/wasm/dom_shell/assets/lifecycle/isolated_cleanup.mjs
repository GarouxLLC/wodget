
  function clearMountReferences() {{
    for (let i = 0; i < actorSlots.length; i++) {{
      const slot = actorSlots[i];
      if (!slot) continue;
      slot.ex = null;
      slot.mem = null;
      slot.mod = null;
      slot.wirBytes = null;
      slot.nodes.clear();
      clearFrameState(slot);
      slot.listeners.clear();
      slot.nodeListeners.clear();
      slot.hostViews.clear();
    }}
    actorSlots.length = 0;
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
{release_telemetry}    clearGrantMaps();
  }}

  function unmount() {{
    if (unmountStarted || stats.disposed) return;
    unmountStarted = true;
    mountAborted = true;
    stats.disposed = true;
    try {{ discardStrictHydrationHold(); }} catch {{}}
    try {{
      if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ === 'function') {{
        globalThis.__WODGET_REGISTER_SWAP_ADMITTER__(rootEl, null);
      }}
    }} catch {{}}
    try {{ shellDomAbort.abort(); }} catch {{}}
    for (const effectId of Array.from(liveBrokerCalls.keys())) {{ try {{ cancelBrokerEffect(effectId); }} catch {{}} }}
    liveBrokerCalls.clear();
    for (const slot of actorSlots) {{
      for (const hv of slot.hostViews.values()) {{ try {{ hv.inst.dispose(); }} catch {{}} }}
      slot.hostViews.clear();
    }}
    for (const hv of hostViews.values()) {{ try {{ hv.inst.dispose(); }} catch {{}} }}
    hostViews.clear();
    for (const slot of actorSlots) {{
      try {{ removeAllDomListeners(slot.nodes, slot.listeners); }} catch {{}}
      if (preserveDomOnUnmount) {{ try {{ clearNodeShellProps(slot.nodes); }} catch {{}} }}
      if (slot.ex && typeof slot.ex.actor_dispose === 'function') try {{ slot.ex.actor_dispose(); }} catch {{}}
      try {{ brokerResetActorDom(slot.idx); }} catch {{}}
      try {{ brokerRetireActor(slot.idx); }} catch {{}}
      slot.nodes.clear();
      clearFrameState(slot);
      slot.listeners.clear();
      slot.nodeListeners.clear();
      slot.wirBytes = null;
    }}
    wirBytes = null;
    clearAllEffects();
    if(typeof clearRelayState==='function')clearRelayState();
    try {{ brokerDispose(); }} catch {{}}
    releaseAdapters();
    actorApiSlots.clear();
    releaseHydrationResources();
    releaseHistoryResources();
    releaseCapabilityResources();
    releaseMountResources();
  }}
