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

