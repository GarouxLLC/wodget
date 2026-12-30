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

