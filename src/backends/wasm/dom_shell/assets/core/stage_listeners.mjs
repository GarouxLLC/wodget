  function stageOrAttachComposition(actorIdx, id, el) {
    if (!el) return;
    if (isHydrationGateBlocked()) {
      const ak = (actorIdx !== null && actorIdx !== undefined) ? actorIdx : -1;
      pendingCompositionEls.set(`${ak}:${id}`, { actorIdx, id, el });
      return;
    }
    attachCompositionListeners(el);
  }

  function stageAuxBinding(kind, actorIdx, id, el, bindFn) {
    if (!el || typeof bindFn !== 'function') return;
    const ak = (actorIdx !== null && actorIdx !== undefined) ? actorIdx : -1;
    const nid = (id !== null && id !== undefined) ? id : 0;
    pendingAuxBindings.set(`${kind}:${ak}:${nid}`, { actorIdx, id: nid, el, bindFn });
  }

  function clearPendingListenersForNode(actorIdx, id) {
    const ak = (actorIdx !== null && actorIdx !== undefined) ? actorIdx : -1;
    const nodePrefix = `${ak}:${id}:`;
    for (const k of Array.from(pendingListeners.keys())) {
      if (k.startsWith(nodePrefix)) pendingListeners.delete(k);
    }
    pendingCompositionEls.delete(`${ak}:${id}`);
    for (const [k, rec] of Array.from(pendingAuxBindings.entries())) {
      if (rec.id === id && ((rec.actorIdx ?? -1) === ak || ak === -1)) {
        pendingAuxBindings.delete(k);
      }
    }
  }

  function clearPendingListenersForActor(actorIdx) {
    const ak = (actorIdx !== null && actorIdx !== undefined) ? actorIdx : -1;
    const actorPrefix = `${ak}:`;
    for (const k of Array.from(pendingListeners.keys())) {
      if (k.startsWith(actorPrefix)) pendingListeners.delete(k);
    }
    for (const k of Array.from(pendingCompositionEls.keys())) {
      if (k.startsWith(actorPrefix)) pendingCompositionEls.delete(k);
    }
    for (const [k, rec] of Array.from(pendingAuxBindings.entries())) {
      if ((rec.actorIdx ?? -1) === ak) pendingAuxBindings.delete(k);
    }
  }

