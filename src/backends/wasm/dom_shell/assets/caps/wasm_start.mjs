  function startWasmCall(call, capEx, bindingName, capSpec, effectStillLive) {
    const {ef, route, opened} = call;
    if ((capEx.cap_abi_version() >>> 0) !== 1) {
      cancelBrokerEffect(ef.id);
      deliverError(ef.id, 'protocol', 'WASM capability ABI version mismatch');
      return;
    }
    const isActorStream = ef.opKind === 2;
    const usesStreamTransport = isActorStream
      || Boolean(route && (route.ndjson || route.stream_limits))
      || Boolean(capSpec.stream);
    if (isActorStream && typeof capEx.cap_on_chunk !== 'function') {
      cancelBrokerEffect(ef.id);
      deliverError(ef.id, 'protocol', 'stream operation requires cap_on_chunk export');
      return;
    }
    if (!isActorStream && usesStreamTransport
      && typeof capEx.cap_on_response !== 'function'
      && typeof capEx.cap_on_chunk !== 'function') {
      cancelBrokerEffect(ef.id);
      deliverError(ef.id, 'protocol', 'streaming transport operation requires cap_on_response or cap_on_chunk export');
      return;
    }

    const planBytes = encodePlanBytes(capSpec.plan);
    if (planBytes) {
      const initRes = callWasm(capEx, 'cap', 'cap_init_plan', planBytes);
      if (initRes.rc !== 0) {
        cancelBrokerEffect(ef.id);
        const code = initRes.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol';
        deliverError(ef.id, code, `cap_init_plan failed (rc=${initRes.rc})`);
        return;
      }
    }

    const opId = typeof capSpec.opId === 'number'
      ? capSpec.opId
      : (capSpec.opIds && typeof capSpec.opIds[ef.op] === 'number' ? capSpec.opIds[ef.op] : 0);
    const argBytes = enc.encode(ef.body || '{}');
    const startRes = callCapWasm2(capEx, 'cap_start', opId, argBytes);

    if (startRes.rc === 2) {
      const outText = decodeUtf8Strict(startRes.out, 'WASM capability output');
      if (!effectStillLive()) {
        cancelBrokerEffect(ef.id);
        return;
      }
      if (opened) {
        const retObs = brokerReturn(opened, [{ tag: 0 }]);
        liveBrokerCalls.delete(ef.id);
        if (retObs.obs.t !== 5) {
          stats.blockedAttacks += 1;
          deliverError(ef.id, 'denied', 'broker Return denied');
          return;
        }
      }
      stats.wasmCapCalls += 1;
      deliverJson(ef.id, outText);
      return;
    }
    if (startRes.rc === 3) {
      cancelBrokerEffect(ef.id);
      const decoded = decodeStrictCapFailure(startRes.out);
      if (!decoded.ok) {
        deliverError(ef.id, 'protocol', 'malformed capability failure payload');
        return;
      }
      deliverError(ef.id, decoded.code, decoded.message || 'wasm capability error');
      return;
    }
    if (startRes.rc !== 1) {
      cancelBrokerEffect(ef.id);
      const code = startRes.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol';
      deliverError(ef.id, code, `cap_start unexpected rc=${startRes.rc}`);
      return;
    }

    if (!opened || (route && route.local_only)) {
      cancelBrokerEffect(ef.id);
      stats.blockedAttacks += 1;
      deliverError(
        ef.id,
        'denied',
        route && route.local_only
          ? `local-only capability ${bindingName || ef.op} has no transport authority`
          : `no broker route for WASM capability ${bindingName || ef.op}`,
      );
      return;
    }
    let capReq;
    try {
      capReq = JSON.parse(decodeUtf8Strict(startRes.out, 'WASM capability request'));
    } catch (parseErr) {
      cancelBrokerEffect(ef.id);
      deliverError(
        ef.id,
        'protocol',
        `malformed WASM capability request JSON: ${String(parseErr && parseErr.message || parseErr)}`,
      );
      return;
    }
    if (!capReq || typeof capReq !== 'object' || Array.isArray(capReq)) {
      cancelBrokerEffect(ef.id);
      deliverError(ef.id, 'protocol', 'WASM capability request must be a JSON object');
      return;
    }
    return {capReq, isActorStream, usesStreamTransport};
  }

