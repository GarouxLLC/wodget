
  function brokerOpenCall(actorId, routeOrEntry) {
    const resolvedActorId = Number(actorId) || ACTOR_ID;
    const isGrantEntry = routeOrEntry && typeof routeOrEntry.declared_slot === 'number';
    const grant = routeOrEntry ? routeOrEntry.grant : null;
    if (!grant) return { ok: false, obs: { t: 0 }, us: 0 };
    const declaredSlot = isGrantEntry ? routeOrEntry.declared_slot : routeOrEntry.slot;
    const approvedSlot = isGrantEntry ? routeOrEntry.approved_slot : routeOrEntry.slot;
    const routeSlot = isGrantEntry ? routeOrEntry.route_slot : routeOrEntry.slot;
    const apiSlot = ensureActorEntered(resolvedActorId);
    const cw = new BW(64);
    cw.owner({ k: 1, actor: resolvedActorId, inst: 1, gen: 0 });
    cw.u8(1);
    cw.u32(apiSlot);
    cw.grant(grant);
    cw.u32(declaredSlot);
    cw.u32(approvedSlot);
    cw.atoms([{ tag: 0 }]);
    const opened = brokerStep(cw);
    if (opened.obs.t !== 3) return { ok: false, obs: opened.obs, us: opened.us };
    const call = opened.obs.call;
    const handle = opened.obs.slot;
    const adapter = { k: 2, grant: call.grant, inst: call.inst, gen: call.gen, inv: call.inv };
    return { ok: true, call, handle, adapter, slot: routeSlot, declaredSlot, approvedSlot, us: opened.us };
  }

  function brokerIssue(opened, wireReq) {
    const iw = new BW(256);
    iw.owner(opened.adapter);
    iw.u8(2);
    iw.u32(opened.handle);
    iw.u32(opened.call.inv);
    iw.u32(opened.declaredSlot);
    iw.u32(opened.approvedSlot);
    iw.req(wireReq);
    const issued = brokerStep(iw);
    if (issued.obs.t !== 4) {
      return { ok: false, obs: issued.obs, us: issued.us };
    }
    return { ok: true, obs: issued.obs, us: issued.us, wireReq };
  }

  function brokerDeliver(opened, atoms = [{ tag: 0 }]) {
    const dw = new BW(48 + atoms.length * 2);
    dw.owner(opened.adapter);
    dw.u8(4);
    dw.u32(opened.call.inv);
    dw.atoms(atoms);
    return brokerStep(dw);
  }

  function brokerReturn(opened, atoms = [{ tag: 0 }]) {
    const rw = new BW(48 + atoms.length * 2);
    rw.owner(opened.adapter);
    rw.u8(3);
    rw.u32(opened.call.inv);
    rw.atoms(atoms);
    return brokerStep(rw);
  }

  function brokerCancel(opened) {
    if (brokerDisposed || !opened || !opened.call) return { obs: { t: 0 }, us: 0 };
    const kw = new BW(32);
    kw.owner({ k: 0 });
    kw.u8(6);
    kw.u32(opened.call.inv);
    return brokerStep(kw);
  }

  function cancelBrokerEffect(effectId) {
    const entry = liveBrokerCalls.get(effectId);
    if (!entry) return false;
    liveBrokerCalls.delete(effectId);
    if (entry.cancelled) return false;
    entry.cancelled = true;
    if (!brokerDisposed) {
      try {
        const res = brokerCancel(entry.opened);
        if (res && res.obs && res.obs.t === 7) stats.brokerCancelledCount += 1;
      } catch {}
    }
    return true;
  }

  function callBrokerTransport(fn, payload) {
    if (!brokerEx || typeof brokerEx.broker_transport_input_ptr !== 'function' || typeof brokerEx[fn] !== 'function') {
      shellFailure('BROKER_MISSING', `${fn} export unavailable`);
    }
    const len = payload ? payload.length : 0;
    if (len > 0) {
      const p = brokerEx.broker_transport_input_ptr(len) >>> 0;
      if (p === 0) {
        const err = new Error(`CAP_INPUT_BUDGET_EXCEEDED: broker_transport_input_ptr(${len}) failed`);
        err.code = 'budget';
        throw err;
      }
      new Uint8Array(brokerEx.memory.buffer, p, len).set(payload);
    } else {
      brokerEx.broker_transport_input_ptr(0);
    }
    const rc = brokerEx[fn](len >>> 0);
    const op = brokerEx.broker_output_ptr() >>> 0;
    const ol = brokerEx.broker_output_len() >>> 0;
    const out = new Uint8Array(ol);
    if (ol) out.set(new Uint8Array(brokerEx.memory.buffer, op, ol));
    return { rc, out };
  }

