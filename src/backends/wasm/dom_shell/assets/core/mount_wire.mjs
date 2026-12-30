
  function extractRawHeaderPairs(rawHeaders) {
    const out = [];
    if (!rawHeaders) return out;
    const entries = rawHeaders instanceof Headers
      ? rawHeaders.entries()
      : (Array.isArray(rawHeaders)
        ? rawHeaders
        : (typeof rawHeaders.entries === 'function'
          ? rawHeaders.entries()
          : (typeof rawHeaders[Symbol.iterator] === 'function'
            ? rawHeaders
            : Object.entries(rawHeaders))));
    for (const [k, v] of entries) {
      out.push([String(k), String(v)]);
    }
    return out;
  }

  function transportKindCode(route) {
    if (!route) return 0;
    if (route.transport === 'wire') return 1;
    if (route.transport === 'neutral') return 2;
    return 0;
  }

  function writeBrokerRouteMeta(w, route, disableBudget = false) {
    const hasReqBytes = !disableBudget
      && Boolean(route && typeof route.request_bytes === 'number' && Number.isFinite(route.request_bytes) && route.request_bytes >= 0);
    const hasRouteOrigin = Boolean(route && typeof route.origin === 'string' && route.origin.length > 0);
    const planOrigin = (route && route.plan && Number.isInteger(Number(route.plan.origin)) && Number(route.plan.origin) >= 0)
      ? (Number(route.plan.origin) >>> 0)
      : 0;
    const pageOrigin = (typeof location !== 'undefined' && location.origin && location.origin !== 'null')
      ? location.origin
      : 'http://localhost';
    const pageHref = (typeof location !== 'undefined' && location.href)
      ? location.href
      : 'http://localhost/';
    w.u8(route && route.local_only ? 1 : 0);
    w.u8(transportKindCode(route));
    w.u8(route && route.stream_limits ? 1 : 0);
    w.u8(hasReqBytes ? 1 : 0);
    w.u32(hasReqBytes ? (route.request_bytes >>> 0) : 0);
    w.u8(hasRouteOrigin ? 1 : 0);
    w.str(hasRouteOrigin ? route.origin : '');
    w.u32(planOrigin);
    w.str(pageOrigin);
    w.str(pageHref);
    w.u32(originToId.size);
    for (const [origUrl, oid] of originToId.entries()) {
      w.str(origUrl);
      w.u32(oid >>> 0);
    }
  }

  function decodeLoweredTransportResult(res, fallbackBodyBytes, signal, budgetChecked) {
    if (res.rc === 1 && res.out && res.out.length > 0 && res.out[0] === 1) {
      const br = new BR(res.out);
      br.u8v();
      const origin = br.u32();
      const methodCode = br.u8v();
      const credentialsCode = br.u8v();
      const url = br.str();
      const hCount = br.u32();
      const headers = Object.create(null);
      for (let i = 0; i < hCount; i++) {
        const hk = br.str();
        headers[hk] = br.str();
      }
      const fCount = br.u32();
      const fields = [];
      for (let i = 0; i < fCount; i++) {
        fields.push({ name: br.u32(), channel: br.u8v(), value: br.bytes() });
      }
      const hasBody = !!br.u8v();
      const outBody = br.bytes();
      const body = hasBody
        ? (outBody.length > 0 ? outBody : (fallbackBodyBytes || new Uint8Array(0)))
        : new Uint8Array(0);
      const wireReq = {
        origin,
        method: methodCode,
        credentials: credentialsCode,
        fields,
        hasBody,
        body,
      };
      const init = {
        method: METHOD_NAMES[methodCode] || 'GET',
        headers,
        body: hasBody ? body : undefined,
        credentials: credentialsCode === 1 ? 'same-origin' : 'omit',
        redirect: 'error',
        signal,
      };
      return { wireReq, url, init, invalidReason: null, errorCode: null, _budgetChecked: budgetChecked };
    }
    let errorCode = 'denied';
    let invalidReason = `BROKER_TRANSPORT_REJECTED: broker_lower_transport_request failed (rc=${res.rc})`;
    if (res.rc === 0 && res.out && res.out.length >= 6 && res.out[0] === 0) {
      const br = new BR(res.out);
      br.u8v();
      const errKind = br.u8v();
      errorCode = errKind === 1 ? 'protocol' : (errKind === 2 ? 'budget' : 'denied');
      invalidReason = br.str() || invalidReason;
    }
    return {
      wireReq: { origin: ORIGIN_NONE, method: 99, credentials: 0, fields: [], hasBody: false, body: new Uint8Array(0) },
      url: '',
      init: { method: 'GET', headers: Object.create(null), credentials: 'omit', redirect: 'error', signal },
      invalidReason,
      errorCode,
      _budgetChecked: false,
    };
  }

  function buildCanonicalFetchRequest(urlStr, methodInput, hasBody, bodyBytes, headersObj, credentialsCode = 0, signal = undefined, route = null, checkBudget = false) {
    const rawInput = String(urlStr ?? '');
    const methodCode = typeof methodInput === 'number'
      ? (Number.isInteger(methodInput) && methodInput >= 0 && methodInput <= 4 ? methodInput : 99)
      : (METHODS[String(methodInput || 'GET').toUpperCase()] ?? 99);
    const body = hasBody ? (bodyBytes || new Uint8Array(0)) : new Uint8Array(0);
    const headerPairs = extractRawHeaderPairs(headersObj);
    const w = new BW(256 + rawInput.length + headerPairs.length * 48);
    w.u8(0); // LOWER_MODE_RAW_FETCH
    writeBrokerRouteMeta(w, route, !checkBudget);
    w.str(rawInput);
    w.u8(methodCode & 0xff);
    w.u8(Number(credentialsCode) & 0xff);
    w.u8(hasBody ? 1 : 0);
    w.u32(body.byteLength >>> 0);
    w.u8(checkBudget ? 1 : 0);
    w.u32(headerPairs.length);
    for (const [hk, hv] of headerPairs) {
      w.str(hk);
      w.str(hv);
    }
    const res = callBrokerTransport('broker_lower_transport_request', w.out());
    return decodeLoweredTransportResult(res, body, signal, checkBudget);
  }

  function buildWireReq(urlStr, methodStr, hasBody, bodyBytes, headersObj) {
    return buildCanonicalFetchRequest(urlStr, methodStr, hasBody, bodyBytes, headersObj, 0, undefined, null, false).wireReq;
  }
