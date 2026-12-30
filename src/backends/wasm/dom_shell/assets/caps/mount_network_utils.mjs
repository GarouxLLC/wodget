
  // Each physical request owns one deadline, including the time spent
  // preparing credentials. The broker still admits each staged send.
  function browserRequest(ef, route, ctrl, opened) {
    const deadline = withRouteDeadline(route, ctrl);
    const staged = Object.hasOwn(ef, 'send');
    let inFlight = false;
    function dispatch(canonical) {
      if (inFlight) throw Error('DUPLICATE_DISPATCH');
      const attempt = staged && isEffectLive(ef.id, ctrl) ? ef.send() : 0;
      if (staged && !attempt) throw Error('EFFECT_CANCELLED');
      lastDisp = {
        adapter: opened.adapter,
        handle: opened.handle,
        inv: opened.call.inv,
        slot: opened.slot,
        declaredSlot: opened.declaredSlot,
        approvedSlot: opened.approvedSlot,
        wireReq: canonical.wireReq,
        path: canonical.url,
        method: canonical.init.method,
      };
      stats.dispatches += 1;
      stats.inFlight += 1;
      inFlight = true;
      return attempt;
    }
    function close() {
      if (inFlight && !stats.disposed) stats.inFlight -= 1;
      deadline.clear();
    }
    return {signal: deadline.signal, staged, dispatch, close};
  }

  function withRouteDeadline(route, parentCtrl) {
    const ms = route && typeof route.deadline_ms === 'number' && Number.isFinite(route.deadline_ms) && route.deadline_ms > 0
      ? route.deadline_ms
      : null;
    if (ms === null) {
      return { signal: parentCtrl.signal, clear: () => {}, didTimeout: () => false };
    }
    const localCtrl = new AbortController();
    let timedOut = false;
    let timer = null;
    const onParentAbort = () => {
      if (timer !== null) clearTimeout(timer);
      timer = null;
      try { localCtrl.abort(parentCtrl.signal.reason); } catch { localCtrl.abort(); }
    };
    if (parentCtrl.signal.aborted) {
      onParentAbort();
    } else {
      parentCtrl.signal.addEventListener('abort', onParentAbort, { once: true });
    }
    if (!localCtrl.signal.aborted) timer = setTimeout(() => {
      timedOut = true;
      try { localCtrl.abort(new Error(`DEADLINE_EXCEEDED: request exceeded ${ms}ms`)); } catch { localCtrl.abort(); }
    }, ms);
    return {
      signal: localCtrl.signal,
      clear: () => {
        if (timer !== null) clearTimeout(timer);
        timer = null;
        parentCtrl.signal.removeEventListener('abort', onParentAbort);
      },
      didTimeout: () => timedOut,
    };
  }

  function hasNeutralEvaluator(route) {
    return Boolean(route && route.transport === 'neutral' && Array.isArray(route.neutral_responses) && route.neutral_responses.length > 0);
  }

  function trimHttpWhitespace(value) {
    return String(value).replace(/^[ \t]+|[ \t]+$/g, '');
  }

  function normalizeResponseHeaders(rawHeaders, excludeSetCookie = false) {
    const map = new Map();
    if (!rawHeaders) return map;
    const entries = Array.isArray(rawHeaders)
      ? rawHeaders
      : (typeof rawHeaders.entries === 'function'
        ? rawHeaders.entries()
        : (typeof rawHeaders[Symbol.iterator] === 'function'
          ? rawHeaders
          : Object.entries(rawHeaders)));
    for (const [rawK, rawV] of entries) {
      const k = String(rawK).toLowerCase();
      if (excludeSetCookie && k === 'set-cookie') continue;
      const v = trimHttpWhitespace(rawV);
      if (map.has(k)) {
        map.set(k, `${map.get(k)}, ${v}`);
      } else {
        map.set(k, v);
      }
    }
    return map;
  }

  function collectObservedNeutralHeaders(respHeaders, referencedHeaders) {
    const out = [];
    if (!respHeaders || referencedHeaders.size === 0) return out;
    if (typeof Headers !== 'undefined' && respHeaders instanceof Headers) {
      for (const [lk] of referencedHeaders) {
        const actual = respHeaders.get(lk);
        if (actual !== null && actual !== undefined) out.push([lk, String(actual)]);
      }
      return out;
    }
    const canIterate = Array.isArray(respHeaders)
      || respHeaders instanceof Map
      || typeof respHeaders.entries === 'function'
      || typeof respHeaders[Symbol.iterator] === 'function'
      || typeof respHeaders.get !== 'function';
    if (canIterate) {
      const normalized = normalizeResponseHeaders(respHeaders, true);
      for (const [lk] of referencedHeaders) {
        if (normalized.has(lk)) out.push([lk, normalized.get(lk)]);
      }
      return out;
    }
    for (const [lk, origKey] of referencedHeaders) {
      let actual = respHeaders.get(origKey);
      if ((actual === null || actual === undefined) && origKey !== lk) {
        actual = respHeaders.get(lk);
      }
      if (actual !== null && actual !== undefined) out.push([lk, trimHttpWhitespace(actual)]);
    }
    return out;
  }

