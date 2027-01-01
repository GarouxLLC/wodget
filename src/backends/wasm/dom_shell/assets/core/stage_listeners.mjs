  function stageOrAttachComposition(actorIdx, id, el) {
    if (!el) return;
    if (isHydrationGateBlocked()) {
      const ak = (actorIdx !== null && actorIdx !== undefined) ? actorIdx : -1;
      pendingCompositionEls.set(`${ak}:${id}`, { actorIdx, id, el });
      return;
    }
    attachCompositionListeners(el);
  }


  const MAX_PENDING_DEFERRED_NODES = 16384;
  const pendingDeferredDomOps = [];
  // A frame can revise the same connected node several times during replay.
  // Publish only the last value for each field when the gate opens.
  let pendingLiveWrites = new WeakMap();
  const pendingDeferredInserts = new Map();
  const pendingChildrenByParent = new Map();
  const pendingLogicalOrder = new Map();
  const pendingDeferredNodes = new Set();
  let nextDeferredInsertToken = 1;

  function isOwnLiveRegionEl(el) {
    if (!el || el.nodeType !== 1) return false;
    const live = el.getAttribute('aria-live');
    if (live !== null) {
      const mode = String(live).trim().toLowerCase();
      return mode === 'polite' || mode === 'assertive';
    }
    const role = el.getAttribute('role');
    if (role !== null) {
      const r = String(role).trim().toLowerCase();
      return r === 'status' || r === 'alert' || r === 'log';
    }
    return false;
  }

  // Called only for text or a role/aria-live change during hydration.
  function shouldDeferLiveWrite(node) {
    // A keyed move can change ancestry between queued writes. Keep the
    // newer text in the same queue so release cannot restore a stale value.
    return pendingLiveWrites.has(node) ||
      (node.isConnected && (node.nodeType === 1 || isLiveRegionEl(node.parentElement)));
  }

  function isLiveRegionEl(el) {
    if (!el || el.nodeType !== 1) return false;
    for (let node = el; node; node = node.parentElement) {
      // A queued role/live change can turn an ordinary parent into a region.
      if (pendingLiveWrites.has(node) || isOwnLiveRegionEl(node)) return true;
      if (node.getAttribute('aria-live')?.trim().toLowerCase() === 'off') return false;
    }
    return false;
  }

  function subtreeHasLiveRegion(root) {
    if (!root || root.nodeType !== 1) return false;
    if (isOwnLiveRegionEl(root)) return true;
    if (typeof root.querySelectorAll !== 'function') return false;
    const matches = root.querySelectorAll('[aria-live],[role="status"],[role="alert"],[role="log"]');
    for (let i = 0; i < matches.length; i++) {
      if (isOwnLiveRegionEl(matches[i])) return true;
    }
    return false;
  }

  function pendingInsertKey(actorIdx, cid) {
    return `${actorIdx === null ? -1 : actorIdx}:${cid}`;
  }

  function isPendingInsertInto(actorIdx, cid, pid) {
    const rec = pendingDeferredInserts.get(pendingInsertKey(actorIdx, cid));
    return Boolean(rec && rec.pid === pid);
  }

  function removeNodeFromLogicalOrder(pKey, node) {
    const order = pendingLogicalOrder.get(pKey);
    if (!order) return;
    const idx = order.indexOf(node);
    if (idx >= 0) order.splice(idx, 1);
    const pSet = pendingChildrenByParent.get(pKey);
    if (!pSet || pSet.size === 0) {
      pendingLogicalOrder.delete(pKey);
      if (pSet) pendingChildrenByParent.delete(pKey);
    }
  }

  function cancelPendingDeferredInsert(actorIdx, cid) {
    if (pendingDeferredInserts.size === 0) return;
    const cKey = pendingInsertKey(actorIdx, cid);
    const rec = pendingDeferredInserts.get(cKey);
    if (!rec) return;
    pendingDeferredInserts.delete(cKey);
    pendingDeferredNodes.delete(rec.node);
    const pSet = pendingChildrenByParent.get(rec.pKey);
    if (pSet) {
      pSet.delete(cKey);
      if (pSet.size === 0) pendingChildrenByParent.delete(rec.pKey);
    }
    removeNodeFromLogicalOrder(rec.pKey, rec.node);
  }

  function clearAllPendingDeferredState() {
    pendingLiveWrites = new WeakMap();
    pendingDeferredDomOps.length = 0;
    pendingDeferredInserts.clear();
    pendingChildrenByParent.clear();
    pendingLogicalOrder.clear();
    pendingDeferredNodes.clear();
  }

  function clearPendingDeferredForActor(actorIdx) {
    for (let i = pendingDeferredDomOps.length - 1; i >= 0; i--) {
      const entry = pendingDeferredDomOps[i];
      if (entry && entry.actorIdx === actorIdx) {
        if (entry.node) pendingLiveWrites.delete(entry.node);
        pendingDeferredDomOps.splice(i, 1);
      }
    }
    if (pendingDeferredInserts.size === 0 && pendingLogicalOrder.size === 0) return;
    const prefix = `${actorIdx === null ? -1 : actorIdx}:`;
    for (const [k, rec] of Array.from(pendingDeferredInserts.entries())) {
      if (rec.actorIdx === actorIdx) {
        pendingDeferredInserts.delete(k);
        pendingDeferredNodes.delete(rec.node);
      }
    }
    for (const pKey of Array.from(pendingChildrenByParent.keys())) {
      if (pKey.startsWith(prefix)) pendingChildrenByParent.delete(pKey);
    }
    for (const pKey of Array.from(pendingLogicalOrder.keys())) {
      if (pKey.startsWith(prefix)) pendingLogicalOrder.delete(pKey);
    }
  }

  function queueDeferredDomOp(actorIdx, runFn, node, field) {
    if (stats.disposed) return false;
    const fields = node && pendingLiveWrites.get(node);
    const existing = fields?.get(field);
    if (existing && existing.actorIdx === actorIdx) {
      existing.run = runFn;
      return true;
    }
    if (pendingDeferredDomOps.length >= MAX_PENDING_DEFERRED_NODES) {
      recordError('budget', `PENDING_DEFERRED_DOM_OPS_OVERFLOW: exceeded ${MAX_PENDING_DEFERRED_NODES} entries`);
      return false;
    }
    if (strictHydrationHold && pendingStrictEvents.length + pendingDeferredDomOps.length >= MAX_PENDING_STRICT_EVENTS) {
      if (!pendingStrictOverflowReason) {
        pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_EVENTS} entries`;
        recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
      }
      return false;
    }
    const entry = { actorIdx, run: runFn, node };
    if (node) {
      const writes = fields || new Map();
      writes.set(field, entry);
      pendingLiveWrites.set(node, writes);
    }
    pendingDeferredDomOps.push(entry);
    return true;
  }

  function flushPendingDeferredDomOps() {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked() || pendingDeferredDomOps.length === 0) return;
    const list = pendingDeferredDomOps.splice(0, pendingDeferredDomOps.length);
    pendingLiveWrites = new WeakMap();
    for (const entry of list) {
      if (stats.disposed) break;
      if (entry.actorIdx !== null && entry.actorIdx >= 0 && isActorFaulted(entry.actorIdx)) continue;
      try { entry.run(); } catch {}
    }
    if (pendingDeferredInserts.size === 0) {
      pendingChildrenByParent.clear();
      pendingLogicalOrder.clear();
      pendingDeferredNodes.clear();
    }
  }

  // Only the immediate interpreter maintains JS parent/child indexes.
  // WHST supplies the release list and owns logical frame admission.
  function deferLiveInsert(expectedActorIdx, nodes, pid, cid, p, c, beforeNode, updateIndex) {
    const pKey = pendingInsertKey(expectedActorIdx, pid);
    const cKey = pendingInsertKey(expectedActorIdx, cid);
    const prevRec = pendingDeferredInserts.get(cKey);
    const wasDetached = prevRec ? prevRec.wasDetached : (c.parentNode === null);
    let order = pendingLogicalOrder.get(pKey);
    if (!order) {
      const curPhys = Array.from(p.childNodes);
      if (curPhys.length + 1 > MAX_PENDING_DEFERRED_NODES) {
        recordError('budget', `PENDING_DEFERRED_INSERT_LIMIT: parent exceeds ${MAX_PENDING_DEFERRED_NODES} children`);
        return false;
      }
      order = curPhys;
    } else if (!order.includes(c) && order.length + 1 > MAX_PENDING_DEFERRED_NODES) {
      recordError('budget', `PENDING_DEFERRED_INSERT_LIMIT: parent exceeds ${MAX_PENDING_DEFERRED_NODES} children`);
      return false;
    }
    if (beforeNode && !order.includes(beforeNode)) {
      recordError('denied', 'InsertChild deferred anchor missing from logical parent order');
      return false;
    }
    const token = nextDeferredInsertToken++;
    const commitDeferredInsert = () => {
      const rec = pendingDeferredInserts.get(cKey);
      if (!rec || rec.token !== token) return;
      pendingDeferredInserts.delete(cKey);
      pendingDeferredNodes.delete(c);
      const pSet = pendingChildrenByParent.get(pKey);
      if (pSet) {
        pSet.delete(cKey);
        if (pSet.size === 0) pendingChildrenByParent.delete(pKey);
      }
      const liveOrder = pendingLogicalOrder.get(pKey);
      if (stats.disposed || nodes.get(pid) !== p || nodes.get(cid) !== c) {
        if (liveOrder) removeNodeFromLogicalOrder(pKey, c);
        return;
      }
      if (c._isActorRoot || !canInsertIntoParent(p, expectedActorIdx)) {
        if (liveOrder) removeNodeFromLogicalOrder(pKey, c);
        return;
      }
      const curPActor = nodeActorIdx(p);
      const curCActor = nodeActorIdx(c);
      if (expectedActorIdx !== null && (curPActor !== expectedActorIdx || curCActor !== expectedActorIdx)) {
        if (liveOrder) removeNodeFromLogicalOrder(pKey, c);
        return;
      }
      if (curPActor >= 0) {
        if ((curCActor >= 0 && curCActor !== curPActor) || subtreeHasForeignActor(c, curPActor)) {
          if (liveOrder) removeNodeFromLogicalOrder(pKey, c);
          return;
        }
      } else if (curCActor >= 0 || subtreeHasAnyActor(c)) {
        if (liveOrder) removeNodeFromLogicalOrder(pKey, c);
        return;
      }
      let resolvedBefore = null;
      if (liveOrder) {
        const pos = liveOrder.indexOf(c);
        if (pos >= 0) {
          for (let j = pos + 1; j < liveOrder.length; j++) {
            const cand = liveOrder[j];
            if (cand && cand.parentNode === p && !pendingDeferredNodes.has(cand)) {
              const candActor = nodeActorIdx(cand);
              const candOk = (expectedActorIdx === null || candActor === expectedActorIdx)
                && (curPActor >= 0 ? candActor === curPActor : candActor < 0);
              if (candOk) {
                resolvedBefore = cand;
                break;
              }
            }
          }
        }
      }
      if (updateIndex) updateIndex(true);
      moveRenderedChild(p, c, resolvedBefore);
      if (curPActor >= 0) {
        stampSubtreeActor(c, curPActor);
      }
      clearPureAncestors(p);
      delete c._pureActor;
      if (p.tagName === 'SELECT' && p._pv !== undefined) syncSelectValue(p, p._pv);
      if (!pendingChildrenByParent.has(pKey)) {
        pendingLogicalOrder.delete(pKey);
      }
    };
    if (queueDeferredDomOp(expectedActorIdx, commitDeferredInsert)) {
      if (prevRec) {
        const oldPSet = pendingChildrenByParent.get(prevRec.pKey);
        if (oldPSet) {
          oldPSet.delete(cKey);
          if (oldPSet.size === 0) pendingChildrenByParent.delete(prevRec.pKey);
        }
        if (prevRec.pKey !== pKey) {
          removeNodeFromLogicalOrder(prevRec.pKey, c);
        }
      }
      pendingLogicalOrder.set(pKey, order);
      const oldIdx = order.indexOf(c);
      if (oldIdx >= 0) order.splice(oldIdx, 1);
      if (beforeNode) {
        const bIdx = order.indexOf(beforeNode);
        order.splice(bIdx >= 0 ? bIdx : order.length, 0, c);
      } else {
        order.push(c);
      }
      let pSet = pendingChildrenByParent.get(pKey);
      if (!pSet) {
        pSet = new Set();
        pendingChildrenByParent.set(pKey, pSet);
      }
      pSet.add(cKey);
      pendingDeferredNodes.add(c);
      pendingDeferredInserts.set(cKey, {
        actorIdx: expectedActorIdx,
        pid,
        pKey,
        cid,
        cKey,
        node: c,
        parent: p,
        wasDetached,
        token,
      });
      return true;
    }
    return false;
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

