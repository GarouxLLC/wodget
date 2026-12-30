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

