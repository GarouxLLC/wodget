            shellDomAbort,
            isBlocked: () => stats.disposed || strictHydrationHold || isHydrationGateBlocked(),
            nodeActorIdx,
            findContainingActorRoot,
            actorNodesMap,
            actorRoots,
            isActiveActorRoot,
            stageAuxBinding,
            dispatchDragDrop,
          });
        } catch (initErr) {
          recordError('adapter_mount_failed', String(initErr && initErr.message || initErr));
          throw initErr;
        }
        const queued = pendingDragBindings.splice(0, pendingDragBindings.length);
        for (const [qEl, qId] of queued) {
          if (!stats.disposed && qEl && qEl.isConnected && !qEl._dragBound) dragAdapter.bindDrag(qEl, qId);
        }
      }).catch((err) => {
        dragAdapterLoading = false;
        stats.adapterLoadFailures += 1;
        for (let i = pendingDragBindings.length - 1; i >= 0; i--) {
          const entry = pendingDragBindings[i];
          if (!entry || !entry[0] || !entry[0].isConnected) pendingDragBindings.splice(i, 1);
        }
        throw err;
      });
      trackAdapterLoad(p);
    }
  }

  function mountLazyHostView(el, adapterKey, cfg, getLid, dispatchJsonEvent) {
    let real = null;
    let disposed = false;
    let loadState = 'idle';
    let hasPending = false;
    let pendingScene = null;
    function startLoad() {
      if (disposed || stats.disposed || loadState === 'loading' || loadState === 'ready') return;
      loadState = 'loading';
      if (el && el.dataset) {
        el.dataset.wodgetAdapterState = 'loading';
        delete el.dataset.wodgetAdapterError;
      }
      const loadPromise = loadLazyAdapter(adapterKey).then((mod) => {
        if (disposed || stats.disposed) return;
        if (!mod || typeof mod.mountAdapter !== 'function') {
          const expErr = new Error(`ADAPTER_INVALID_EXPORT: ${adapterKey} missing mountAdapter`);
          recordError('adapter_mount_failed', expErr.message);
          throw expErr;
        }
        try {
