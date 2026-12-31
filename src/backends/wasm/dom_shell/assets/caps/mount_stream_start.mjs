
  function evaluateNeutralStreamStart(route, resp) {
    const rules = Array.isArray(route && route.neutral_responses) ? route.neutral_responses : [];
    const status = Number(resp && resp.status);
    if (!Number.isInteger(status) || status < 0 || status > 65535) {
      return {
        matched: false,
        reason: `neutral stream response (HTTP ${resp && resp.status}) matched 0 approved evaluator rules`,
      };
    }
    let respPairs = [];
    if (resp && resp.headers) {
      const canIterate = Array.isArray(resp.headers)
        || resp.headers instanceof Map
        || (typeof Headers !== 'undefined' && resp.headers instanceof Headers)
        || typeof resp.headers.entries === 'function'
        || typeof resp.headers[Symbol.iterator] === 'function'
        || typeof resp.headers.get !== 'function';
      if (canIterate) {
        respPairs = extractRawHeaderPairs(resp.headers);
      } else {
        const seenKeys = new Set();
        for (const r of rules) {
          if (!r || !r.headers || typeof r.headers !== 'object' || Array.isArray(r.headers)) continue;
          for (const hk of Object.keys(r.headers)) {
            const lk = String(hk).toLowerCase();
            if (seenKeys.has(lk)) continue;
            seenKeys.add(lk);
            let actual = resp.headers.get(hk);
            if ((actual === null || actual === undefined) && hk !== lk) actual = resp.headers.get(lk);
            if (actual !== null && actual !== undefined) respPairs.push([lk, String(actual)]);
          }
        }
      }
    }
    const compMap = { ok: 0, failed: 1, end: 2 };
    const w = new BW(256 + respPairs.length * 48 + rules.length * 64);
    w.u32(status >>> 0);
    w.u32(respPairs.length);
    for (const [k, v] of respPairs) {
      w.str(k);
      w.str(v);
    }
    w.u32(rules.length);
    for (const r of rules) {
      const validRule = Boolean(r && Number.isInteger(r.status) && r.status >= 0 && r.status <= 65535);
      const compTag = (validRule && r.completion && typeof r.completion === 'object' && !Array.isArray(r.completion) && typeof r.completion.tag === 'string' && Object.prototype.hasOwnProperty.call(compMap, r.completion.tag))
        ? compMap[r.completion.tag]
        : 255;
      let headersValid = true;
      const ruleHdrs = [];
      if (validRule && r.headers !== undefined && r.headers !== null) {
        if (typeof r.headers !== 'object' || Array.isArray(r.headers)) {
          headersValid = false;
        } else {
          for (const [hk, hv] of Object.entries(r.headers)) {
            if (typeof hv !== 'string') { headersValid = false; break; }
            ruleHdrs.push([String(hk), hv]);
          }
        }
      }
      w.u8(validRule ? 1 : 0);
      w.u32(validRule ? (r.status >>> 0) : 0);
      w.u8(validRule && typeof r.body_sha256 === 'string' ? 1 : 0);
      w.u8(compTag);
      w.u8(headersValid ? 1 : 0);
      w.u32(headersValid ? ruleHdrs.length : 0);
      if (headersValid) {
        for (const [hk, hv] of ruleHdrs) {
          w.str(hk);
          w.str(hv);
        }
      }
    }
    const res = callBrokerTransport('broker_match_stream_start', w.out());
    if (res.rc < 0 || !res.out || res.out.length !== 10) {
      return {
        matched: false,
        reason: `WASM_BROKER_REQUIRED: broker_match_stream_start failed (rc=${res.rc})`,
      };
    }
    const br = new BR(res.out);
    const matched = br.u8v() === 1;
    const firstIdx = br.u32();
    const matchCount = br.u32();
    const hasHashRules = br.u8v() === 1;
    if (!matched) {
      return {
        matched: false,
        reason: `neutral stream response (HTTP ${resp.status}) matched ${matchCount} approved evaluator rules`,
      };
    }
    return { matched: true, rule: rules[firstIdx], hasHashRules };
  }

