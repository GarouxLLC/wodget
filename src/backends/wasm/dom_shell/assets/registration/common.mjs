
  function admitPlan(iw,planEffects){
    if (callWasm(brokerEx, 'broker', 'broker_init', iw.out()).rc !== 0) {
      throw new Error('broker_init failed');
    }
    const pw = new BW(planEffects.length ? 256 : 8);
    pw.u32(planEffects.length + 16);
    pw.u32(planEffects.length);
    for (const pe of planEffects) {
      pw.u8(1);
      pw.grant(pe.grant);
      pw.u32(pe.d);
      pw.u32(pe.a);
    }
    if (callWasm(brokerEx, 'broker', 'broker_check_plan', pw.out()).rc !== 0) {
      throw new Error('broker_check_plan rejected');
    }
  }
  function admitReplayOperations(row){
    if (callWasm(brokerEx, 'broker', 'broker_init_replay_ops', row.out()).rc !== 1) {
      shellFailure('REPLAY_OPS_INIT_FAILED', 'broker_init_replay_ops rejected');
    }
  }
  function registerHostOperations(){
    const actorCount = Math.max(1, Number(config.actor_count) || 1);
    for (let aid = 1; aid <= actorCount; aid++) {
      ensureActorEntered(aid);
    }
    const hgw = new BW(32 + (hostOpDeclaredGrants.length + hostOpApprovedGrants.length) * 12 + hostOpMetaList.length * 32);
    hgw.u32(actorCount);
    hgw.u32(hostOpDeclaredGrants.length);
    for (const g of hostOpDeclaredGrants) {
      hgw.u32(g.actorId); hgw.u32(g.opKind); hgw.u32(g.targetId);
    }
    hgw.u32(hostOpApprovedGrants.length);
    for (const g of hostOpApprovedGrants) {
      hgw.u32(g.actorId); hgw.u32(g.opKind); hgw.u32(g.targetId);
    }
    hgw.u32(hostOpMetaList.length);
    for (const m of hostOpMetaList) {
      hgw.u32(m.opKind);
      hgw.u8(m.replayClass);
      hgw.str(m.opName);
    }
    if (callWasm(brokerEx, 'broker', 'broker_init_host_grants', hgw.out()).rc !== 1) {
      shellFailure('HOST_GRANTS_INIT_FAILED', 'broker_init_host_grants rejected');
    }
  }
  registerFetchPlan();
  registerHostOperations();
  registerReplayOperations();
