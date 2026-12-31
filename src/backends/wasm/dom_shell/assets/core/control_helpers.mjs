  function clearPureAncestors(node) {
    let cur = node;
    while (cur && cur._pureActor !== undefined) {
      delete cur._pureActor;
      cur = cur.parentNode;
    }
  }

  function canMutateActorNode(el, expectedActor = null) {
    if (!el) return false;
    const ownerActor = nodeActorIdx(el);
    if (ownerActor < 0) return false;
    if (expectedActor !== null && ownerActor !== expectedActor) return false;
    if (typeof el._actorIdx === 'number' && el._actorIdx !== ownerActor) return false;
    const roots = actorRoots.get(ownerActor);
    if (!roots || roots.size === 0) return false;
    // Single upward walk from `el` to an active actor root, verifying no
    // foreign `_actorIdx` sits along the ancestor chain.
    let cur = el;
    while (cur) {
      if (roots.has(cur)) {
        return isActiveActorRoot(cur);
      }
      if (cur !== el && typeof cur._actorIdx === 'number' && cur._actorIdx !== ownerActor) {
        return false;
      }
      cur = cur.parentNode;
    }
    return false;
  }

  function canMutatePatchNode(el, expectedActor = null) {
    if (!el || el._isActorRoot) return false;
    // Fast path for private newly constructed detached subtrees (Recovery Plan §3.4):
    // avoids redundant `rootEl.contains` + `subtreeHasForeignActor` walks on
    // freshly created nodes while preserving full checks on connected, moved,
    // hydrated, or externally accessible nodes.
    if (rootEl.isConnected && !el.isConnected && el._pureActor !== undefined) {
      return expectedActor !== null ? el._pureActor === expectedActor : el._pureActor === -2;
    }
    // For connected nodes the ancestor walk checks the active root as well.
    if (el.isConnected || isWithinAnyMountedRoot(el)) {
      return canMutateActorNode(el, expectedActor);
    }
    const ownerActor = nodeActorIdx(el);
    if (expectedActor !== null) {
      return ownerActor === expectedActor && !subtreeHasForeignActor(el, expectedActor);
    }
    if (ownerActor >= 0) {
      return canMutateActorNode(el, expectedActor);
    }
    return true;
  }

  function canInsertIntoParent(p, expectedActor = null) {
    if (!p) return false;
    if (p._isActorRoot) {
      return Boolean((!rootEl.isConnected || p.isConnected) && canMutateActorNode(p, expectedActor));
    }
    return canMutatePatchNode(p, expectedActor);
  }

  function findActorElementById(actorIdx, id) {
    if (typeof id !== 'string' || !id || !Number.isInteger(actorIdx) || actorIdx < 0) return null;
    const roots = actorRoots.get(actorIdx);
    if (!roots || roots.size === 0) return null;
    const fast = typeof document !== 'undefined' && typeof document.getElementById === 'function'
      ? document.getElementById(id)
      : null;
    if (fast && isWithinActorRoots(actorIdx, fast) && nodeActorIdx(fast) === actorIdx) return fast;
    for (const actorRoot of roots) {
      if (!isActiveActorRoot(actorRoot)) continue;
      if (typeof actorRoot.querySelectorAll === 'function') {
        for (const cand of actorRoot.querySelectorAll('[id]')) {
          if (cand.id === id && nodeActorIdx(cand) === actorIdx) return cand;
        }
      }
    }
    return null;
  }

  function resolveActorTargetElement(actorIdx, t) {
    if (!Number.isInteger(actorIdx) || actorIdx < 0) return null;
    if (!hasActorRoot(actorIdx)) return null;
    if (typeof t === 'number') {
      const el = actorNodesMap(actorIdx).get(t);
      return (el && isWithinActorRoots(actorIdx, el) && nodeActorIdx(el) === actorIdx) ? el : null;
    }
    const id = typeof t === 'string' ? t : (t && typeof t.id === 'string' ? t.id : null);
    if (!id) return null;
    return findActorElementById(actorIdx, id);
  }

