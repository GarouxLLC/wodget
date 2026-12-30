  disposeOnMountError = () => {
    preserveDomOnUnmount = Boolean(confirmReplay);
    unmount();
  };

  function attachCompositionListeners(el) {
    if (!el || el._compBound) return;
    el._compBound = true;
    const onStart = () => { if (!isHydrationGateBlocked()) el._comp = true; };
    const onEnd = () => { if (!isHydrationGateBlocked()) el._comp = false; };
    el._compStartFn = onStart;
    el._compEndFn = onEnd;
    el.addEventListener('compositionstart', onStart, { signal: shellDomAbort.signal });
    el.addEventListener('compositionend', onEnd, { signal: shellDomAbort.signal });
  }

  function detachCompositionListeners(el) {
    if (!el || !el._compBound) return;
    try {
      if (el._compStartFn) el.removeEventListener('compositionstart', el._compStartFn);
      if (el._compEndFn) el.removeEventListener('compositionend', el._compEndFn);
    } catch {}
    delete el._compStartFn;
    delete el._compEndFn;
    delete el._compBound;
    delete el._comp;
  }

