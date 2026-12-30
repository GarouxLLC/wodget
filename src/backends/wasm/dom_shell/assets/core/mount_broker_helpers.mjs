
  function recordError(code, message) {
    stats.lastErrors.push({ code, message });
    if (stats.lastErrors.length > 32) stats.lastErrors.shift();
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

  function brokerHydrationState() {
    if (!brokerEx || typeof brokerEx.broker_hydration_state !== 'function') return 4;
    return brokerEx.broker_hydration_state() >>> 0;
  }

  function brokerHydrationIsLive() {
    if (!brokerEx || typeof brokerEx.broker_hydration_is_live !== 'function') return false;
    return brokerEx.broker_hydration_is_live() === 1;
  }

  function isHydrationGateBlocked() {
    if (strictHydrationHold || hydrationGateHold) return true;
    if (hydrationGateActive && !brokerHydrationIsLive()) return true;
    return false;
  }

  const SYNTH_ADOPT_ID_MIN = 0x80000000;
  const SYNTH_ADOPT_ID_MAX = 0xffffffff;
  const ERR_DOM_HYDRATION_MISMATCH = -21;
  const adoptSynthIdCounters = new Map();

  function resetAdoptSynthIdCounter(actorIdx) {
    const ns = actorIdx >>> 0;
    if (ns === SHARED_MULTI_ACTOR_SENTINEL) {
      adoptSynthIdCounters.clear();
    } else {
      adoptSynthIdCounters.delete(ns);
    }
  }

  function brokerResetActorDom(actorIdx) {
    resetAdoptSynthIdCounter(actorIdx);
    if (!domSlotsInitialized || !brokerEx || typeof brokerEx.broker_reset_actor_dom !== 'function') return;
    try { brokerEx.broker_reset_actor_dom(actorIdx >>> 0); } catch {}
  }

