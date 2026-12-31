  // A CSR-only bundle rejects replay before allocating the mount. Its
  // listeners are always live, including native composition listeners.
  function isHydrationGateBlocked(){return false;}
  function stageOrAttachComposition(_actor,_id,el){attachCompositionListeners(el);}
  function clearPendingListenersForNode(){}
  function clearPendingListenersForActor(){}
  function stageAuxBinding(){throw Error('SSR hydration unavailable');}
  // Shared patch handlers reference these only behind the hydration gate.
  // Keep them local and fail closed if a CSR handler ever enters that path.
  const cancelPendingDeferredInsert = stageAuxBinding,
        clearPendingDeferredForActor = stageAuxBinding,
        deferLiveInsert = stageAuxBinding,
        isLiveRegionEl = stageAuxBinding,
        isPendingInsertInto = stageAuxBinding,
        pendingInsertKey = stageAuxBinding,
        queueDeferredDomOp = stageAuxBinding,
        shouldDeferLiveWrite = stageAuxBinding,
        subtreeHasLiveRegion = stageAuxBinding;
  const pendingDeferredInserts = { get: stageAuxBinding },
        pendingLogicalOrder = pendingDeferredInserts;
  function clearAllPendingDeferredState(){}
