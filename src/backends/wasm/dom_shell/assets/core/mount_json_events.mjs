
  function dispatchJsonEventForActor(actorIdx, lid, obj, preSerialized = false) {
    if (!lid || stats.disposed) return;
    if (strictHydrationHold || isHydrationGateBlocked()) return;
    const ex = getActorExports(actorIdx);
    if (!ex) return;
    const bytes = domJson(lid, preSerialized ? String(obj) : JSON.stringify(obj));
    try {
      const r = callWasm(ex, 'actor', 'actor_dispatch_event', bytes);
      stats.eventCount += 1;
      if (r.rc >= 0) applyFrame(r.out, null, false, isPerActor ? actorIdx : null);
    } catch (err) {
      if (isPerActor && actorIdx !== null && actorIdx !== undefined) {
        isolateActorFault(actorIdx, 'actor_dispatch_event', String(err && err.message || err));
      } else {
        throw err;
      }
    }
  }

  function dispatchJsonEvent(lid, obj) {
    dispatchJsonEventForActor(null, lid, obj);
  }
