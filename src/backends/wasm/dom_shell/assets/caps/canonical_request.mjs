  // Delegates WASM capability request canonicalization, path/query/header
  // encoding, origin verification, and request byte-budget enforcement to
  // `fetch-broker-wasm::broker_lower_transport_request` (Mode 1).
  function buildCanonicalCapRequest(capReq, route, signal) {
    const rawMethod = Number(capReq.method);
    const methodCode = (Number.isInteger(rawMethod) && rawMethod >= 0 && rawMethod < METHOD_NAMES.length)
      ? rawMethod
      : 99;
    const pathSegs = (capReq.path_segments || []).map((s) => String(s));
    const rawQueryPairs = Array.isArray(capReq.query_pairs) ? capReq.query_pairs : [];
    const headerPairs = (capReq.header_pairs || []).map(([k, v]) => [String(k), String(v)]);
    const routeQueryParams = Array.isArray(route && route.query_params) ? route.query_params : [];
    const hasBody = Boolean(capReq.has_body);
    const body = hasBody ? new Uint8Array(capReq.body_bytes || []) : new Uint8Array(0);
    const credentialsCode = Number(capReq.credentials) & 0xff;
    const rawOriginId = Number(capReq.origin_id);
    const capOriginId = (Number.isInteger(rawOriginId) && rawOriginId >= 0) ? rawOriginId : ORIGIN_NONE;
    const hasCapOriginStr = typeof capReq.origin === 'string' && capReq.origin.length > 0;
    const deferBudget = Boolean(getDeclaredCredentialHeaders(route));

    const w = new BW(256 + pathSegs.length * 32 + rawQueryPairs.length * 48 + headerPairs.length * 48);
    w.u8(1); // LOWER_MODE_WASM_CAP
    writeBrokerRouteMeta(w, route, deferBudget);
    w.u8(methodCode & 0xff);
    w.u32(capOriginId >>> 0);
    w.u8(hasCapOriginStr ? 1 : 0);
    if (hasCapOriginStr) w.str(capReq.origin);
    w.u8(credentialsCode);
    w.u8(hasBody ? 1 : 0);
    w.u32(body.byteLength >>> 0);
    w.u32(pathSegs.length);
    for (const seg of pathSegs) w.str(seg);
    w.u32(rawQueryPairs.length);
    for (const pair of rawQueryPairs) {
      w.str(String(pair && pair[0] !== undefined ? pair[0] : ''));
      const qv = pair ? pair[1] : null;
      if (qv === null || qv === undefined) {
        w.u8(0);
      } else {
        w.u8(1);
        w.str(String(qv));
      }
    }
    w.u32(headerPairs.length);
    for (const [hk, hv] of headerPairs) {
      w.str(hk);
      w.str(hv);
    }
    w.u32(routeQueryParams.length);
    for (const qSpec of routeQueryParams) {
      w.str(String(qSpec && qSpec.name !== undefined ? qSpec.name : ''));
      w.u8(qSpec && qSpec.required ? 1 : 0);
    }
    const res = callBrokerTransport('broker_lower_transport_request', w.out());
    return decodeLoweredTransportResult(res, body, signal, !deferBudget);
  }

  // Strictly enforces operator-approved manifest `source_digest` and `allowed_imports`
  // pins synchronously without network I/O. Injection-supplied `expectedDigest` or
  // `allowedImports` can NEVER override or widen manifest pins (fails closed on conflict
  // or missing required pin).
