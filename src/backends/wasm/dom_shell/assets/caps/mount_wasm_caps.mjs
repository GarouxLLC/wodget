
  const preloadedWasmCaps = new Map();
  const compiledWasmCaps = new Map();

  function findApprovedManifestCap(bindingName, opName, capKey = null) {
    const approvedCaps = Array.isArray(config.capabilities && config.capabilities.approved)
      ? config.capabilities.approved
      : [];
    return approvedCaps.find((c) =>
      (bindingName && c.binding === bindingName)
      || (opName && Array.isArray(c.operations) && c.operations.includes(opName))
      || (capKey && (c.binding === capKey || (Array.isArray(c.operations) && c.operations.includes(capKey))))
    ) || null;
  }

  // Delegates WASM capability request canonicalization, path/query/header
  // encoding, origin verification, and request byte-budget enforcement to
  // `fetch-broker-wasm::broker_lower_transport_request` (Mode 1).
  function buildCanonicalCapRequest(capReq, route, signal) {
    const rawMethod = Number(capReq.method);
    const methodCode = (Number.isInteger(rawMethod) && rawMethod >= 0 && rawMethod < METHOD_NAMES.length)
      ? rawMethod
      : 99;
    const pathSegs = (capReq.path_segments || []).map((s) => String(s));
    const rawQueryPairs = Array.isArray(capReq.query_pairs) ? capReq.query_pairs : [];
    const headerPairs = (capReq.header_pairs || []).map(([k, v]) => [String(k), String(v)]);
    const routeQueryParams = Array.isArray(route && route.query_params) ? route.query_params : [];
    const hasBody = Boolean(capReq.has_body);
    const body = hasBody ? new Uint8Array(capReq.body_bytes || []) : new Uint8Array(0);
    const credentialsCode = Number(capReq.credentials) & 0xff;
    const rawOriginId = Number(capReq.origin_id);
    const capOriginId = (Number.isInteger(rawOriginId) && rawOriginId >= 0) ? rawOriginId : ORIGIN_NONE;
    const hasCapOriginStr = typeof capReq.origin === 'string' && capReq.origin.length > 0;
    const deferBudget = Boolean(getDeclaredCredentialHeaders(route));

    const w = new BW(256 + pathSegs.length * 32 + rawQueryPairs.length * 48 + headerPairs.length * 48);
    w.u8(1); // LOWER_MODE_WASM_CAP
    writeBrokerRouteMeta(w, route, deferBudget);
    w.u8(methodCode & 0xff);
    w.u32(capOriginId >>> 0);
    w.u8(hasCapOriginStr ? 1 : 0);
    if (hasCapOriginStr) w.str(capReq.origin);
    w.u8(credentialsCode);
    w.u8(hasBody ? 1 : 0);
    w.u32(body.byteLength >>> 0);
    w.u32(pathSegs.length);
    for (const seg of pathSegs) w.str(seg);
    w.u32(rawQueryPairs.length);
    for (const pair of rawQueryPairs) {
      w.str(String(pair && pair[0] !== undefined ? pair[0] : ''));
      const qv = pair ? pair[1] : null;
      if (qv === null || qv === undefined) {
        w.u8(0);
      } else {
        w.u8(1);
        w.str(String(qv));
      }
    }
    w.u32(headerPairs.length);
    for (const [hk, hv] of headerPairs) {
      w.str(hk);
      w.str(hv);
    }
    w.u32(routeQueryParams.length);
    for (const qSpec of routeQueryParams) {
      w.str(String(qSpec && qSpec.name !== undefined ? qSpec.name : ''));
      w.u8(qSpec && qSpec.required ? 1 : 0);
    }
    const res = callBrokerTransport('broker_lower_transport_request', w.out());
    return decodeLoweredTransportResult(res, body, signal, !deferBudget);
  }

  // Strictly enforces operator-approved manifest `source_digest` and `allowed_imports`
  // pins synchronously without network I/O. Injection-supplied `expectedDigest` or
  // `allowedImports` can NEVER override or widen manifest pins (fails closed on conflict
  // or missing required pin).
  function resolveAuthoritativeWasmSpec(bindingName, opName, capSpec) {
    const manifestCap = findApprovedManifestCap(bindingName, opName, bindingName || opName);
    const rawBytes = capSpec && capSpec.bytes;
    const inMemoryBytes = (rawBytes instanceof Uint8Array || rawBytes instanceof ArrayBuffer)
      ? rawBytes
      : null;
    const capUrl = (capSpec && (capSpec.url || capSpec.wasmUrl))
      || (typeof rawBytes === 'string' ? rawBytes : null);

    let expectedDigest = capSpec && capSpec.expectedDigest
      ? String(capSpec.expectedDigest).toLowerCase()
      : null;
    if (manifestCap && manifestCap.trust === 'confined_wasm' && !manifestCap.source_digest) {
      throw new Error('CAP_DIGEST_MISMATCH: missing required manifest source_digest pin for confined_wasm');
    }
    if (manifestCap && manifestCap.source_digest) {
      const pinnedDigest = String(manifestCap.source_digest).toLowerCase();
      if (expectedDigest && expectedDigest !== pinnedDigest) {
        throw new Error(`CAP_DIGEST_MISMATCH: injection expectedDigest (${expectedDigest}) conflicts with manifest pin (${pinnedDigest})`);
      }
      expectedDigest = pinnedDigest;
    }

    let allowedImports = capSpec ? capSpec.allowedImports : undefined;
    const hasManifestImportPin = Boolean(
      manifestCap && (
        manifestCap.trust === 'confined_wasm'
        || (Array.isArray(manifestCap.allowed_imports) && manifestCap.allowed_imports.length > 0)
      )
    );
    if (hasManifestImportPin) {
      const manifestImports = Array.isArray(manifestCap.allowed_imports) ? manifestCap.allowed_imports : [];
      const manifestAllowedSet = normalizeAllowedImports(manifestImports);
      if (capSpec && Array.isArray(capSpec.allowedImports)) {
        for (const imp of capSpec.allowedImports) {
          const s = String(imp);
          const dot = s.includes(':') ? s.replace(':', '.') : s;
          const colon = s.includes('.') ? s.replace('.', ':') : s;
          if (!manifestAllowedSet.has(s) && !manifestAllowedSet.has(dot) && !manifestAllowedSet.has(colon)) {
            throw new Error(`CAP_FORBIDDEN_IMPORT: injection allowedImports widens manifest pin (${s})`);
          }
        }
        allowedImports = capSpec.allowedImports;
      } else {
        allowedImports = manifestImports;
      }
    }

    const scopeKey = (manifestCap && manifestCap.binding) || bindingName || opName || '';
    const isConfinedWasm = !manifestCap
      || manifestCap.trust === 'confined_wasm'
      || (manifestCap.trust === 'direct_broker' && Boolean(expectedDigest));
    return {
      expectedDigest,
      allowedImports,
      hasManifestCap: Boolean(manifestCap),
      isConfinedWasm,
      capUrl: typeof capUrl === 'string' && capUrl ? capUrl : null,
      inMemoryBytes,
      cacheKey: `${scopeKey}:${expectedDigest || ''}:${Array.isArray(allowedImports) ? allowedImports.join(',') : 'default'}`,
    };
  }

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

