//! Whole startup functions. A shell without network drivers rejects grants
//! before this code runs. It still performs every broker admission with
//! empty transport and replay tables. Both paths register host ops alike.

pub(super) const LOCAL: &str = r#"
  const routes=[];
  function findActorGrant(){return null;}
  function clearGrantMaps(){}
  function registerFetchPlan(){
    const iw=new BW(24);
    iw.u32(1);
    iw.u32(0);
    iw.u32(WORK_LIMIT);
    iw.u32(0);
    iw.u32(0);
    iw.u32(0);
    admitPlan(iw,[]);
  }
  function registerReplayOperations(){
    const row=new BW(4);
    row.u32(0);
    admitReplayOperations(row);
  }
"#;

pub(super) const NETWORK: &str = r#"
  const routes = Array.isArray(config.routes) ? config.routes : [];
  const originToId = new Map();
  const idToOrigin = new Map();
  if (config.origins && typeof config.origins === 'object') {
    for (const [origUrl, origId] of Object.entries(config.origins)) {
      const idNum = Number(origId);
      if (typeof origUrl === 'string' && Number.isInteger(idNum) && idNum >= 2) {
        originToId.set(origUrl, idNum);
        idToOrigin.set(idNum, origUrl);
      }
    }
  }
  const hasExplicitGrants = Array.isArray(config.actor_grants)
    || Array.isArray(config.broker_declared)
    || Array.isArray(config.broker_approved)
    || Number(config.schema_version) >= 2;
  const actorGrantsList = Array.isArray(config.actor_grants) ? config.actor_grants : [];
  const actorGrantMap = new Map();
  for (const ag of actorGrantsList) {
    actorGrantMap.set(`${ag.actor}:${ag.operation}`, ag);
  }
  function findActorGrant(actorId, opName, routeFallback) {
    if (hasExplicitGrants) {
      return actorGrantMap.get(`${actorId}:${opName}`) || null;
    }
    if (!routeFallback) return null;
    return {
      actor: routeFallback.grant.actor,
      operation: opName,
      route_slot: routeFallback.slot,
      declared_slot: routeFallback.slot,
      approved_slot: routeFallback.slot,
      grant: routeFallback.grant,
    };
  }
  function clearGrantMaps(){
    originToId.clear();
    idToOrigin.clear();
    actorGrantMap.clear();
  }
  function registerFetchPlan(){
    const declaredGrants = hasExplicitGrants
      ? (Array.isArray(config.broker_declared) ? config.broker_declared : [])
      : routes.map((r) => r.grant);
    const approvedGrants = hasExplicitGrants
      ? (Array.isArray(config.broker_approved) ? config.broker_approved : [])
      : routes.map((r) => r.grant);
    const iw = new BW(1024);
    iw.u32(1);
    iw.u32(0);
    iw.u32(WORK_LIMIT);
    iw.u32(declaredGrants.length);
    for (const g of declaredGrants) iw.grant(g);
    iw.u32(approvedGrants.length);
    for (const g of approvedGrants) iw.grant(g);
    iw.u32(routes.length);
    for (const r of routes) {
      iw.u32(r.plan.origin);
      iw.u8(r.plan.method);
      iw.u8(r.plan.credentials);
      iw.u32(r.plan.request_bytes);
      iw.u32(r.plan.fields.length);
      for (const f of r.plan.fields) {
        iw.u32(f.name);
        iw.u8(f.channel);
        iw.u32(f.max_bytes);
        if (f.fixed != null) { iw.u8(1); iw.bytes(enc.encode(f.fixed)); }
        else iw.u8(0);
      }
    }
    const planEffects = hasExplicitGrants
      ? actorGrantsList.map((ag) => ({ grant: ag.grant, d: ag.declared_slot, a: ag.approved_slot }))
      : routes.map((r) => ({ grant: r.grant, d: r.slot, a: r.slot }));
    admitPlan(iw,planEffects);
  }
  function registerReplayOperations(){
    const replayOpBindings = [];
    const seenGrantKeys = new Set();
    const pushBinding = (grant, opName) => {
      if (!grant || typeof opName !== 'string' || !opName) return;
      const gk = `${grant.actor}|${grant.capability}|${grant.binding}|${grant.export}|${grant.plan}|${opName}`;
      if (seenGrantKeys.has(gk)) return;
      seenGrantKeys.add(gk);
      replayOpBindings.push({ grant, opName });
    };
    if (hasExplicitGrants) {
      for (const ag of actorGrantsList) {
        if (ag && ag.grant && typeof ag.operation === 'string' && ag.operation) {
          pushBinding(ag.grant, ag.operation);
        }
      }
    } else if (config.op_to_slot && typeof config.op_to_slot === 'object') {
      for (const [opName, slotIdx] of Object.entries(config.op_to_slot)) {
        const r = routes[slotIdx];
        if (r && r.grant) pushBinding(r.grant, opName);
      }
    }
    const row = new BW(16 + replayOpBindings.length * 48);
    row.u32(replayOpBindings.length);
    for (const b of replayOpBindings) {
      row.grant(b.grant);
      row.str(b.opName);
    }
    admitReplayOperations(row);
  }
"#;

pub(super) const COMMON: &str = r#"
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
"#;
