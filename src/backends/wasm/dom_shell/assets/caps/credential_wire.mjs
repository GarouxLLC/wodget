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
