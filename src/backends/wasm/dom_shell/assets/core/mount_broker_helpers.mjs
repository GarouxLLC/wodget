
  function recordError(code, message) {
    stats.errorCount++;
    stats.lastErrors.push({ code, message });
    if (stats.lastErrors.length > 32) stats.lastErrors.shift();
  }

  function dispatchActorEvent(ex, bytes) {
    const result = callWasm(ex, 'actor', 'actor_dispatch_event', bytes);
    stats.eventCount++;
    if (result.rc < 0) {
      const detail = result.rc === ERR_RUNTIME ? ex.actor_last_diagnostic?.() : 0;
      const code = detail === 1 ? 'VALUE_REJECTED' : detail === 2 ? 'MATH_DOMAIN' : 'actor_dispatch_event';
      recordError(code, 'actor_dispatch_event rc=' + result.rc);
    }
    return result;
  }

  function brokerStep(w) {
    if (brokerDisposed) return { obs: { t: 0 }, us: 0 };
    const r = callWasm(brokerEx, 'broker', 'broker_step', w.out());
    if (r.rc < 0) throw new Error(`broker_step rc=${r.rc}`);
    stats.brokerSteps += 1;
    return { obs: new BR(r.out).obs(), us: r.us };
  }

  function ensureActorEntered(actorId) {
    if (actorApiSlots.has(actorId)) return actorApiSlots.get(actorId);
    const ew = new BW(32);
    ew.owner({ k: 1, actor: actorId, inst: 1, gen: 0 });
    ew.u8(0);
    const enter = brokerStep(ew);
    if (enter.obs.t !== 2) throw new Error(`broker Enter failed for actor ${actorId}`);
    actorApiSlots.set(actorId, enter.obs.slot);
    return enter.obs.slot;
  }

  function brokerDispose() {
    if (brokerDisposed) return { obs: { t: 8 }, us: 0 };
    const dw = new BW(16);
    dw.owner({ k: 0 });
    dw.u8(7);
    const res = brokerStep(dw);
    brokerDisposed = true;
    stats.brokerDisposed = true;
    return res;
  }

