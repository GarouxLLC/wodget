  const DEFAULT_MAX_RESPONSE_HEADERS = 1024;

  function concatByteChunks(chunks, totalBytes) {
    const out = new Uint8Array(totalBytes);
    let offset = 0;
    for (const c of chunks) {
      out.set(c, offset);
      offset += c.byteLength;
    }
    return out;
  }

  function hasCompleteNeutralResponse(route) {
    return route && route.transport === 'neutral' && !route.local_only && !route.stream_limits && route.response_bytes === 0;
  }

  function getRouteResponseLimit(route) {
    if (hasCompleteNeutralResponse(route)) {
      return null;
    }
    const hasRouteLimit = Boolean(
      route && typeof route.response_bytes === 'number' && Number.isFinite(route.response_bytes) && route.response_bytes >= 0
    );
    const wireLimit = (
      route && route.wire_plan
      && typeof route.wire_plan.response_bytes === 'number'
      && Number.isFinite(route.wire_plan.response_bytes)
      && route.wire_plan.response_bytes > 0
    )
      ? route.wire_plan.response_bytes
      : null;
    if (hasRouteLimit && route.response_bytes > 0) {
      return wireLimit !== null ? Math.min(route.response_bytes, wireLimit) : route.response_bytes;
    }
    if (wireLimit !== null) {
      return wireLimit;
    }
    if (hasRouteLimit) {
      return route.response_bytes;
    }
    if (route && route.wire_plan && typeof route.wire_plan.response_bytes === 'number' && Number.isFinite(route.wire_plan.response_bytes) && route.wire_plan.response_bytes >= 0) {
      return route.wire_plan.response_bytes;
    }
    return null;
  }

  function getRouteMaxResponseHeaders(route) {
    if (route && typeof route.max_response_headers === 'number' && Number.isFinite(route.max_response_headers) && route.max_response_headers >= 0) {
      return route.max_response_headers;
    }
    return DEFAULT_MAX_RESPONSE_HEADERS;
  }

  function measureResponseHeaders(resp, route, maxRespBytes = getRouteResponseLimit(route)) {
    const hasByteLimit = typeof maxRespBytes === 'number' && Number.isFinite(maxRespBytes) && maxRespBytes >= 0;
    const isWire = Boolean(route && route.transport === 'wire');
    const maxHeaders = getRouteMaxResponseHeaders(route);
    const pairs = (!isWire && resp && resp.headers) ? extractRawHeaderPairs(resp.headers) : [];
    const w = new BW(32 + pairs.length * 48);
    w.u8(isWire ? 1 : 0);
    w.u8(hasByteLimit ? 1 : 0);
    w.u32(hasByteLimit ? (maxRespBytes >>> 0) : 0);
    w.u32(maxHeaders >>> 0);
    w.u32(pairs.length);
    for (const [k, v] of pairs) {
      w.str(k);
      w.str(v);
    }
    const res = callBrokerTransport('broker_measure_response_headers', w.out());
    if (res.rc < 0 || !res.out || res.out.length !== 15) {
      return {
        ok: false,
        headerCount: 0,
        headerBytes: 0,
        remainingBodyBytes: 0,
        reason: `RESPONSE_BUDGET_EXCEEDED: broker_measure_response_headers failed (rc=${res.rc})`,
      };
    }
    const br = new BR(res.out);
    const ok = br.u8v() === 1;
    const headerCount = br.u32();
    const headerBytes = br.u32();
    const hasRemaining = br.u8v() === 1;
    const rawRemaining = br.u32();
    const remainingBodyBytes = hasRemaining ? rawRemaining : null;
    const errCode = br.u8v();
    if (!ok) {
      const reason = errCode === 1
        ? `RESPONSE_BUDGET_EXCEEDED: response header count ${headerCount} exceeded ${maxHeaders}`
        : `RESPONSE_BUDGET_EXCEEDED: response headers (${headerBytes} bytes) exceeded ${maxRespBytes} bytes`;
      return { ok: false, headerCount, headerBytes, remainingBodyBytes: 0, reason };
    }
    return { ok: true, headerCount, headerBytes, remainingBodyBytes, reason: null };
  }

  function decodeStrictCapFailure(outBytes) {
    if (!outBytes || outBytes.byteLength === 0) {
      return { ok: false, code: null, message: null };
    }
    let parsed;
    try {
      parsed = JSON.parse(decFatal.decode(outBytes));
    } catch {
      return { ok: false, code: null, message: null };
    }
    if (
      parsed === null
      || typeof parsed !== 'object'
      || Array.isArray(parsed)
      || typeof parsed.code !== 'string'
      || parsed.code.length === 0
    ) {
      return { ok: false, code: null, message: null };
    }
    const message = typeof parsed.message === 'string' && parsed.message.length > 0
      ? parsed.message
      : null;
    return { ok: true, code: parsed.code, message };
  }

  // Value-oblivious request byte-budget verification via
  // `fetch-broker-wasm::broker_check_request_budget` (passes only header byte
  // lengths, never raw host credential header values).
  function checkRequestByteBudget(canonical, route) {
    if (canonical && canonical._budgetChecked === true) return true;
    const hasReqBytes = Boolean(route && typeof route.request_bytes === 'number' && Number.isFinite(route.request_bytes) && route.request_bytes >= 0);
    if (!hasReqBytes) return true;
    const wireReq = canonical && canonical.wireReq ? canonical.wireReq : canonical;
    const bodyBytes = wireReq && wireReq.body ? wireReq.body.byteLength : 0;
    const urlStr = canonical && typeof canonical.url === 'string' ? canonical.url : '';
    let headerBytes = 0;
    const hdrs = canonical && canonical.init ? canonical.init.headers : null;
    if (hdrs) {
      for (const [k, v] of extractRawHeaderPairs(hdrs)) {
        headerBytes += enc.encode(k).byteLength + enc.encode(v).byteLength;
      }
    }
    let fieldValueBytes = 0;
    for (const f of (wireReq && wireReq.fields) || []) {
      fieldValueBytes += f.value ? f.value.byteLength : 0;
    }
    const w = new BW(48 + urlStr.length);
    w.u8(transportKindCode(route));
    w.u8(route && route.local_only ? 1 : 0);
    w.u8(route && route.stream_limits ? 1 : 0);
    w.u8(1); // has_request_bytes
    w.u32(route.request_bytes >>> 0);
    w.str(urlStr);
    w.u32(headerBytes >>> 0);
    w.u32(fieldValueBytes >>> 0);
    w.u32(bodyBytes >>> 0);
    const res = callBrokerTransport('broker_check_request_budget', w.out());
    return res.rc === 1 && res.out && res.out.length === 1 && res.out[0] === 1;
  }

