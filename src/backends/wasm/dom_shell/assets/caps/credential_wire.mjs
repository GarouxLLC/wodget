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

