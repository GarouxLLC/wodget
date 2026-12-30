
  async function runPreHydrationContextCheck(domPrefix) {
    if (typeof hostEnv.validateContext !== 'function') return true;
    const htmlDataset = (typeof document !== 'undefined' && document.documentElement && document.documentElement.dataset)
      ? Object.assign(Object.create(null), document.documentElement.dataset)
      : Object.create(null);
    const contextInfo = Object.freeze({
      root: rootEl,
      manifest: config,
      applicationBase,
      assetBase: assetBase.href,
      htmlDataset: Object.freeze(htmlDataset),
    });
    let valid = false;
    let reason = 'pre-hydration context validation rejected stale SSR context';
    try {
      const verdict = await hostEnv.validateContext(contextInfo);
      if (stats.disposed || mountAborted) return false;
      valid = verdict === true;
    } catch (err) {
      valid = false;
      reason = String(err && err.message || err);
    }
    if (valid) return true;
    stats.staleContext = true;
    recordError('stale_context', reason);
    if (confirmReplay) throw new Error('SSR context rejected');
    clearReplayScripts(domPrefix);
    clearSwapTemplates(domPrefix);
    if (rootEl.dataset) rootEl.dataset.wodgetHydrated = 'true';
    if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_STOP_STREAM_SWAP__ === 'function') {
      globalThis.__WODGET_STOP_STREAM_SWAP__(rootEl);
    }
    preHydrateJournal.clearRoot(rootEl);
    if (hostEnv.onStaleContext === 'csr_fallback') {
      rootEl.replaceChildren();
      clearHostSurfaceElements(false);
      layoutSlots.clear();
      stats.hydrationFallback = true;
      mountCsrFresh();
      return false;
    }
    rootEl.replaceChildren();
    clearHostSurfaceElements(true);
    layoutSlots.clear();
    const staleErr = new Error(`STALE_CONTEXT: ${reason}`);
    staleErr.code = 'STALE_CONTEXT';
    throw staleErr;
  }

  if (confirmReplay && !(rootEl.dataset && rootEl.dataset.wodgetSsr === 'true')) {
    throw new Error('SSR document required');
  }
  if (rootEl.dataset.wodgetSsr === 'true') {
    const ssrDomPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
    const contextOk = await runPreHydrationContextCheck(ssrDomPrefix);
    if (contextOk) {
      if (declaredIsolation === 'not_applicable') {
        if (confirmReplay) throw new Error('SSR hydration unavailable');
        mountCsrFresh();
      } else if ((capFlags & 4) !== 0 && typeof actorEx.actor_hydrate === 'function') {
        registerBrokerSwapAdmitter();
        await hydrateSsr();
      } else {
        if (confirmReplay) throw new Error('SSR hydration unavailable');
        registerBrokerSwapAdmitter();
        flushSwaps();
        const savedFocus = preHydrateJournal.captureFocus(rootEl);
        const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
        rootEl.replaceChildren();
        clearHostSurfaceElements(false);
        layoutSlots.clear();
        stats.hydrationFallback = true;
        mountCsrFallback(domPrefix, savedFocus);
      }
    }
  } else {
    mountCsrFresh();
  }
