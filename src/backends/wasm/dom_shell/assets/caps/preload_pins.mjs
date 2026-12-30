  // Verified FM-08 capability digest & import-pin admission via fetch-broker-wasm.
  // Fails closed if broker export is missing or denies the pin.
  function brokerAdmitCapabilityPin(resolved, compiled) {
    if (!brokerEx || typeof brokerEx.broker_admit_capability_pin !== 'function') {
      throw new Error('WASM_BROKER_REQUIRED: broker_admit_capability_pin export is missing');
    }
    const expectedDigest = resolved.expectedDigest
      ? String(resolved.expectedDigest).toLowerCase()
      : (resolved.hasManifestCap ? '' : String(compiled.actualDigest || '').toLowerCase());
    const actualDigest = String(compiled.actualDigest || '').toLowerCase();
    const observedImports = Array.isArray(compiled.observedImports) ? compiled.observedImports : [];
    const allowedList = Array.from(compiled.allowedSet || []);
    const w = new BW(256 + observedImports.length * 48 + allowedList.length * 48);
    w.bytes(enc.encode(expectedDigest));
    w.bytes(enc.encode(actualDigest));
    w.u8(resolved.isConfinedWasm ? 1 : 0);
    w.u32(observedImports.length);
    for (const imp of observedImports) {
      w.bytes(enc.encode(String(imp)));
    }
    w.u32(allowedList.length);
    for (const imp of allowedList) {
      w.bytes(enc.encode(String(imp)));
    }
    const r = callWasm(brokerEx, 'broker', 'broker_admit_capability_pin', w.out());
    if (r.rc !== 1 || !r.out || r.out.length !== 1 || r.out[0] !== 1) {
      throw new Error('CAP_PIN_DENIED: fetch-broker rejected WASM capability pin (FM-08)');
    }
    stats.brokerAdmittedCapPins += 1;
  }

  // Preloads, digest-verifies (using private `bytes.slice()` snapshots inside
  // `verifyWasmCapability`), import-checks, and compiles every `kind === 'wasm'`
  // capability in `hostEnv.capabilities` BEFORE `actor_mount` runs. Verification
  // failures are stored as typed rejections without throwing out of `mount()`.
  async function preloadWasmCapabilities() {
    for (const [capKey, capSpec] of Object.entries(capabilities)) {
      if (!capSpec || capSpec.kind !== 'wasm') continue;
      const mappedBinding = (config.op_to_binding && Object.prototype.hasOwnProperty.call(config.op_to_binding, capKey))
        ? config.op_to_binding[capKey]
        : null;
      const rawCapUrl = (capSpec.url || capSpec.wasmUrl)
        || (typeof capSpec.bytes === 'string' ? capSpec.bytes : null);
      const capUrl = typeof rawCapUrl === 'string' && rawCapUrl ? rawCapUrl : null;
      try {
        const resolved = resolveAuthoritativeWasmSpec(mappedBinding || capKey, capKey, capSpec);
        const existing = preloadedWasmCaps.get(capSpec);
        if (existing && existing.ok && existing.cacheKey === resolved.cacheKey && existing.url === resolved.capUrl) {
          continue;
        }
        let bytes = resolved.inMemoryBytes;
        if (!bytes) {
          const capUrl = resolved.capUrl;
          if (!capUrl) {
            throw new Error('CAP_INVALID_BYTES: missing wasm bytes or url');
          }
          bytes = await loadBinaryResource(resolveResourceUrl(capUrl, assetBase, allowedAssetOrigins), baseFetch);
        }
        const compiled = await verifyWasmCapability({
          kind: 'wasm',
          bytes,
          expectedDigest: resolved.expectedDigest,
          allowedImports: resolved.allowedImports,
        });
        brokerAdmitCapabilityPin(resolved, compiled);
        preloadedWasmCaps.set(capSpec, {
          ok: true,
          cacheKey: resolved.cacheKey,
          url: resolved.capUrl,
          compiled,
        });
        compiledWasmCaps.set(capSpec, { cacheKey: resolved.cacheKey, compiled });
        stats.wasmCapPreloaded += 1;
      } catch (err) {
        preloadedWasmCaps.set(capSpec, {
          ok: false,
          cacheKey: null,
          url: capUrl,
          error: String(err && err.message || err),
        });
      }
    }
  }

  function stageCapResponseHeaders(capEx, resp, route = null) {
    if (typeof capEx.cap_set_response_headers !== 'function') return { ok: true };
    const maxHeaders = getRouteMaxResponseHeaders(route);
    const pairs = [];
    if (resp && resp.headers) {
      const normalized = normalizeResponseHeaders(resp.headers, true);
      for (const [k, v] of normalized.entries()) {
        if (pairs.length >= maxHeaders) {
          return {
            ok: false,
            code: 'budget',
            rc: ERR_LIMIT_EXCEEDED,
            reason: `RESPONSE_BUDGET_EXCEEDED: response header count ${pairs.length + 1} exceeded ${maxHeaders}`,
          };
        }
        pairs.push([k, v]);
      }
    }
    const headersJson = JSON.stringify(pairs);
    let hdrRes;
    try {
      hdrRes = callWasm(capEx, 'cap', 'cap_set_response_headers', enc.encode(headersJson));
    } catch (err) {
      const msg = String(err && err.message || err);
      const isBudget = (err && err.code === 'budget')
        || msg.includes('CAP_INPUT_BUDGET_EXCEEDED')
        || msg.includes('RESPONSE_BUDGET_EXCEEDED');
      return {
        ok: false,
        code: isBudget ? 'budget' : 'protocol',
        rc: isBudget ? ERR_LIMIT_EXCEEDED : null,
        reason: msg,
      };
    }
    if (hdrRes.rc < 0) {
      const isBudget = hdrRes.rc === ERR_LIMIT_EXCEEDED;
      return {
        ok: false,
        code: isBudget ? 'budget' : 'protocol',
        rc: hdrRes.rc,
        reason: isBudget
          ? `RESPONSE_BUDGET_EXCEEDED: cap_set_response_headers limit exceeded (rc=${hdrRes.rc})`
          : `cap_set_response_headers failed (rc=${hdrRes.rc})`,
      };
    }
    return { ok: true };
  }

