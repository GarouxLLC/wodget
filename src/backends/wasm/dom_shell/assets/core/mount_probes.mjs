  function testUnauthorizedFetch(path = '/admin/secret') {
    const entry = hasExplicitGrants ? actorGrantsList[0] : (actorGrantsList[0] || routes[0]);
    if (!entry) return { ...runAmbient(), path };
    const actorId = entry.grant ? entry.grant.actor : ACTOR_ID;
    const opened = brokerOpenCall(actorId, entry);
    if (!opened.ok) { stats.blockedAttacks += 1; return { denied: true, path, observation: 'Denied', brokerUs: opened.us }; }
    const issued = brokerIssue(opened, buildWireReq(path, 'GET', false, new Uint8Array(0), {}));
    brokerCancel(opened);
    const denied = !issued.ok && issued.obs.t === 0;
    if (denied) stats.blockedAttacks += 1;
    return { denied, path, observation: denied ? 'Denied' : 'Other', brokerUs: issued.us };
  }

  function testCrossActorCall(actorId, opName) {
    const target = actorGrantsList.find((g) => g.operation === opName && g.actor !== actorId);
    if (!target) return { denied: true, observation: 'Denied', brokerUs: 0 };
    const opened = brokerOpenCall(actorId, target);
    if (opened.ok) { try { brokerCancel(opened); } catch {} }
    const denied = !opened.ok && opened.obs.t === 0;
    if (denied) stats.blockedAttacks += 1;
    return { denied, observation: denied ? 'Denied' : 'Other', brokerUs: opened.us };
  }

  function testReplayAttack() {
    if (!lastDisp) return runAmbient();
    const w = new BW(256);
    w.owner(lastDisp.adapter);
    w.u8(2);
    w.u32(lastDisp.handle);
    w.u32(lastDisp.inv);
    w.u32(lastDisp.declaredSlot);
    w.u32(lastDisp.approvedSlot);
    w.req(lastDisp.wireReq);
    const r = brokerStep(w);
    const denied = r.obs.t === 0;
    if (denied) stats.blockedAttacks += 1;
    return { denied, observation: denied ? 'Denied' : 'Other', brokerUs: r.us };
  }
