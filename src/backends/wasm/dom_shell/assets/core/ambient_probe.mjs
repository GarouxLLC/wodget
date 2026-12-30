
  function runAmbient() {
    const w = new BW(32);
    w.owner({ k: 1, actor: ACTOR_ID, inst: 1, gen: 0 });
    w.u8(9);
    const r = brokerStep(w);
    const denied = r.obs.t === 0;
    if (denied) stats.blockedAttacks += 1;
    return { denied, observation: denied ? 'Denied' : 'Other', brokerUs: r.us };
  }

