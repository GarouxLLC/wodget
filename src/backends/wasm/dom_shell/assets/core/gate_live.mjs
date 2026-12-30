  function brokerHydrationIsLive() {
    if (!brokerEx || typeof brokerEx.broker_hydration_is_live !== 'function') return false;
    return brokerEx.broker_hydration_is_live() === 1;
  }

  function isHydrationGateBlocked() {
    if (strictHydrationHold || hydrationGateHold) return true;
    if (hydrationGateActive && !brokerHydrationIsLive()) return true;
    return false;
  }

