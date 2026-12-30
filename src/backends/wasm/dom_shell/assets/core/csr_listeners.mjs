  // A CSR-only bundle rejects replay before allocating the mount. Its
  // listeners are always live, including native composition listeners.
  function isHydrationGateBlocked(){return false;}
  function stageOrAttachComposition(_actor,_id,el){attachCompositionListeners(el);}
  function clearPendingListenersForNode(){}
  function clearPendingListenersForActor(){}
  function stageAuxBinding(){throw Error('SSR hydration unavailable');}
  function clearAllPendingDeferredState(){}
