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

  function resolveAssetUrl(symbol) {
    if (typeof symbol !== 'string' || !symbol) return null;
    const entry = config.assets && Object.prototype.hasOwnProperty.call(config.assets, symbol)
      ? config.assets[symbol]
      : null;
    if (!entry || !entry.path || hasUnsafeBasePath(entry.path)) return null;
    try {
      const resolved = new URL(entry.path, assetBase);
      if (resolved.protocol !== 'http:' && resolved.protocol !== 'https:') return null;
      if (resolved.username || resolved.password) return null;
      if (allowedImageOrigins && !allowedImageOrigins.has(resolved.origin)) return null;
      return resolved.href;
    } catch {
      return null;
    }
  }

  function applyInlineStyle(el, cssText) {
    const prev = el._styleProps || new Set();
    const next = new Set();
    for (const decl of String(cssText || '').split(';')) {
      const idx = decl.indexOf(':');
      if (idx <= 0) continue;
      const prop = decl.slice(0, idx).trim();
      const val = decl.slice(idx + 1).trim();
      if (!prop) continue;
      el.style.setProperty(prop, val);
      next.add(prop);
    }
    for (const oldProp of prev) {
      if (!next.has(oldProp)) el.style.removeProperty(oldProp);
    }
    el._styleProps = next;
  }

  function clearInlineStyle(el) {
    if (el._styleProps) {
      for (const oldProp of el._styleProps) el.style.removeProperty(oldProp);
      el._styleProps.clear();
    }
  }

  function syncImgSrc(el, raw) {
    const url = resolveAssetUrl(raw);
    if (!url) {
      if (el._imgApplied !== null && el._imgApplied !== undefined) {
        el._imgRev = (el._imgRev || 0) + 1;
        el._imgApplied = null;
        el.removeAttribute('src');
      }
      return;
    }
    if (el._imgApplied === raw) return;
    const rev = (el._imgRev = (el._imgRev || 0) + 1);
    el._imgApplied = raw;
    if (el.getAttribute('src') !== url && el.src !== url) {
      el.src = url;
    }
    const notify = (loaded) => {
      if (stats.disposed || el._imgRev !== rev || !el.isConnected) return;
      if (isHydrationGateBlocked()) {
        deferredImgNotifies.push({ actorIdx: nodeActorIdx(el), run: () => notify(loaded) });
        return;
      }
      const evName = loaded ? 'load' : 'error';
      const ownerActor = nodeActorIdx(el);
      const rec = actorListenersMap(ownerActor).get(`${el._wid}:${evName}`);
      if (rec && rec.lid) dispatchJsonEventForActor(ownerActor, rec.lid, { loaded });
    };
    if (typeof el.decode === 'function') {
      el.decode().then(() => notify(true), () => notify(false));
    } else if (el.complete) {
      Promise.resolve().then(() => notify(el.naturalWidth > 0));
    } else {
      el.addEventListener('load', () => notify(true), { once: true, signal: shellDomAbort.signal });
      el.addEventListener('error', () => notify(false), { once: true, signal: shellDomAbort.signal });
    }
  }

