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

  function isValidCredentialHeaderValue(val) {
    if (typeof val !== 'string') return false;
    for (let i = 0; i < val.length; i++) {
      const c = val.charCodeAt(i);
      if (c < 0x20 || c > 0x7e) return false;
    }
    return true;
  }

  const RFC7230_HEADER_TOKEN_RE = /^[a-z0-9!#$%&'*+.^_`|~-]+$/;

  function isAllowedCredentialOrigin(parsedUrl) {
    if (!parsedUrl || parsedUrl.username || parsedUrl.password) return false;
    if (parsedUrl.protocol === 'https:') return true;
    if (parsedUrl.protocol === 'http:') {
      return parsedUrl.hostname === 'localhost' || parsedUrl.hostname === '127.0.0.1';
    }
    return false;
  }

  function getDeclaredCredentialHeaders(route) {
    if (!route || !route.credential_headers || typeof route.credential_headers !== 'object') {
      return null;
    }
    const keys = Object.keys(route.credential_headers);
    if (keys.length === 0) return null;
    const declared = Object.create(null);
    for (const rawKey of keys) {
      const maxBytes = route.credential_headers[rawKey];
      if (
        !rawKey
        || !RFC7230_HEADER_TOKEN_RE.test(rawKey)
        || Object.prototype.hasOwnProperty.call(declared, rawKey)
        || typeof maxBytes !== 'number'
        || !Number.isInteger(maxBytes)
        || maxBytes <= 0
      ) {
        return { invalid: true, declared: null };
      }
      declared[rawKey] = maxBytes;
    }
    return { invalid: false, declared };
  }

  function getFixedRouteHeaderNames(route) {
    const names = new Set();
    const fields = route && route.plan && Array.isArray(route.plan.fields) ? route.plan.fields : [];
    let expectName = true;
    for (const f of fields) {
      if (f && Number(f.channel) === 2) {
        if (expectName && typeof f.fixed === 'string' && f.fixed.length > 0) {
          names.add(f.fixed.toLowerCase());
        }
        expectName = !expectName;
      } else {
        expectName = true;
      }
    }
    return names;
  }

  // Produces a value-oblivious byte mask of identical length and printable-ASCII
  // validity (`FM-07` `supplied_value_equivalent`) so raw secret credential bytes
  // are never copied into WASM broker linear memory.
  function redactCredentialValueMask(val) {
    const raw = enc.encode(String(val));
    const mask = new Uint8Array(raw.length);
    for (let i = 0; i < raw.length; i++) {
      const b = raw[i];
      mask[i] = (b >= 0x20 && b <= 0x7e) ? 0x41 : 0x00;
    }
    return mask;
  }

  function mapBrokerCredError(code) {
    switch (code) {
      case 0:
        return { code: 'denied', message: 'CREDENTIAL_ORIGIN_MISMATCH: resolved request origin does not match approved credential origin/destination', blocked: true };
      case 1:
        return { code: 'denied', message: 'CREDENTIAL_ORIGIN_MISMATCH: resolved request transport is not canonical HTTPS or loopback', blocked: true };
      case 2:
        return { code: 'denied', message: 'CREDENTIAL_ORIGIN_INVALID: route missing valid 64-hex plan_digest', blocked: true };
      case 3:
        return { code: 'denied', message: 'CREDENTIAL_HEADERS_INVALID: malformed credential header name', blocked: true };
      case 4:
        return { code: 'denied', message: 'CREDENTIAL_DUPLICATE_HEADER: duplicate or case-conflicting credential header', blocked: true };
      case 5:
        return { code: 'denied', message: 'CREDENTIAL_UNDECLARED_HEADER: undeclared host credential header rejected', blocked: true };
      case 6:
        return { code: 'denied', message: 'CREDENTIAL_HEADER_CONFLICT: credential header conflicts with fixed or provider header', blocked: true };
      case 7:
        return { code: 'denied', message: 'CREDENTIAL_INVALID_VALUE: malformed credential header value', blocked: true };
      case 8:
        return { code: 'budget', message: 'CREDENTIAL_HEADER_TOO_LARGE: credential header exceeds max_bytes', blocked: true };
      case 9:
        return { code: 'auth_required', message: 'CREDENTIAL_MISSING: missing required host credential header', blocked: true };
      case 10:
        return { code: 'budget', message: 'REQUEST_BUDGET_EXCEEDED: request including host credential headers exceeds route request_bytes', blocked: true };
      default:
        return { code: 'denied', message: 'CREDENTIAL_BROKER_REJECTED: broker_validate_credentials failed closed', blocked: true };
    }
  }

  // Verified FM-07 credential policy & post-Issue injection validation via fetch-broker-wasm.
  function brokerValidateCredentials(opts) {
    if (!brokerEx || typeof brokerEx.broker_validate_credentials !== 'function') {
      return {
        ok: false,
        code: 'denied',
        message: 'WASM_BROKER_REQUIRED: broker_validate_credentials export is missing',
        blocked: true,
      };
    }
    const declared = opts.declared || [];
    const existing = opts.existingHeaderNames || [];
    const supplied = opts.suppliedPairs || [];
    const w = new BW(256 + declared.length * 40 + existing.length * 32 + supplied.length * 64);
    w.u8(opts.originMatchesDest ? 1 : 0);
    w.u8(opts.isCanonicalTransport ? 1 : 0);
    w.bytes(enc.encode(String(opts.planDigest || '')));
    w.u32(declared.length);
    for (const [name, maxBytes] of declared) {
      w.bytes(enc.encode(String(name)));
      w.u32(Number(maxBytes) >>> 0);
    }
    w.u32(existing.length);
    for (const h of existing) {
      w.bytes(enc.encode(String(h)));
    }
    w.u8(opts.checkInjection ? 1 : 0);
    w.u32(supplied.length);
    for (const [name, maskBytes] of supplied) {
      w.bytes(enc.encode(String(name)));
      w.bytes(maskBytes);
    }
    w.u32(Number(opts.baseRequestBytes || 0) >>> 0);
    w.u32(Number(opts.maxRequestBytes || 0) >>> 0);
    w.u8(opts.unboundedCompleteNeutral ? 1 : 0);
    const r = callWasm(brokerEx, 'broker', 'broker_validate_credentials', w.out());
    if (r.rc === 1 && r.out && r.out.length === 5 && r.out[0] === 1) {
      const totalBytes = new DataView(r.out.buffer, r.out.byteOffset, r.out.byteLength).getUint32(1, true);
      stats.brokerValidatedCredentials += 1;
      return { ok: true, totalBytes };
    }
    if (r.rc === 0 && r.out && r.out.length === 5 && r.out[0] === 0) {
      const errCode = new DataView(r.out.buffer, r.out.byteOffset, r.out.byteLength).getUint32(1, true);
      return { ok: false, ...mapBrokerCredError(errCode) };
    }
    return {
      ok: false,
      code: 'denied',
      message: 'CREDENTIAL_BROKER_REJECTED: broker_validate_credentials wire error',
      blocked: true,
    };
  }

  function checkProviderCredentialHeaderOverride(canonical, route) {
    const spec = getDeclaredCredentialHeaders(route);
    if (!spec) return null;
    if (spec.invalid) {
      return {
        code: 'denied',
        message: 'CREDENTIAL_HEADERS_INVALID: malformed route credential_headers declaration',
        blocked: true,
      };
    }
    const declared = spec.declared;
    const existingNames = [];
    const hdrs = canonical && canonical.init ? canonical.init.headers : null;
    if (hdrs) {
      const entries = hdrs instanceof Headers
        ? Array.from(hdrs.entries())
        : (Array.isArray(hdrs) ? hdrs : Object.entries(hdrs));
      for (const [k] of entries) {
        const lk = String(k).toLowerCase();
        existingNames.push(lk);
        if (Object.prototype.hasOwnProperty.call(declared, lk)) {
          return {
            code: 'denied',
            message: `CREDENTIAL_HEADER_OVERRIDE: provider or actor attempted to supply host-owned credential header ${lk}`,
            blocked: true,
          };
        }
      }
    }
    let parsedUrl = null;
    try {
      parsedUrl = new URL(canonical.url);
    } catch {}
    const originMatchesDest = Boolean(
      typeof route.origin === 'string' && route.origin
      && typeof route.destination === 'string' && route.destination
      && route.origin === route.destination
      && parsedUrl
      && parsedUrl.origin === route.origin
    );
    const isCanonicalTransport = Boolean(parsedUrl && isAllowedCredentialOrigin(parsedUrl));
    const brokerCheck = brokerValidateCredentials({
      originMatchesDest,
      isCanonicalTransport,
      planDigest: typeof route.plan_digest === 'string' ? route.plan_digest : '',
      declared: Object.entries(declared),
      existingHeaderNames: existingNames,
      checkInjection: false,
      suppliedPairs: [],
      baseRequestBytes: 0,
      maxRequestBytes: 0,
      unboundedCompleteNeutral: true,
    });
    if (!brokerCheck.ok) {
      return {
        code: brokerCheck.code,
        message: brokerCheck.message,
        blocked: brokerCheck.blocked,
      };
    }
    return null;
  }

  // Host-owned credential acquisition and injection (Sec. 3).
  // Executes ONLY AFTER provider headers are validated and broker Issue succeeds.
  // Credential values are NEVER placed into broker frames, provider objects,
  // replay payloads, DOM attributes, actor state, or error messages.
  async function resolveAndInjectCredentialHeaders(ef, route, canonical, signal, isLive) {
    const spec = getDeclaredCredentialHeaders(route);
    if (!spec) {
      return { ok: true, init: canonical.init };
    }
    if (spec.invalid) {
      return {
        ok: false,
        code: 'denied',
        message: 'CREDENTIAL_HEADERS_INVALID: malformed route credential_headers declaration',
        blocked: true,
      };
    }
    const declared = spec.declared;

    const overrideErr = checkProviderCredentialHeaderOverride(canonical, route);
    if (overrideErr) {
      return { ok: false, ...overrideErr };
    }

    if (
      typeof route.origin !== 'string' || !route.origin
      || typeof route.destination !== 'string' || !route.destination
      || route.origin !== route.destination
      || typeof route.plan_digest !== 'string' || !route.plan_digest
    ) {
      return {
        ok: false,
        code: 'denied',
        message: 'CREDENTIAL_ORIGIN_INVALID: route missing matching approved origin, destination, or plan_digest',
        blocked: true,
      };
    }
    let parsedUrl = null;
    try {
      parsedUrl = new URL(canonical.url);
    } catch {}
    if (
      !parsedUrl
      || !isAllowedCredentialOrigin(parsedUrl)
      || parsedUrl.origin !== route.origin
      || parsedUrl.origin !== route.destination
    ) {
      return {
        ok: false,
        code: 'denied',
        message: 'CREDENTIAL_ORIGIN_MISMATCH: resolved request origin does not match approved credential origin/destination',
        blocked: true,
      };
    }

    const credReq = Object.freeze({
      planDigest: route.plan_digest,
      operation: ef.op,
      binding: route.binding || '',
      exportId: route.export || null,
      origin: route.origin,
      destination: route.destination,
      headers: Object.freeze(Object.assign(Object.create(null), declared)),
      signal,
    });

    let supplied = null;
    if (hostGetCredentials) {
      try {
        supplied = await hostGetCredentials(credReq);
      } catch {
        if (!isLive()) return { cancelled: true };
        return {
          ok: false,
          code: 'auth_required',
          message: 'CREDENTIAL_PROVIDER_ERROR: host credential provider rejected credential acquisition',
          blocked: false,
        };
      }
      if (!isLive()) return { cancelled: true };
    }
    if ((supplied === null || supplied === undefined) && hostCredentialsInput !== null) {
      if (typeof hostCredentialsInput !== 'object' || Array.isArray(hostCredentialsInput)) {
        return {
          ok: false,
          code: 'auth_required',
          message: 'CREDENTIAL_MISSING: host credentials map is invalid',
          blocked: true,
        };
      }
      const cProto = Object.getPrototypeOf(hostCredentialsInput);
      if (cProto !== Object.prototype && cProto !== null) {
        return {
          ok: false,
          code: 'auth_required',
          message: 'CREDENTIAL_MISSING: host credentials map must be a plain object',
          blocked: true,
        };
      }
      if (Object.prototype.hasOwnProperty.call(hostCredentialsInput, route.plan_digest)) {
        supplied = hostCredentialsInput[route.plan_digest];
      }
    }
    if (supplied === null || supplied === undefined || typeof supplied !== 'object' || Array.isArray(supplied)) {
      return {
        ok: false,
        code: 'auth_required',
        message: 'CREDENTIAL_MISSING: required host credential headers were not supplied',
        blocked: true,
      };
    }
    const sProto = Object.getPrototypeOf(supplied);
    if (sProto !== Object.prototype && sProto !== null) {
      return {
        ok: false,
        code: 'denied',
        message: 'CREDENTIAL_INVALID: supplied credentials must be a plain object',
        blocked: true,
      };
    }

    const fixedRouteHeaders = getFixedRouteHeaderNames(route);
    const existingHeaders = Object.create(null);
    const baseHdrs = canonical && canonical.init ? canonical.init.headers : null;
    if (baseHdrs) {
      const entries = baseHdrs instanceof Headers
        ? Array.from(baseHdrs.entries())
        : (Array.isArray(baseHdrs) ? baseHdrs : Object.entries(baseHdrs));
      for (const [hk, hv] of entries) {
        existingHeaders[String(hk).toLowerCase()] = String(hv);
      }
    }

    const injected = Object.create(null);
    const suppliedPairs = [];
    for (const rawKey of Reflect.ownKeys(supplied)) {
      if (typeof rawKey !== 'string') {
        return {
          ok: false,
          code: 'denied',
          message: 'CREDENTIAL_INVALID: non-string credential header key rejected',
          blocked: true,
        };
      }
      const desc = Object.getOwnPropertyDescriptor(supplied, rawKey);
      if (!desc || !desc.enumerable || !Object.prototype.hasOwnProperty.call(desc, 'value')) {
        return {
          ok: false,
          code: 'denied',
          message: 'CREDENTIAL_INVALID: non-data or non-enumerable credential header property rejected',
          blocked: true,
        };
      }
      const lk = rawKey.toLowerCase();
      if (typeof desc.value !== 'string') {
        return {
          ok: false,
          code: 'denied',
          message: `CREDENTIAL_INVALID_VALUE: malformed credential header value for ${lk}`,
          blocked: true,
        };
      }
      if (Object.prototype.hasOwnProperty.call(injected, lk)) {
        return {
          ok: false,
          code: 'denied',
          message: `CREDENTIAL_DUPLICATE_HEADER: duplicate or case-conflicting credential header ${lk}`,
          blocked: true,
        };
      }
      suppliedPairs.push([lk, redactCredentialValueMask(desc.value)]);
      injected[lk] = desc.value;
    }

    const boundedNeutral = route && typeof route.request_bytes === 'number'
      && Number.isFinite(route.request_bytes)
      && route.request_bytes > 0;
    const baseBodyBytes = (canonical.wireReq && canonical.wireReq.body ? canonical.wireReq.body.byteLength : 0);
    const baseUrlBytes = enc.encode(canonical.url || '').byteLength;
    let baseHeaderBytes = 0;
    for (const [hk, hv] of Object.entries(existingHeaders)) {
      baseHeaderBytes += enc.encode(hk).byteLength + enc.encode(hv).byteLength;
    }
    let baseFieldBytes = baseBodyBytes;
    for (const f of (canonical.wireReq && canonical.wireReq.fields) || []) {
      baseFieldBytes += f.value ? f.value.byteLength : 0;
    }
    const baseRequestBytes = Math.max(baseUrlBytes + baseHeaderBytes + baseBodyBytes, baseFieldBytes);
    const combinedExistingNames = Array.from(new Set([...fixedRouteHeaders, ...Object.keys(existingHeaders)]));
    const brokerCredRes = brokerValidateCredentials({
      originMatchesDest: parsedUrl.origin === route.origin && parsedUrl.origin === route.destination,
      isCanonicalTransport: isAllowedCredentialOrigin(parsedUrl),
      planDigest: route.plan_digest,
      declared: Object.entries(declared),
      existingHeaderNames: combinedExistingNames,
      checkInjection: true,
      suppliedPairs,
      baseRequestBytes,
      maxRequestBytes: boundedNeutral ? route.request_bytes : 0,
      unboundedCompleteNeutral: !boundedNeutral,
    });
    if (!brokerCredRes.ok) {
      return brokerCredRes;
    }

    function materialize(){
      const outboundHeaders = Object.create(null);
      for (const [hk, hv] of Object.entries(existingHeaders)) {
        outboundHeaders[hk] = hv;
      }
      for (const [ck, cv] of Object.entries(injected)) {
        outboundHeaders[ck] = cv;
      }
      const outboundInit = {
        ...canonical.init,
        headers: outboundHeaders,
      };
      const outboundCanonical = {
        wireReq: canonical.wireReq,
        url: canonical.url,
        init: outboundInit,
      };
      if (!checkRequestByteBudget(outboundCanonical, route)) {
        return {
          ok: false,
          code: 'budget',
          message: 'REQUEST_BUDGET_EXCEEDED: request including host credential headers exceeds route request_bytes',
          blocked: true,
        };
      }

      return {
        ok: true,
        init: outboundInit,
      };
    }
    return Object.hasOwn(ef,'send') ? {ok:true,materialize} : materialize();
  }

  async function readBoundedStreamBytes(resp, remainingBodyBytes, streamLimits, isLive = () => true, maxRespBytes = remainingBodyBytes) {
    const hasBodyLimit = typeof remainingBodyBytes === 'number' && Number.isFinite(remainingBodyBytes) && remainingBodyBytes >= 0;
    const maxChunks = streamLimits && typeof streamLimits.max_chunks === 'number' && streamLimits.max_chunks > 0
      ? streamLimits.max_chunks
      : null;
    const maxChunkBytes = streamLimits && typeof streamLimits.max_chunk_bytes === 'number' && streamLimits.max_chunk_bytes > 0
      ? streamLimits.max_chunk_bytes
      : null;
    const stagingBytes = streamLimits && typeof streamLimits.staging_bytes === 'number' && streamLimits.staging_bytes > 0
      ? streamLimits.staging_bytes
      : null;
    const displayMaxBytes = (typeof maxRespBytes === 'number' && Number.isFinite(maxRespBytes) && maxRespBytes >= 0)
      ? maxRespBytes
      : remainingBodyBytes;
    let receivedChunks = 0;
    if (resp.body && typeof resp.body.getReader === 'function') {
      const reader = resp.body.getReader();
      const chunks = [];
      let total = 0;
      try {
        while (true) {
          const { done, value } = await reader.read();
          if (!isLive()) {
            try { await reader.cancel(); } catch {}
            return { cancelled: true, bytes: null };
          }
          if (done) break;
          if (value === undefined || value === null) continue;
          const u8 = value instanceof Uint8Array ? value : new Uint8Array(value);
          if (u8.byteLength === 0) {
            receivedChunks += 1;
            if (maxChunks !== null && receivedChunks > maxChunks) {
              try { await reader.cancel(); } catch {}
              throw new Error(`STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
            }
            continue;
          }
          if (stagingBytes !== null && u8.byteLength > stagingBytes) {
            try { await reader.cancel(); } catch {}
            throw new Error(`STREAM_STAGING_EXCEEDED: native chunk ${u8.byteLength} exceeded ${stagingBytes} staging_bytes`);
          }
          total += u8.byteLength;
          if (hasBodyLimit && total > remainingBodyBytes) {
            try { await reader.cancel(); } catch {}
            throw new Error(`RESPONSE_BUDGET_EXCEEDED: stream exceeded ${displayMaxBytes} bytes`);
          }
          const sliceSize = maxChunkBytes !== null ? maxChunkBytes : u8.byteLength;
          for (let off = 0; off < u8.byteLength; off += sliceSize) {
            receivedChunks += 1;
            if (maxChunks !== null && receivedChunks > maxChunks) {
              try { await reader.cancel(); } catch {}
              throw new Error(`STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
            }
          }
          chunks.push(u8.slice());
        }
      } finally {
        try { reader.releaseLock(); } catch {}
      }
      return { cancelled: false, bytes: concatByteChunks(chunks, total) };
    }
    const ab = await resp.arrayBuffer();
    if (!isLive()) return { cancelled: true, bytes: null };
    const out = new Uint8Array(ab);
    if (hasBodyLimit && out.byteLength > remainingBodyBytes) {
      throw new Error(`RESPONSE_BUDGET_EXCEEDED: stream exceeded ${displayMaxBytes} bytes`);
    }
    if (stagingBytes !== null && out.byteLength > stagingBytes) {
      throw new Error(`STREAM_STAGING_EXCEEDED: native chunk ${out.byteLength} exceeded ${stagingBytes} staging_bytes`);
    }
    if (out.byteLength > 0) {
      const sliceSize = maxChunkBytes !== null ? maxChunkBytes : out.byteLength;
      for (let off = 0; off < out.byteLength; off += sliceSize) {
        receivedChunks += 1;
        if (maxChunks !== null && receivedChunks > maxChunks) {
          throw new Error(`STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
        }
      }
    }
    return { cancelled: false, bytes: out };
  }

  async function readBoundedResponseBytes(resp, maxBytes) {
    const hasLimit = typeof maxBytes === 'number' && Number.isFinite(maxBytes) && maxBytes >= 0;
    if (resp.body && typeof resp.body.getReader === 'function') {
      const reader = resp.body.getReader();
      const chunks = [];
      let total = 0;
      try {
        while (true) {
          const { done, value } = await reader.read();
          if (done) break;
          if (!value || !value.length) continue;
          const u8 = value instanceof Uint8Array ? value : new Uint8Array(value);
          total += u8.byteLength;
          if (hasLimit && total > maxBytes) {
            try { await reader.cancel(); } catch {}
            throw new Error(`RESPONSE_BUDGET_EXCEEDED: response exceeded ${maxBytes} bytes`);
          }
          chunks.push(u8);
        }
      } finally {
        try { reader.releaseLock(); } catch {}
      }
      const out = new Uint8Array(total);
      let offset = 0;
      for (const c of chunks) {
        out.set(c, offset);
        offset += c.byteLength;
      }
      return out;
    }
    const ab = await resp.arrayBuffer();
    const out = new Uint8Array(ab);
    if (hasLimit && out.byteLength > maxBytes) {
      throw new Error(`RESPONSE_BUDGET_EXCEEDED: response exceeded ${maxBytes} bytes`);
    }
    return out;
  }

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

  // ---- Provider Kind 3: Default Direct Brokered Fetch ----
  async function runDirectBrokerFetch(ef, route, ctrl) {
    const actorId = (ef.actor ?? 0) + 1;
    const isMutation = ef.opKind === 1 || route.kind === 'mutation';
    let dispatched = false;
    let refused = false;

    if (route.local_only) {
      stats.blockedAttacks += 1;
      deliverError(ef.id, 'denied', 'local-only capability has no transport authority');
      return;
    }

    const grantEntry = findActorGrant(actorId, ef.op, route);
    const opened = grantEntry ? brokerOpenCall(actorId, grantEntry) : null;
    if (!opened || !opened.ok) {
      stats.blockedAttacks += 1;
      deliverError(ef.id, 'denied', 'broker Call denied');
      return;
    }
    liveBrokerCalls.set(ef.id, { opened, cancelled: false });

    const request = browserRequest(ef, route, ctrl, opened);
    try {
      const built = buildDirectCanonicalRequest(ef, route, request.signal);
      if (built.error) {
        cancelBrokerEffect(ef.id);
        if (built.error.code === 'denied') stats.blockedAttacks += 1;
        deliverError(ef.id, built.error.code, built.error.message);
        return;
      }
      const canonical = built.canonical;

      const credOverride = checkProviderCredentialHeaderOverride(canonical, route);
      if (credOverride) {
        cancelBrokerEffect(ef.id);
        if (credOverride.blocked) stats.blockedAttacks += 1;
        deliverError(ef.id, credOverride.code, credOverride.message);
        return;
      }

      if (!checkRequestByteBudget(canonical, route)) {
        cancelBrokerEffect(ef.id);
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'budget', 'REQUEST_BUDGET_EXCEEDED: request exceeds route request_bytes');
        return;
      }

      if (!isEffectLive(ef.id, ctrl)) {
        cancelBrokerEffect(ef.id);
        return;
      }
      const stagedIssue = request.staged;
      if (!stagedIssue && !brokerIssue(opened, canonical.wireReq).ok) {
        cancelBrokerEffect(ef.id);
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', 'broker Issue denied');
        return;
      }
      const credInjected = await resolveAndInjectCredentialHeaders(
        ef,
        route,
        canonical,
        request.signal,
        () => isEffectLive(ef.id, ctrl),
      );
      if (credInjected.cancelled || !isEffectLive(ef.id, ctrl)) {
        cancelBrokerEffect(ef.id);
        return;
      }
      if (!credInjected.ok) {
        cancelBrokerEffect(ef.id);
        if (credInjected.blocked) stats.blockedAttacks += 1;
        deliverError(ef.id, credInjected.code, credInjected.message);
        return;
      }
      if (stagedIssue && !brokerIssue(opened, canonical.wireReq).ok) {
        cancelBrokerEffect(ef.id);
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', 'broker Issue denied');
        return;
      }
      const ready=Object.hasOwn(credInjected,'materialize')?credInjected.materialize():credInjected;
      if(!ready.ok){
        cancelBrokerEffect(ef.id);
        stats.blockedAttacks++;
        deliverError(ef.id,ready.code,ready.message);
        return;
      }
      const outboundInit = ready.init;
      const isActorStream = ef.opKind === 2;
      const usesStreamTransport = isActorStream || Boolean(route.ndjson) || Boolean(route.stream_limits);
      const streamLimits = route && route.stream_limits ? route.stream_limits : null;
      const maxChunks = streamLimits && typeof streamLimits.max_chunks === 'number' && streamLimits.max_chunks > 0
        ? streamLimits.max_chunks
        : null;
      const maxChunkBytes = streamLimits && typeof streamLimits.max_chunk_bytes === 'number' && streamLimits.max_chunk_bytes > 0
        ? streamLimits.max_chunk_bytes
        : null;
      const stagingBytes = streamLimits && typeof streamLimits.staging_bytes === 'number' && streamLimits.staging_bytes > 0
        ? streamLimits.staging_bytes
        : null;
      const maxStreamItems = streamLimits && typeof streamLimits.max_items === 'number' && streamLimits.max_items > 0
        ? streamLimits.max_items
        : null;
      const routeRespLimit = getRouteResponseLimit(route);
      const maxRespBytes = (streamLimits && streamLimits.max_bytes > 0)
        ? (routeRespLimit !== null ? Math.min(routeRespLimit, streamLimits.max_bytes) : streamLimits.max_bytes)
        : routeRespLimit;
      request.dispatch(canonical);
      dispatched = true;
      const resp = await baseFetch(canonical.url, outboundInit);
      if (!isEffectLive(ef.id, ctrl)) {
        cancelBrokerEffect(ef.id);
        return;
      }
      if (route.wire_plan && route.wire_plan.schema_version === 2 && Array.isArray(route.wire_plan.responses) && route.wire_plan.responses.length) {
        const receipt = route.wire_plan.responses.find((r) => r.status === resp.status);
        if (!receipt) {
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', `unmatched wire status ${resp.status}`);
          return;
        }
        refused = receipt.effect === 'not_applied';
        if(refused && Object.hasOwn(ef,'refused'))ef.refused(1);
        const hdrBudget = measureResponseHeaders(resp, route, maxRespBytes);
        if (!hdrBudget.ok) {
          try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', hdrBudget.reason);
          return;
        }
        const rawBytes = await readBoundedResponseBytes(resp, hdrBudget.remainingBodyBytes);
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          return;
        }
        let rawText;
        try {
          rawText = decFatal.decode(rawBytes);
        } catch {
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'protocol', 'INVALID_UTF8_RESPONSE: wire response body is not valid UTF-8');
          return;
        }
        let payloadJson = 'null';
        if (receipt.body === 'empty') {
          if (rawText.trim()) {
            cancelBrokerEffect(ef.id);
            deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'protocol', 'expected empty wire response body');
            return;
          }
          payloadJson = 'null';
        } else if (receipt.body === 'json') {
          // Deliver exact raw JSON directly to actor_deliver_tagged_response without
          // JS JSON.parse/JSON.stringify (preserves exact 64-bit integer lexemes and
          // enforces duplicate-key & trailing-token rejection inside WASM).
          payloadJson = rawText;
        } else {
          payloadJson = 'null';
        }
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          return;
        }
        const retObs = brokerReturn(opened, [{ tag: 0 }]);
        liveBrokerCalls.delete(ef.id);
        if (retObs.obs.t !== 5) {
          stats.blockedAttacks += 1;
          deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'denied', 'broker Return denied');
          return;
        }
        stats.directBrokerCalls += 1;
        deliverTaggedJson(ef.id, receipt.variant, payloadJson);
        return;
      }

      const neutralEval = hasNeutralEvaluator(route);
      if (neutralEval && !isActorStream) {
        const hdrBudget = measureResponseHeaders(resp, route, maxRespBytes);
        if (!hdrBudget.ok) {
          try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', hdrBudget.reason);
          return;
        }
        let rawU8;
        if (usesStreamTransport) {
          const streamRead = await readBoundedStreamBytes(
            resp,
            hdrBudget.remainingBodyBytes,
            streamLimits,
            () => isEffectLive(ef.id, ctrl),
            maxRespBytes,
          );
          if (streamRead.cancelled || !isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            return;
          }
          rawU8 = streamRead.bytes;
        } else {
          rawU8 = await readBoundedResponseBytes(resp, hdrBudget.remainingBodyBytes);
          if (!isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            return;
          }
        }
        const receipt=await decideResponse(ef,route,resp,rawU8);
        if(!isEffectLive(ef.id,ctrl)){cancelBrokerEffect(ef.id);return;}
        if(!acceptResponse(ef,route,receipt,'ok',`HTTP ${resp.status}`))return;
        refused=receipt.refused;
        let text;
        try {
          text = decFatal.decode(rawU8);
        } catch {
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'protocol', 'neutral response body is not valid UTF-8');
          return;
        }
        if (!isValidJsonText(text) || !confirmResponse(ef,receipt,'ok',text)) {
          cancelBrokerEffect(ef.id);
          deliverError(
            ef.id,
            isMutation && !refused ? 'unknown_completion' : 'protocol',
            'neutral response completion violates approved evaluator rule',
          );
          return;
        }
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          return;
        }
        const retObs = brokerReturn(opened, [{ tag: 0 }]);
        liveBrokerCalls.delete(ef.id);
        if (retObs.obs.t !== 5) {
          stats.blockedAttacks += 1;
          deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'denied', 'broker Return denied');
          return;
        }
        stats.directBrokerCalls += 1;
        deliverJson(ef.id, text);
        return;

      }

      let hdrBudget;
      if (neutralEval && isActorStream) {
        hdrBudget = measureResponseHeaders(resp, route, maxRespBytes);
        if (!hdrBudget.ok) {
          try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', hdrBudget.reason);
          return;
        }
        if (!resp.ok) {
          const errRead = await readBoundedStreamBytes(
            resp,
            hdrBudget.remainingBodyBytes,
            streamLimits,
            () => isEffectLive(ef.id, ctrl),
            maxRespBytes,
          );
          if (errRead.cancelled || !isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            return;
          }
          const receipt=await decideResponse(ef,route,resp,errRead.bytes);
          if(!isEffectLive(ef.id,ctrl)){cancelBrokerEffect(ef.id);return;}
          cancelBrokerEffect(ef.id);
          reportResponseFailure(ef,route,receipt,`HTTP ${resp.status}`);
          return;
        }
        const streamStart = evaluateNeutralStreamStart(route, resp, ef);
        if (!streamStart.matched) {
          try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', streamStart.reason);
          return;
        }
      } else {
        if (!resp.ok) {
          cancelBrokerEffect(ef.id);
          const refusalCode = httpRefusalCode(resp.status);
          refused = Boolean(refusalCode);
          if(refused && Object.hasOwn(ef,'refused'))ef.refused(1);
          const code = (isMutation && !refused) ? 'unknown_completion' : (refusalCode || 'unavailable');
          deliverError(ef.id, code, `HTTP ${resp.status}`);
          return;
        }
        hdrBudget = measureResponseHeaders(resp, route, maxRespBytes);
        if (!hdrBudget.ok) {
          try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', hdrBudget.reason);
          return;
        }
      }
      const remainingBodyBytes = hdrBudget.remainingBodyBytes;
      if (isActorStream) {
        const needsRawStreamBytes = neutralEval
          && route.neutral_responses.some((r) => Boolean(r && typeof r.body_sha256 === 'string'));
        const rawStreamChunks = needsRawStreamBytes ? [] : null;
        const streamBytes=await readDirectStream(ef,ctrl,opened,resp,remainingBodyBytes,rawStreamChunks,
          maxRespBytes,maxChunks,maxChunkBytes,stagingBytes,maxStreamItems);
        if(streamBytes===null || !isEffectLive(ef.id,ctrl))return;
        if (neutralEval) {
          const allStreamBytes = rawStreamChunks
            ? concatByteChunks(rawStreamChunks, streamBytes)
            : new Uint8Array(0);
          const receipt=await decideResponse(ef,route,resp,allStreamBytes,'end');
          if(!isEffectLive(ef.id,ctrl)){cancelBrokerEffect(ef.id);return;}
          if(!acceptResponse(ef,route,receipt,'end'))return;
        }
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          return;
        }
        const retObs = brokerReturn(opened, [{ tag: 0 }]);
        liveBrokerCalls.delete(ef.id);
        if (retObs.obs.t !== 5) {
          stats.blockedAttacks += 1;
          deliverError(ef.id, 'denied', 'broker Return denied');
          return;
        }
        stats.directBrokerCalls += 1;
        completeStream(ef.id);
        return;
      }
      let rawBytes;
      if (usesStreamTransport) {
        const streamRead = await readBoundedStreamBytes(
          resp,
          remainingBodyBytes,
          streamLimits,
          () => isEffectLive(ef.id, ctrl),
          maxRespBytes,
        );
        if (streamRead.cancelled || !isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          return;
        }
        rawBytes = streamRead.bytes;
      } else {
        rawBytes = await readBoundedResponseBytes(resp, remainingBodyBytes);
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          return;
        }
      }
      const text = decodeUtf8Strict(rawBytes, 'response body');
      const retObs = brokerReturn(opened, [{ tag: 0 }]);
      liveBrokerCalls.delete(ef.id);
      if (retObs.obs.t !== 5) {
        stats.blockedAttacks += 1;
        deliverError(ef.id, isMutation ? 'unknown_completion' : 'denied', 'broker Return denied');
        return;
      }
      stats.directBrokerCalls += 1;
      deliverJson(ef.id, text);
    } catch (err) {
      const wasLive = isEffectLive(ef.id, ctrl);
      cancelBrokerEffect(ef.id);
      if (!wasLive) return;
      const msg = String(err && err.message || err);
      const isBudget = (err && err.code === 'budget')
        || msg.includes('RESPONSE_BUDGET_EXCEEDED')
        || msg.includes('STREAM_STAGING_EXCEEDED')
        || msg.includes('STREAM_CHUNKS_EXCEEDED');
      const isProtocol = (err && err.code === 'protocol')
        || msg.includes('INVALID_UTF8_RESPONSE');
      const code = (isMutation && dispatched && !refused)
        ? 'unknown_completion'
        : (isBudget ? 'budget' : (isProtocol ? 'protocol' : 'unavailable'));
      deliverError(ef.id, code, msg);
    } finally {
      request.close();
    }
  }
