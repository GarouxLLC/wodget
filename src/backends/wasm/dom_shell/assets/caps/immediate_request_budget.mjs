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

