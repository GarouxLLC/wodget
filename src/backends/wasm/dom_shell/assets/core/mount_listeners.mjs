  function discardAllPendingListeners() {
    pendingListeners.clear();
    pendingCompositionEls.clear();
    pendingAuxBindings.clear();
  }

  function removeDomListenerEntry(el, ev, rec) {
    if (!el || !rec || rec.synthetic) return;
    try {
      if (rec.actFn) el.removeEventListener('click', rec.actFn);
      else if (ev === 'focuswithin') {
        if (rec.inFn) el.removeEventListener('focusin', rec.inFn);
        if (rec.outFn) el.removeEventListener('focusout', rec.outFn);
      } else if (typeof rec === 'function') {
        el.removeEventListener(ev, rec);
      }
    } catch {}
  }

  function recordNodeListenerKey(nodeListenerMap, id, key) {
    let set = nodeListenerMap.get(id);
    if (!set) {
      set = new Set();
      nodeListenerMap.set(id, set);
    }
    set.add(key);
  }

  function installDomListener(ownerActor, id, ev, lid, flags, el) {
    if (!el || !lid) return;
    const activeListeners = actorListenersMap(ownerActor);
    const activeNodeListeners = actorNodeListenersMap(ownerActor);
    const key = `${id}:${ev}`;
    if (activeListeners.has(key)) {
      removeDomListenerEntry(el, ev, activeListeners.get(key));
      activeListeners.delete(key);
      const prevSet = activeNodeListeners.get(id);
      if (prevSet) {
        prevSet.delete(key);
        if (prevSet.size === 0) activeNodeListeners.delete(id);
      }
    }
    if ((el.tagName === 'IMG' && (ev === 'load' || ev === 'error')) || ev === 'invalid' || ev === 'valuerejected') {
      activeListeners.set(key, { lid, synthetic: true });
      recordNodeListenerKey(activeNodeListeners, id, key);
    } else if (ev === 'activation' || (flags & 32)) {
      const actFn = (e) => {
        if (e.defaultPrevented || el.disabled || stats.disposed || isActorFaulted(ownerActor)) return;
        if (isHydrationGateBlocked()) return;
        if (deferObservation(ownerActor, key, null, null)) return;
        const slotEx = getActorExports(ownerActor);
        if (!slotEx) return;
        const bytes = domNone(lid, modifierBits(e));
        const prevEvent = activeNativeEvent;
        activeNativeEvent = e;
        try {
          const res = dispatchActorEvent(slotEx, bytes);
          if (res.rc >= 0) applyFrame(res.out, e, false, ownerActor);
        } catch (err) {
          if (isPerActor && ownerActor !== null) {
            isolateActorFault(ownerActor, 'actor_dispatch_event', String(err && err.message || err));
          } else {
            throw err;
          }
        } finally {
          activeNativeEvent = prevEvent;
        }
      };
      el.addEventListener('click', actFn, { signal: shellDomAbort.signal });
      activeListeners.set(key, { lid, actFn });
      recordNodeListenerKey(activeNodeListeners, id, key);
    } else if (ev === 'focuswithin') {
      const inFn = (e) => {
        if (stats.disposed || isActorFaulted(ownerActor)) return;
        if (isHydrationGateBlocked()) return;
        if (!el._fw) {
          el._fw = true;
          if (!deferObservation(ownerActor,key,lid,true)) dispatchJsonEventForActor(ownerActor, lid, { within: true });
        }
      };
      const outFn = (e) => {
        if (stats.disposed || isActorFaulted(ownerActor)) return;
        if (isHydrationGateBlocked()) return;
        if (el._fw && (!e.relatedTarget || !el.contains(e.relatedTarget))) {
          el._fw = false;
          if (!deferObservation(ownerActor,key,lid,false)) dispatchJsonEventForActor(ownerActor, lid, { within: false });
        }
      };
      el.addEventListener('focusin', inFn, { signal: shellDomAbort.signal });
      el.addEventListener('focusout', outFn, { signal: shellDomAbort.signal });
      activeListeners.set(key, { inFn, outFn });
      recordNodeListenerKey(activeNodeListeners, id, key);
    } else {
      const fn = (e) => {
        if (stats.disposed || isActorFaulted(ownerActor)) return;
        if (isHydrationGateBlocked()) return;
        if ((flags & 1) || (flags & 8)) { e.preventDefault(); stats.syncPreventCount += 1; }
        if (flags & 2) e.stopPropagation();
        if (ev === 'input' && el._comp) return;
        if (deferObservation(ownerActor,key,lid,null,e,ev,flags)) return;
        const slotEx = getActorExports(ownerActor);
        if (!slotEx) return;
        if (ev === 'submit' && el.tagName === 'FORM' && config.profile === 'web-uix-1') {
          const summary = nativeFormValidation(el);
          if (summary.issues.length > 0) {
            if (summary.first && summary.first.focus) summary.first.focus();
            const invRec = activeListeners.get(`${id}:invalid`);
            if (invRec && invRec.lid) dispatchJsonEventForActor(ownerActor, invRec.lid, { issues: summary.issues });
            return;
          }
        }
        if ((ev === 'input' || ev === 'change') && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA') && config.profile === 'web-uix-1') {
          if (!checkControlValidity(el)) {
            el._invalidDraft = true;
            const vrRec = activeListeners.get(`${id}:valuerejected`);
            if (vrRec && vrRec.lid) dispatchJsonEventForActor(ownerActor, vrRec.lid, { issues: [{ index: 0, code: 'value_rejected' }] });
            return;
          }
          // A separate change handler cannot clear a rejected bound input.
          if (el._invalidDraft !== 'binding') el._invalidDraft = false;
        }
        const prevEvent = activeNativeEvent;
        if (ev === 'click') activeNativeEvent = e;
        try {
          const res = dispatchActorEvent(slotEx, encodeDomEvent(lid, ev, flags, e));
          if (flags & 4) el._invalidDraft = res.rc < 0 || (res.rc & 4) ? 'binding' : false;
          if (res.rc >= 0) {
            if ((res.rc & 1) && !e.defaultPrevented) { e.preventDefault(); stats.syncPreventCount += 1; }
            if (res.rc & 2) e.stopPropagation();
          }
          if (res.rc >= 0) applyFrame(res.out, ev === 'click' ? e : null, false, ownerActor);
        } catch (err) {
          if (isPerActor && ownerActor !== null) {
            isolateActorFault(ownerActor, 'actor_dispatch_event', String(err && err.message || err));
          } else {
            throw err;
          }
        } finally {
          activeNativeEvent = prevEvent;
        }
      };
      el.addEventListener(ev, fn, { signal: shellDomAbort.signal });
      activeListeners.set(key, fn);
      recordNodeListenerKey(activeNodeListeners, id, key);
    }
  }

  function discardStrictHydrationHold() {
    strictHydrationHold = false;
    hydrationGateHold = false;
    discardAllPendingListeners();
    deferredHostViewSyncs.length = 0;
    deferredImgNotifies.length = 0;
    pendingDomActivations.length = 0;
    clearAllPendingDeferredState();
    pendingStrictEvents.length = 0;
    pendingStrictBytes = 0;
    pendingStrictOverflowReason = null;
    pendingStrictHistoryNotify = false;
    if (rootEl) {
      try { delete rootEl._wodgetStrictBound; } catch {}
    }
  }

  function removeAllDomListeners(nodeMap, listenerMap) {
    for (const [key, rec] of listenerMap.entries()) {
      const sep = key.indexOf(':');
      if (sep <= 0) continue;
      const id = Number(key.slice(0, sep));
      const ev = key.slice(sep + 1);
      const el = nodeMap.get(id);
      if (!el || !rec || rec.synthetic) continue;
      try {
        if (rec.actFn) el.removeEventListener('click', rec.actFn);
        else if (ev === 'focuswithin') {
          if (rec.inFn) el.removeEventListener('focusin', rec.inFn);
          if (rec.outFn) el.removeEventListener('focusout', rec.outFn);
        } else if (typeof rec === 'function') {
          el.removeEventListener(ev, rec);
        }
      } catch {}
    }
  }

  function clearNodeShellProps(nodeMap) {
    for (const n of nodeMap.values()) {
      if (!n || typeof n !== 'object') continue;
      try {
        detachCompositionListeners(n);
        if (n._routeClickFn) n.removeEventListener('click', n._routeClickFn);
        if (n._externalClickFn) n.removeEventListener('click', n._externalClickFn);
        delete n._wid;
        delete n._actorIdx;
        delete n._isActorRoot;
        delete n._slotId;
        delete n._fw;
        delete n._comp;
        delete n._dragBound;
        delete n._routeClickBound;
        delete n._routeClickFn;
        delete n._externalClickBound;
        delete n._externalClickFn;
        delete n._pureActor;
      } catch {}
    }
  }

