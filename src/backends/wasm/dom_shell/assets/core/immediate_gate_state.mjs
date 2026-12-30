  function brokerHydrationState() {
    if (!brokerEx || typeof brokerEx.broker_hydration_state !== 'function') return 4;
    return brokerEx.broker_hydration_state() >>> 0;
  }

