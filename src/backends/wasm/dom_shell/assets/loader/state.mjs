  let wirBytes = null;
  let actorLoaded = null;
  let brokerLoaded = null;
  let aMem = null;
  let bMem = null;
  let actorEx = null;
  let brokerEx = null;
  let totalActorWasmBytes = 0;
  let totalWirBytes = 0;
  const actorSlots = [];
  const startEarlyBroker = (bLoadPromise, actorCountHint) => bLoadPromise.then(async (bRes) => {
    if (!confirmReplay && !mountAborted && rootEl && rootEl.dataset && rootEl.dataset.wodgetSsr === 'true') {
      const inst = await WebAssembly.instantiate(bRes.mod, makeWasiImports(() => bMem, null));
      const ex = inst && inst.exports ? inst.exports : null;
      if (!mountAborted && ex) {
        brokerEx = ex;
        bMem = ex.memory || null;
        try {
          if (typeof registerEarlyBrokerSwapAdmitter === 'function') {
            registerEarlyBrokerSwapAdmitter(rootEl, brokerEx, config, declaredIsolation, actorCountHint);
          }
        } catch {}
      }
    }
    return bRes;
  });

