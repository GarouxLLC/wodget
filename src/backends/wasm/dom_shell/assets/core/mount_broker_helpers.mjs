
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

  const hostOpNameToId = new Map();
  const hostOpDeclaredGrants = [];
  const hostOpApprovedGrants = [];
  const hostOpMetaList = [];
  const hostOpGrantSlotMap = new Map();
  if (config.host_ops && typeof config.host_ops === 'object') {
    const sortedOpNames = Object.keys(config.host_ops).sort();
    for (let i = 0; i < sortedOpNames.length; i++) {
      const opName = sortedOpNames[i];
      const opId = i + 1;
      hostOpNameToId.set(opName, opId);
      const spec = config.host_ops[opName];
      const adapter = spec && typeof spec === 'object' ? spec.adapter : '';
      const replayClass = typeof classifyReplayHostAdapter === 'function' ? classifyReplayHostAdapter(adapter) : 0;
      hostOpMetaList.push({ opKind: opId, replayClass, opName });
    }
  }
  if (Array.isArray(config.actor_host_ops)) {
    for (let aIdx = 0; aIdx < config.actor_host_ops.length; aIdx++) {
      const ops = config.actor_host_ops[aIdx];
      if (!Array.isArray(ops)) continue;
      for (const opName of ops) {
        const opId = hostOpNameToId.get(opName);
        if (opId === undefined) continue;
        const key = `${aIdx}:${opName}`;
        if (hostOpGrantSlotMap.has(key)) continue;
        const slot = hostOpDeclaredGrants.length;
        const g = { actorId: aIdx, opKind: opId, targetId: 0 };
        hostOpDeclaredGrants.push(g);
        hostOpApprovedGrants.push(g);
        hostOpGrantSlotMap.set(key, { slot, grant: g });
      }
    }
  }

  function brokerAdmitHostOp(actorIdx, opName) {
    if (!brokerEx || typeof brokerEx.broker_admit_host_op_cached !== 'function') return false;
    if (!Number.isInteger(actorIdx) || actorIdx < 0) return false;
    if (stats.disposed || isActorFaulted(actorIdx)) return false;
    const opId = hostOpNameToId.get(opName);
    if (opId === undefined) return false;
    const rc = brokerEx.broker_admit_host_op_cached(actorIdx >>> 0, opId >>> 0, 0);
    if (rc === 1) {
      stats.brokerAdmittedHostOps += 1;
      return true;
    }
    return false;
  }

  function isEffectLive(efId, ctrl) {
    return !stats.disposed && !strictHydrationHold && !isHydrationGateBlocked() && !brokerDisposed && !(ctrl && ctrl.signal && ctrl.signal.aborted) && liveBrokerCalls.has(efId);
  }

