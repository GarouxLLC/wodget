  let dragAdapter = null;
  let dragAdapterLoading = false;
  const pendingDragBindings = [];
  function cancelDragSession() {
    if (dragAdapter && typeof dragAdapter.cancelDragSession === 'function') {
      dragAdapter.cancelDragSession();
    }
  }
  function cancelDragForActor(actorIdx) {
    if (dragAdapter && typeof dragAdapter.cancelForActor === 'function') {
      dragAdapter.cancelForActor(actorIdx);
    }
  }
  function dispatchDragDrop(srcId, tgtId, actorIdx = null) {
    cancelDragSession();
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked()) return;
    const ex = getActorExports(actorIdx);
    if (!ex) return;
    const w = new BW(16);
    w.u8(1); w.u32(srcId); w.u32(tgtId);
    try {
      const r = callWasm(ex, 'actor', 'actor_dispatch_event', w.out());
      stats.eventCount += 1;
      if (r.rc >= 0) applyFrame(r.out, null, false, isPerActor ? actorIdx : null);
    } catch (err) {
      if (isPerActor && actorIdx !== null && actorIdx !== undefined) {
        isolateActorFault(actorIdx, 'actor_dispatch_event', String(err && err.message || err));
      } else {
        throw err;
      }
    }
  }
  function bindDrag(el, id) {
    if (!config.dom_shell_features || config.dom_shell_features.has_drag !== true) return;
    if (el._dragBound) return;
    if (isHydrationGateBlocked()) {
      stageAuxBinding('drag', nodeActorIdx(el), id, el, (targetEl) => bindDrag(targetEl, id));
      return;
    }
    if (dragAdapter) {
      dragAdapter.bindDrag(el, id);
      return;
    }
    pendingDragBindings.push([el, id]);
    if (!dragAdapterLoading) {
      dragAdapterLoading = true;
      const p = loadLazyAdapter('drag').then((mod) => {
        dragAdapterLoading = false;
        if (stats.disposed) {
          pendingDragBindings.length = 0;
          return;
        }
        if (!mod || typeof mod.createDragAdapter !== 'function') {
          const expErr = new Error('ADAPTER_INVALID_EXPORT: drag missing createDragAdapter');
          recordError('adapter_mount_failed', expErr.message);
          throw expErr;
        }
        try {
