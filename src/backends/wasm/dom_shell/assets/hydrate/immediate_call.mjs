  function callBrokerReplay(actorIdx, payload) {
    if (!brokerEx || typeof brokerEx.broker_replay_input_ptr !== 'function' || typeof brokerEx.broker_admit_replay_entry !== 'function') {
      const err = new Error('BROKER_MISSING: broker_admit_replay_entry / broker_replay_input_ptr unavailable');
      err.code = 'BROKER_MISSING';
      throw err;
    }
    const len = payload ? payload.length : 0;
    if (len > 0) {
      const p = brokerEx.broker_replay_input_ptr(len) >>> 0;
      if (p === 0) {
        const err = new Error(`SSR_REPLAY_DENIED: broker_replay_input_ptr(${len}) rejected oversized replay input`);
        err.code = 'budget';
        throw new HydrationMismatchError(err.message);
      }
      new Uint8Array(brokerEx.memory.buffer, p, len).set(payload);
    } else {
      brokerEx.broker_replay_input_ptr(0);
    }
    const rc = brokerEx.broker_admit_replay_entry(actorIdx >>> 0, len >>> 0);
    const op = brokerEx.broker_output_ptr() >>> 0;
    const ol = brokerEx.broker_output_len() >>> 0;
    const out = new Uint8Array(ol);
    if (ol) out.set(new Uint8Array(brokerEx.memory.buffer, op, ol));
    return { rc, out };
  }

