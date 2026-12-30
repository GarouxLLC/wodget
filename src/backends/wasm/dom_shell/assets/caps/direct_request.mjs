  // Delegates Wire plan (path `{param}` substitution, 2-field query mappings,
  // body projection) and Neutral/JSON route lowering to
  // `fetch-broker-wasm::broker_lower_transport_request` (Mode 2).
  function buildDirectCanonicalRequest(ef, route, signal) {
    if (route.local_only) {
      return { error: { code: 'denied', message: 'local-only capability has no transport authority' } };
    }
    const rawMethod = Number(route.plan.method);
    const methodCode = (Number.isInteger(rawMethod) && rawMethod >= 0 && rawMethod < METHOD_NAMES.length)
      ? rawMethod
      : 99;
    const wirePlan = route.wire_plan || null;
    const deferBudget = Boolean(getDeclaredCredentialHeaders(route));
    const emitContentType = Boolean(
      methodCode !== 0 && (
        route.transport !== 'neutral'
        || (
          route.plan
          && Array.isArray(route.plan.fields)
          && route.plan.fields.some((f) => f && Number(f.channel) === 2)
        )
      )
    );
    const argBytes = enc.encode(ef.body || '{}');
    const w = new BW(256 + argBytes.length);
    w.u8(2); // LOWER_MODE_DIRECT_ROUTE
    writeBrokerRouteMeta(w, route, deferBudget);
    w.u8(methodCode & 0xff);
    w.u8(Number(route.plan.credentials || 0) & 0xff);
    w.str(String(route.path || ''));
    w.bytes(argBytes);
    w.u8(emitContentType ? 1 : 0);
    if (wirePlan) {
      w.u8(1);
      w.str(String(wirePlan.path_template || route.path || ''));
      const params = Array.isArray(wirePlan.parameters) ? wirePlan.parameters : [];
      w.u32(params.length);
      for (const p of params) {
        w.str(String(p.field || ''));
        w.u8(p.location === 'query' ? 1 : 0);
        w.str(String(p.name || ''));
      }
      if (wirePlan.body) {
        w.u8(1);
        const hasField = Boolean(wirePlan.body.field);
        w.u8(hasField ? 1 : 0);
        if (hasField) w.str(String(wirePlan.body.field));
        w.u8(wirePlan.body.nonempty ? 1 : 0);
      } else {
        w.u8(0);
      }
      const rq = Array.isArray(route && route.query_params) ? route.query_params : [];
      w.u32(rq.length);
      for (const q of rq) {
        w.str(String(q && q.name !== undefined ? q.name : ''));
        w.u8(q && q.required ? 1 : 0);
      }
    } else {
      w.u8(0);
    }
    const res = callBrokerTransport('broker_lower_transport_request', w.out());
    const lowered = decodeLoweredTransportResult(res, argBytes, signal, !deferBudget);
    if (lowered.invalidReason) {
      return { error: { code: lowered.errorCode || 'denied', message: lowered.invalidReason } };
    }
    return { canonical: lowered };
  }

