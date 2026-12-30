
  async function resetActorSlot(slot) {
    if (slot.ex && typeof slot.ex.actor_dispose === 'function') {
      try { slot.ex.actor_dispose(); } catch {}
    }
    if (slot.idx === 0 || actorEx === slot.ex) {
      actorEx = null;
      aMem = null;
    }
    slot.ex = null;
    slot.mem = null;
    if (stats.disposed || mountAborted || !slot.mod) return;
    let freshInst;
    try {
      freshInst = await WebAssembly.instantiate(slot.mod, makeWasiImports(() => slot.mem, null));
    } catch (err) {
      if (isWasmMemoryAllocationError(err)) {
        const liveCount = actorSlots.reduce((n, s) => n + (s && s.ex ? 1 : 0), 0);
        throw makeWasmAllocationError(err, 'actor', actorSlots.length, liveCount);
      }
      throw err;
    }
    const freshEx = freshInst && freshInst.exports ? freshInst.exports : null;
    if (stats.disposed || mountAborted) {
      if (freshEx && typeof freshEx.actor_dispose === 'function') {
        try { freshEx.actor_dispose(); } catch {}
      }
      return;
    }
    slot.ex = freshEx;
    slot.mem = slot.ex ? slot.ex.memory : null;
    slot.faulted = false;
    slot.hydrating = false;
    resetRecoverySequence(slot);
    slot.capFlags = slot.ex && typeof slot.ex.actor_capabilities_flags === 'function'
      ? (slot.ex.actor_capabilities_flags() >>> 0)
      : 1;
    if (slot.idx === 0) {
      actorEx = slot.ex;
      aMem = slot.mem;
    }
  }

