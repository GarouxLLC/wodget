
  function deliverJson(id, val) {
    if (stats.disposed || strictHydrationHold) return false;
    if (isHydrationGateBlocked()) return false;
    const target = resolveEffectTarget(id);
    if (!target || !target.ex || target.faulted) return false;
    const text = typeof val === 'string' ? val : JSON.stringify(val);
    const dw = new BW(text.length + 16);
    dw.u32(target.localId);
    dw.str(text);
    let res;
    try {
      res = callWasm(target.ex, 'actor', 'actor_deliver_response', dw.out());
    } catch (err) {
      if (isPerActor && target.actorIdx !== null) {
        isolateActorFault(target.actorIdx, 'actor_deliver_response', String(err && err.message || err));
        return false;
      }
      throw err;
    }
    const shouldRelease = isPerActor && target.meta && !target.meta.persistent && !target.meta.stream && !liveBrokerCalls.has(id);
    if (res.rc === 0) {
      if (shouldRelease) releaseShellEffect(id);
      applyFrame(res.out, null, false, target.actorIdx);
      return true;
    }
    recordError('actor_deliver_response', `actor_deliver_response rc=${res.rc} for effect ${id}`);
    if (res.out && res.out.length >= 8) {
      if (shouldRelease) releaseShellEffect(id);
      try { applyFrame(res.out, null, false, target.actorIdx); } catch (e) { recordError('apply_frame', String(e && e.message || e)); }
    } else if (res.rc !== ERR_RUNTIME) {
      deliverError(id, 'protocol', `actor_deliver_response failed (rc=${res.rc})`);
    } else if (shouldRelease) {
      releaseShellEffect(id);
    }
    return false;
  }

  function deliverTaggedJson(id, variant, rawJson) {
    if (stats.disposed || strictHydrationHold) return false;
    if (isHydrationGateBlocked()) return false;
    const target = resolveEffectTarget(id);
    if (!target || !target.ex || target.faulted) return false;
    const tagStr = String(variant ?? '');
    const text = typeof rawJson === 'string' ? rawJson : JSON.stringify(rawJson);
    const dw = new BW(tagStr.length + text.length + 24);
    dw.u32(target.localId);
    dw.str(tagStr);
    dw.str(text);
    let res;
    try {
      res = callWasm(target.ex, 'actor', 'actor_deliver_tagged_response', dw.out());
    } catch (err) {
      if (isPerActor && target.actorIdx !== null) {
        isolateActorFault(target.actorIdx, 'actor_deliver_tagged_response', String(err && err.message || err));
        return false;
      }
      throw err;
    }
    const shouldRelease = isPerActor && target.meta && !target.meta.persistent && !target.meta.stream && !liveBrokerCalls.has(id);
    if (res.rc === 0) {
      if (shouldRelease) releaseShellEffect(id);
      applyFrame(res.out, null, false, target.actorIdx);
      return true;
    }
    recordError('actor_deliver_tagged_response', `actor_deliver_tagged_response rc=${res.rc} for effect ${id}`);
    if (res.out && res.out.length >= 8) {
      if (shouldRelease) releaseShellEffect(id);
      try { applyFrame(res.out, null, false, target.actorIdx); } catch (e) { recordError('apply_frame', String(e && e.message || e)); }
    } else if (res.rc !== ERR_RUNTIME) {
      deliverError(id, 'protocol', `actor_deliver_tagged_response failed (rc=${res.rc})`);
    } else if (shouldRelease) {
      releaseShellEffect(id);
    }
    return false;
  }

  function deliverError(id, code, msg) {
    if (stats.disposed || strictHydrationHold) return false;
    if (isHydrationGateBlocked()) return false;
    recordError(code, msg);
    const target = resolveEffectTarget(id);
    if (!target || !target.ex || target.faulted) {
      releaseShellEffect(id);
      return false;
    }
    const w = new BW(64);
    w.u32(target.localId);
    w.str(code);
    w.str(msg);
    let res;
    try {
      res = callWasm(target.ex, 'actor', 'actor_deliver_error', w.out());
    } catch (err) {
      if (isPerActor && target.actorIdx !== null) {
        isolateActorFault(target.actorIdx, 'actor_deliver_error', String(err && err.message || err));
        return false;
      }
      throw err;
    }
    releaseShellEffect(id);
    if (res.rc === 0) {
      applyFrame(res.out, null, false, target.actorIdx);
      return true;
    }
    recordError('actor_deliver_error', `actor_deliver_error rc=${res.rc} for effect ${id}`);
    return false;
  }

