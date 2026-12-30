
  function dispatchEffects(effects, triggerEvent = null) {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked()) return;
    for (const ef of effects) {
      Promise.resolve(runEffect(ef, triggerEvent)).catch((err) => {
        const msg = String(err && err.message || err);
        recordError('unhandled_effect', msg);
        if (ef.k === 1) {
          deliverError(ef.id, ef.opKind === 1 ? 'unknown_completion' : 'unavailable', msg);
        }
      });
    }
  }
