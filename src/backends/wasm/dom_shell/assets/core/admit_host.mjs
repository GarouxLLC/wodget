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

