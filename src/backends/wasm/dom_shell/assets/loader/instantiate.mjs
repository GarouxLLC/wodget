  snapHostBrokerWasm = undefined;
  snapHostActorWasm = undefined;
  if (hostEnv.disableAmbientFetch) {
    globalThis.fetch = ambientFetchDisabled;
  }

  let capFlags = 1;
  async function instantiateModules() {
    const requestedActorCount = actorSlots.length;
    let instantiatedActors = 0;
    const disposePartialPerActor = () => {
      mountAborted = true;
      try {
        if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ === 'function') {
          globalThis.__WODGET_REGISTER_SWAP_ADMITTER__(rootEl, null);
        }
      } catch {}
      for (let i = 0; i < actorSlots.length; i++) {
        const slot = actorSlots[i];
        if (!slot) continue;
        const ex = slot.ex;
        slot.ex = null;
        slot.mem = null;
        slot.mod = null;
        slot.wirBytes = null;
        slot.nodes.clear();
        clearFrameState(slot);
        slot.listeners.clear();
        slot.nodeListeners.clear();
        slot.hostViews.clear();
        if (ex && typeof ex.actor_dispose === 'function') {
          try { ex.actor_dispose(); } catch {}
        }
      }
      actorSlots.length = 0;
      actorEx = null;
      aMem = null;
      const bEx = brokerEx;
      brokerEx = null;
      bMem = null;
      if (bEx && typeof bEx.broker_step === 'function') {
        try {
          const dw = new BW(16);
          dw.owner({ k: 0 });
          dw.u8(7);
          callWasm(bEx, 'broker', 'broker_step', dw.out());
        } catch {}
      }
      actorLoaded = null;
      brokerLoaded = null;
      wirBytes = null;
    };
    disposeOnMountError = disposePartialPerActor;
    const abortAndClassify = (err, role) => {
      mountAborted = true;
      return isWasmMemoryAllocationError(err)
        ? makeWasmAllocationError(err, role, requestedActorCount, instantiatedActors)
        : err;
    };
    const instBroker = async () => {
      if (mountAborted || brokerEx) return null;
      let inst;
      try {
        inst = await WebAssembly.instantiate(brokerLoaded.mod, makeWasiImports(() => bMem, null));
      } catch (err) {
        throw abortAndClassify(err, 'broker');
      }
      const ex = inst && inst.exports ? inst.exports : null;
      if (mountAborted) {
        if (ex && typeof ex.broker_step === 'function') {
          try {
            const dw = new BW(16);
            dw.owner({ k: 0 });
            dw.u8(7);
            callWasm(ex, 'broker', 'broker_step', dw.out());
          } catch {}
        }
        return null;
      }
      brokerEx = ex;
      bMem = ex ? ex.memory : null;
      return null;
    };
    const instConcurrency = (
      Number.isInteger(hostEnv.instantiateConcurrency)
      && hostEnv.instantiateConcurrency >= 1
      && hostEnv.instantiateConcurrency <= 64
    ) ? hostEnv.instantiateConcurrency : 8;
    const instSlot = async (slot) => {
      if (mountAborted) return null;
      let inst;
      try {
        inst = await WebAssembly.instantiate(slot.mod, makeWasiImports(() => slot.mem, null));
      } catch (err) {
        throw abortAndClassify(err, 'actor');
      }
      const ex = inst && inst.exports ? inst.exports : null;
      if (mountAborted) {
        if (ex && typeof ex.actor_dispose === 'function') {
          try { ex.actor_dispose(); } catch {}
        }
        return null;
      }
      instantiatedActors += 1;
      slot.ex = ex;
      slot.mem = ex ? ex.memory : null;
      return null;
    };
    let settled = await Promise.allSettled([
      runBoundedWork(actorSlots, instConcurrency, instSlot),
      instBroker(),
    ]);
    let firstReject = null;
    for (const s of settled) {
      if (s.status === 'rejected') {
        if (isWasmMemoryAllocationError(s.reason)) {
          firstReject = s.reason;
          break;
        }
        if (firstReject === null) firstReject = s.reason;
      }
    }
    settled = null;
    if (firstReject !== null) throw firstReject;
  }
