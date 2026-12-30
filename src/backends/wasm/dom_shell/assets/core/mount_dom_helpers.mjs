
  let activePendingDomSync = null;

  function nodeActorIdx(el) {
    let cur = el;
    while (cur && cur !== rootEl) {
      if (typeof cur._actorIdx === 'number') return cur._actorIdx;
      cur = cur.parentNode;
    }
    return -1;
  }

  function actorAllowedHostOps(actorIdx) {
    if (Array.isArray(config.actor_host_ops)) {
      if (Number.isInteger(actorIdx) && actorIdx >= 0 && actorIdx < config.actor_host_ops.length && Array.isArray(config.actor_host_ops[actorIdx])) {
        return config.actor_host_ops[actorIdx];
      }
      return [];
    }
    return [];
  }

  function subtreeHasForeignActor(node, targetActor) {
    if (!node) return false;
    if (typeof node._actorIdx === 'number' && node._actorIdx !== targetActor) return true;
    if (node.childNodes && node.childNodes.length) {
      for (const ch of node.childNodes) {
        if (subtreeHasForeignActor(ch, targetActor)) return true;
      }
    }
    return false;
  }

  function subtreeHasAnyActor(node) {
    if (!node) return false;
    if (typeof node._actorIdx === 'number') return true;
    if (node.childNodes && node.childNodes.length) {
      for (const ch of node.childNodes) {
        if (subtreeHasAnyActor(ch)) return true;
      }
    }
    return false;
  }

  function stampSubtreeActor(node, actorIdx) {
    if (!node || !Number.isInteger(actorIdx) || actorIdx < 0) return;
    node._actorIdx = actorIdx;
    if (node.childNodes && node.childNodes.length) {
      for (const ch of node.childNodes) {
        stampSubtreeActor(ch, actorIdx);
      }
    }
  }

  function isActiveActorRoot(r) {
    if (!r) return false;
    if (rootEl.contains(r)) return true;
    return hostSurfaceElements.has(r) && (!rootEl.isConnected || r.isConnected);
  }

  function addActorRoot(actorIdx, el) {
    let set = actorRoots.get(actorIdx);
    if (!set) {
      set = new Set();
      actorRoots.set(actorIdx, set);
    }
    set.add(el);
  }

  function hasActorRoot(actorIdx, el = null) {
    const set = actorRoots.get(actorIdx);
    if (!set || set.size === 0) return false;
    return el === null ? true : set.has(el);
  }

  function findContainingActorRoot(actorIdx, el) {
    if (!el) return null;
    const set = actorRoots.get(actorIdx);
    if (!set) return null;
    for (const r of set) {
      if (isActiveActorRoot(r) && r.contains(el)) return r;
    }
    return null;
  }

  function isWithinActorRoots(actorIdx, el) {
    return findContainingActorRoot(actorIdx, el) !== null;
  }

  function isWithinAnyMountedRoot(el) {
    if (!el) return false;
    if (rootEl.contains(el)) return true;
    for (const r of hostSurfaceElements) {
      if (isActiveActorRoot(r) && r.contains(el)) return true;
    }
    return false;
  }

  function hasSlotAncestorWithin(el, root) {
    let cur = el ? el.parentNode : null;
    while (cur && cur !== root) {
      if (cur.nodeType === 1 && cur.hasAttribute && cur.hasAttribute('data-wodget-slot')) {
        return true;
      }
      cur = cur.parentNode;
    }
    return false;
  }

  function actorNameMatchesManifest(actorIdx, name) {
    if (!Array.isArray(config.actor_names)) return true;
    return Number.isInteger(actorIdx) && actorIdx >= 0 && actorIdx < config.actor_names.length && config.actor_names[actorIdx] === name;
  }

  function clearHostSurfaceElements(releaseMounted = false, preserveChildren = false) {
    for (const sEl of hostSurfaceElements) {
      try {
        if (!preserveChildren) sEl.replaceChildren();
        delete sEl._actorIdx;
        delete sEl._isActorRoot;
        delete sEl._slotId;
      } catch {}
      if (releaseMounted) {
        mountedRoots.delete(sEl);
      }
    }
  }

  function nestsWithAnyActorRoot(candidateEl) {
    if (!candidateEl) return false;
    for (const set of actorRoots.values()) {
      for (const existingRoot of set) {
        if (existingRoot === candidateEl || existingRoot.contains(candidateEl) || candidateEl.contains(existingRoot)) {
          return true;
        }
      }
    }
    return false;
  }

