
  function brokerRetireActor(actorIdx) {
    if (brokerDisposed || !brokerEx || typeof brokerEx.broker_retire_actor !== 'function') {
      return 0;
    }
    return brokerEx.broker_retire_actor(actorIdx >>> 0);
  }
