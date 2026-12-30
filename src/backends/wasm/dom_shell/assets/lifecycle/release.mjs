  function releaseMountResources() {
    for (const c of inFlightCtrl.values()) { try { c.abort(); } catch {} }
    inFlightCtrl.clear();
    stats.inFlight = 0;
    for (const t of timers.values()) { try { clearTimeout(t); } catch {} }
    timers.clear();
    openPopovers.clear();
    syncPopoverDismissListeners();
    try { removeAllDomListeners(nodes, listeners); } catch {}
    if (preserveDomOnUnmount) {
      try { clearNodeShellProps(nodes); } catch {}
      for (let i = strictHydrateCommentSwaps.length - 1; i >= 0; i--) {
        const swap = strictHydrateCommentSwaps[i];
        try {
          if (swap && swap.tn && swap.tn.parentNode === swap.parent) {
            swap.parent.replaceChild(swap.comment, swap.tn);
          }
        } catch {}
      }
      for (let i = strictSwapRollbacks.length - 1; i >= 0; i--) {
        const sb = strictSwapRollbacks[i];
        try {
          if (sb && sb.slot && Array.isArray(sb.prevNodes)) {
            sb.slot.replaceChildren(...sb.prevNodes);
          }
          if (sb && sb.tplClone && sb.tplParent) {
            if (sb.tplNext && sb.tplNext.parentNode === sb.tplParent) {
              sb.tplParent.insertBefore(sb.tplClone, sb.tplNext);
            } else {
              sb.tplParent.appendChild(sb.tplClone);
            }
          }
          if (sb && sb.meta && sb.metaParent) {
            if (sb.metaNext && sb.metaNext.parentNode === sb.metaParent) {
              sb.metaParent.insertBefore(sb.meta, sb.metaNext);
            } else {
              sb.metaParent.appendChild(sb.meta);
            }
          }
        } catch {}
      }
    }
    strictHydrateCommentSwaps.length = 0;
    strictSwapRollbacks.length = 0;
    if (!preserveDomOnUnmount) {
      try { rootEl.replaceChildren(); } catch {}
    }
    try { clearHostSurfaceElements(true, preserveDomOnUnmount); } catch {}
    nodes.clear();
    disposeFrameSession();
    actorRoots.clear();
    layoutSlots.clear();
    hostSurfaceSlots.clear();
    hostSurfaceElements.clear();
    slotOwners.clear();
    listeners.clear();
    nodeListeners.clear();
    discardAllPendingListeners();
    mountedRoots.delete(rootEl);
    try {
      finalDisposedStats = cloneDetachedStats(buildStatsSnapshot(true));
    } catch {
      finalDisposedStats = cloneDetachedStats(null);
    }
    clearMountReferences();
  }

  function buildStatsSnapshot(isDisposedSnapshot = false) {
    return {
      ...stats,
      compiledActorJsBytes: 0,
      sesJsBytes: 0,
      ...actorStats(isDisposedSnapshot),
      brokerMemoryBytes: isDisposedSnapshot ? 0 : (bMem ? bMem.buffer.byteLength : 0),
      liveBrokerCalls: isDisposedSnapshot ? 0 : liveBrokerCalls.size,
      inFlightRequests: isDisposedSnapshot ? 0 : inFlightCtrl.size,
      activeTimers: isDisposedSnapshot ? 0 : timers.size,
      stagedListeners: isDisposedSnapshot ? 0 : (pendingListeners.size + pendingCompositionEls.size + pendingAuxBindings.size),
      strictPendingEvents: isDisposedSnapshot ? 0 : pendingStrictEvents.length,
      strictPendingBytes: isDisposedSnapshot ? 0 : pendingStrictBytes,
    };
  }

