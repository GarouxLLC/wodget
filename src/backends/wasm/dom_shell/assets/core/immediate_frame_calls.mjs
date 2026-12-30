
  function callBrokerWfrm(fn, actorIdx, payload) {
    if (!brokerEx || typeof brokerEx.broker_wfrm_input_ptr !== 'function' || typeof brokerEx[fn] !== 'function') {
      shellFailure('BROKER_MISSING', `${fn} export unavailable`);
    }
    const len = payload ? payload.length : 0;
    if (len > 0) {
      const p = brokerEx.broker_wfrm_input_ptr(len) >>> 0;
      if (p === 0) {
        const err = new Error(`CAP_INPUT_BUDGET_EXCEEDED: broker_wfrm_input_ptr(${len}) failed`);
        err.code = 'budget';
        throw err;
      }
      new Uint8Array(brokerEx.memory.buffer, p, len).set(payload);
    } else {
      brokerEx.broker_wfrm_input_ptr(0);
    }
    const rc = brokerEx[fn](actorIdx >>> 0, len >>> 0);
    const op = brokerEx.broker_output_ptr() >>> 0;
    const ol = brokerEx.broker_output_len() >>> 0;
    const out = new Uint8Array(ol);
    if (ol) out.set(new Uint8Array(brokerEx.memory.buffer, op, ol));
    return { rc, out };
  }

  function resolveDomBrokerNamespace(expectedActorIdx) {
    if (expectedActorIdx !== null && expectedActorIdx !== undefined) return expectedActorIdx;
    return isPerActor ? 0 : ((Number(config.actor_count) || 1) > 1 ? SHARED_MULTI_ACTOR_SENTINEL : 0);
  }

