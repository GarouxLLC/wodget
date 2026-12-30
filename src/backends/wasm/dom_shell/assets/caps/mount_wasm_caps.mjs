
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

  // ---- Provider Kind 1: Injected WASM Capability (State-Machine ABI v1) ----
  async function runWasmCapability(ef, bindingName, capSpec, route, ctrl) {
    const actorId = (ef.actor ?? 0) + 1;
    const isMutation = ef.opKind === 1 || Boolean(route && route.kind === 'mutation');

    let compiled = null;
    try {
      const preloaded = preloadedWasmCaps.get(capSpec);
      if (preloaded && !preloaded.ok) {
        throw new Error(preloaded.error);
      }
      const resolved = resolveAuthoritativeWasmSpec(bindingName, ef.op, capSpec);
      if (preloaded && preloaded.ok && preloaded.cacheKey === resolved.cacheKey && preloaded.url === resolved.capUrl) {
        compiled = preloaded.compiled;
      } else if (resolved.capUrl) {
        throw new Error(`CAP_NOT_PRELOADED: URL-backed WASM capability for ${bindingName || ef.op} was not preloaded before actor_mount`);
      } else if (resolved.inMemoryBytes) {
        const cached = compiledWasmCaps.get(capSpec);
        if (cached && cached.cacheKey === resolved.cacheKey) {
          compiled = cached.compiled;
        } else {
          compiled = await verifyWasmCapability({
            kind: 'wasm',
            bytes: resolved.inMemoryBytes,
            expectedDigest: resolved.expectedDigest,
            allowedImports: resolved.allowedImports,
          });
          brokerAdmitCapabilityPin(resolved, compiled);
          compiledWasmCaps.set(capSpec, { cacheKey: resolved.cacheKey, compiled });
        }
      } else {
        throw new Error('CAP_INVALID_BYTES: missing wasm bytes');
      }
    } catch (err) {
      const msg = String(err && err.message || err);
      stats.blockedAttacks += 1;
      if (msg.includes('CAP_DIGEST_MISMATCH')) stats.digestRejections += 1;
      if (msg.includes('CAP_FORBIDDEN_IMPORT')) stats.importRejections += 1;
      deliverError(ef.id, 'denied', msg);
      return;
    }

    if (stats.disposed || strictHydrationHold || isHydrationGateBlocked() || brokerDisposed || ctrl.signal.aborted) return;

    const grantEntry = findActorGrant(actorId, ef.op, route);
    const opened = grantEntry ? brokerOpenCall(actorId, grantEntry) : null;
    if (route && (!opened || !opened.ok)) {
      stats.blockedAttacks += 1;
      deliverError(ef.id, 'denied', 'broker Call denied');
      return;
    }
    if (opened && opened.ok) {
      liveBrokerCalls.set(ef.id, { opened, cancelled: false });
    }
    const effectStillLive = () => (opened ? isEffectLive(ef.id, ctrl) : (!stats.disposed && !strictHydrationHold && !isHydrationGateBlocked() && !brokerDisposed && !ctrl.signal.aborted));

    // One invocation owns one instance, even across stream reads and errors.
    const call = {ef, route, ctrl, opened, isMutation, dispatched:false, refused:false};
    let capMem = null;
    let capEx = null;
    try {
      const inst = await WebAssembly.instantiate(
        compiled.mod,
        makeWasiImports(() => capMem, compiled.allowedSet),
      );
      // The finally block owns even an instance that completed after abort.
      capEx = inst.exports;
      capMem = capEx.memory;
      if (!effectStillLive()) {
        cancelBrokerEffect(ef.id);
        return;
      }
      const plan = startWasmCall(call, capEx, bindingName, capSpec, effectStillLive);
      if (plan) await dispatchWasmCall(call, capEx, plan);
    } catch (err) {
      const wasLive = effectStillLive();
      cancelBrokerEffect(ef.id);
      if (!wasLive) return;
      const msg = String(err && err.message || err);
      const isBudget = (err && err.code === 'budget')
        || msg.includes('CAP_INPUT_BUDGET_EXCEEDED')
        || msg.includes('RESPONSE_BUDGET_EXCEEDED')
        || msg.includes('REQUEST_BUDGET_EXCEEDED')
        || msg.includes('STREAM_STAGING_EXCEEDED')
        || msg.includes('STREAM_CHUNKS_EXCEEDED');
      const isProtocol = (err && err.code === 'protocol')
        || msg.includes('INVALID_UTF8_RESPONSE');
      const {dispatched, refused} = call;
      const code = (isMutation && dispatched && !refused)
        ? 'unknown_completion'
        : (isBudget ? 'budget' : (isProtocol ? 'protocol' : 'unavailable'));
      deliverError(ef.id, code, msg);
    } finally {
      if (capEx && typeof capEx.cap_dispose === 'function') {
        try { capEx.cap_dispose(); } catch {}
      }
    }
  }

  function startWasmCall(call, capEx, bindingName, capSpec, effectStillLive) {
    const {ef, route, opened} = call;
    if ((capEx.cap_abi_version() >>> 0) !== 1) {
      cancelBrokerEffect(ef.id);
      deliverError(ef.id, 'protocol', 'WASM capability ABI version mismatch');
      return;
    }
    const isActorStream = ef.opKind === 2;
    const usesStreamTransport = isActorStream
      || Boolean(route && (route.ndjson || route.stream_limits))
      || Boolean(capSpec.stream);
    if (isActorStream && typeof capEx.cap_on_chunk !== 'function') {
      cancelBrokerEffect(ef.id);
      deliverError(ef.id, 'protocol', 'stream operation requires cap_on_chunk export');
      return;
    }
    if (!isActorStream && usesStreamTransport
      && typeof capEx.cap_on_response !== 'function'
      && typeof capEx.cap_on_chunk !== 'function') {
      cancelBrokerEffect(ef.id);
      deliverError(ef.id, 'protocol', 'streaming transport operation requires cap_on_response or cap_on_chunk export');
      return;
    }

    const planBytes = encodePlanBytes(capSpec.plan);
    if (planBytes) {
      const initRes = callWasm(capEx, 'cap', 'cap_init_plan', planBytes);
      if (initRes.rc !== 0) {
        cancelBrokerEffect(ef.id);
        const code = initRes.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol';
        deliverError(ef.id, code, `cap_init_plan failed (rc=${initRes.rc})`);
        return;
      }
    }

    const opId = typeof capSpec.opId === 'number'
      ? capSpec.opId
      : (capSpec.opIds && typeof capSpec.opIds[ef.op] === 'number' ? capSpec.opIds[ef.op] : 0);
    const argBytes = enc.encode(ef.body || '{}');
    const startRes = callCapWasm2(capEx, 'cap_start', opId, argBytes);

    if (startRes.rc === 2) {
      const outText = decodeUtf8Strict(startRes.out, 'WASM capability output');
      if (!effectStillLive()) {
        cancelBrokerEffect(ef.id);
        return;
      }
      if (opened) {
        const retObs = brokerReturn(opened, [{ tag: 0 }]);
        liveBrokerCalls.delete(ef.id);
        if (retObs.obs.t !== 5) {
          stats.blockedAttacks += 1;
          deliverError(ef.id, 'denied', 'broker Return denied');
          return;
        }
      }
      stats.wasmCapCalls += 1;
      deliverJson(ef.id, outText);
      return;
    }
    if (startRes.rc === 3) {
      cancelBrokerEffect(ef.id);
      const decoded = decodeStrictCapFailure(startRes.out);
      if (!decoded.ok) {
        deliverError(ef.id, 'protocol', 'malformed capability failure payload');
        return;
      }
      deliverError(ef.id, decoded.code, decoded.message || 'wasm capability error');
      return;
    }
    if (startRes.rc !== 1) {
      cancelBrokerEffect(ef.id);
      const code = startRes.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol';
      deliverError(ef.id, code, `cap_start unexpected rc=${startRes.rc}`);
      return;
    }

    if (!opened || (route && route.local_only)) {
      cancelBrokerEffect(ef.id);
      stats.blockedAttacks += 1;
      deliverError(
        ef.id,
        'denied',
        route && route.local_only
          ? `local-only capability ${bindingName || ef.op} has no transport authority`
          : `no broker route for WASM capability ${bindingName || ef.op}`,
      );
      return;
    }
    let capReq;
    try {
      capReq = JSON.parse(decodeUtf8Strict(startRes.out, 'WASM capability request'));
    } catch (parseErr) {
      cancelBrokerEffect(ef.id);
      deliverError(
        ef.id,
        'protocol',
        `malformed WASM capability request JSON: ${String(parseErr && parseErr.message || parseErr)}`,
      );
      return;
    }
    if (!capReq || typeof capReq !== 'object' || Array.isArray(capReq)) {
      cancelBrokerEffect(ef.id);
      deliverError(ef.id, 'protocol', 'WASM capability request must be a JSON object');
      return;
    }
    return {capReq, isActorStream, usesStreamTransport};
  }

  async function dispatchWasmCall(call, capEx, {capReq, isActorStream, usesStreamTransport}) {
    const {ef, route, ctrl, opened, isMutation} = call;
    const request = browserRequest(ef, route, ctrl, opened);
    try {
      const canonical = buildCanonicalCapRequest(capReq, route, request.signal);
      if (canonical.invalidReason) {
        cancelBrokerEffect(ef.id);
        stats.blockedAttacks += 1;
        const errCode = canonical.errorCode || (canonical.invalidReason.startsWith('missing required query parameter')
          ? 'protocol'
          : 'denied');
        deliverError(ef.id, errCode, canonical.invalidReason);
        return;
      }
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
        deliverError(ef.id, 'budget', 'REQUEST_BUDGET_EXCEEDED: WASM capability request exceeds route request_bytes');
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
        deliverError(ef.id, 'denied', 'broker denied WASM capability request');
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
        deliverError(ef.id, 'denied', 'broker denied WASM capability request');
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
      const neutralEval = hasNeutralEvaluator(route);
      request.dispatch(canonical);
      call.dispatched = true;
      const resp = await baseFetch(canonical.url, outboundInit);
      if (!isEffectLive(ef.id, ctrl)) {
        cancelBrokerEffect(ef.id);
        return;
      }
      const limits = wasmResponseLimits(route, usesStreamTransport);
      const hdrBudget = measureResponseHeaders(resp, route, limits.maxRespBytes);
      if (!hdrBudget.ok) {
        try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, isMutation ? 'unknown_completion' : 'budget', hdrBudget.reason);
        return;
      }
      const remainingBodyBytes = hdrBudget.remainingBodyBytes;
      const response = {resp, neutralEval, remainingBodyBytes, ...limits};
      if (isActorStream) {
        await runWasmStream(call, capEx, response);
      } else {
        await runWasmSingle(call, capEx, response, usesStreamTransport);
      }
    } finally {
      request.close();
    }
  }

  function wasmResponseLimits(route, streaming) {
    const streamLimits = streaming && route ? route.stream_limits : null;
    const limit = n => typeof n === 'number' && n > 0 ? n : null;
    const routeRespLimit = getRouteResponseLimit(route);
    const maxRespBytes = (streamLimits && streamLimits.max_bytes > 0)
      ? (routeRespLimit !== null ? Math.min(routeRespLimit, streamLimits.max_bytes) : streamLimits.max_bytes)
      : routeRespLimit;
    return {streamLimits, maxRespBytes,
      maxChunks:limit(streamLimits?.max_chunks), maxChunkBytes:limit(streamLimits?.max_chunk_bytes),
      stagingBytes:limit(streamLimits?.staging_bytes), maxStreamItems:limit(streamLimits?.max_items)};
  }

  async function runWasmStream(call, capEx, response) {
    const {ef, ctrl, route, isMutation, opened} = call;
    const {resp, neutralEval, maxStreamItems} = response;
    if (!resp.ok) return handleWasmStreamError(call, capEx, response);
    if (neutralEval) {
      const streamStart = evaluateNeutralStreamStart(route, resp, ef);
      if (!streamStart.matched) {
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', streamStart.reason);
        return;
      }
    }
    const empty = new Uint8Array(0);
    const needsRawStreamBytes = neutralEval
      && route.neutral_responses.some((r) => Boolean(r && typeof r.body_sha256 === 'string'));
    const rawStreamChunks = needsRawStreamBytes ? [] : null;
    let emittedItems = 0;
    const drainChunk = (chunkBytes, isEof) => {
      let first = true;
      while (true) {
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          return 'cancelled';
        }
        const res = callCapChunk(capEx, first ? chunkBytes : empty, isEof);
        first = false;
        if (res.rc === 4) {
          emittedItems += 1;
          if (maxStreamItems !== null && emittedItems > maxStreamItems) {
            cancelBrokerEffect(ef.id);
            deliverError(ef.id, isMutation ? 'unknown_completion' : 'budget', `STREAM_ITEMS_EXCEEDED: stream exceeded ${maxStreamItems} items`);
            return 'error';
          }
          const itemText = decodeUtf8Strict(res.out, 'WASM capability stream item');
          if (!isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            return 'cancelled';
          }
          const delObs = brokerDeliver(opened, [{ tag: 0 }]);
          if (delObs.obs.t !== 6) {
            cancelBrokerEffect(ef.id);
            stats.blockedAttacks += 1;
            deliverError(ef.id, 'denied', 'broker Deliver denied');
            return 'error';
          }
          stats.streamItems += 1;
          deliverJson(ef.id, itemText);
          continue;
        }
        if (res.rc === 0) return 'more';
        if (res.rc === 2) return 'eof';
        if (res.rc === 3) {
          cancelBrokerEffect(ef.id);
          const decoded = decodeStrictCapFailure(res.out);
          if (!decoded.ok) {
            deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', 'malformed capability failure payload');
            return 'error';
          }
          deliverError(ef.id, isMutation ? 'unknown_completion' : decoded.code, decoded.message || 'stream error');
          return 'error';
        }
        cancelBrokerEffect(ef.id);
        const code = isMutation
          ? 'unknown_completion'
          : (res.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol');
        deliverError(ef.id, code, `cap_on_chunk unexpected rc=${res.rc}`);
        return 'error';
      }
    };
    const input = {drainChunk, empty, rawStreamChunks};
    const outcome = await readWasmStream(call, response, input);
    if (!outcome) return;
    const {streamBytes, streamOutcome, readerDone} = outcome;
    if (streamOutcome === 'error' || streamOutcome === 'cancelled') return;
    if (!isEffectLive(ef.id, ctrl)) { cancelBrokerEffect(ef.id); return; }
    if (!readerDone || streamOutcome !== 'eof') {
      cancelBrokerEffect(ef.id);
      deliverError(
        ef.id,
        isMutation ? 'unknown_completion' : 'protocol',
        !readerDone
          ? 'capability ended stream before browser EOF with unread bytes remaining'
          : 'stream ended without capability completion',
      );
      return;
    }
    if (neutralEval) {
      const allStreamBytes = rawStreamChunks
        ? concatByteChunks(rawStreamChunks, streamBytes)
        : empty;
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
    stats.wasmCapCalls += 1;
    completeStream(ef.id);
  }

  async function handleWasmStreamError(call, capEx, response) {
    const {ef, ctrl, route, isMutation} = call;
    const {resp, neutralEval, streamLimits, remainingBodyBytes, maxRespBytes} = response;
    if (neutralEval) {
      if (typeof capEx.cap_on_response !== 'function') {
        try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
        cancelBrokerEffect(ef.id);
        deliverError(
          ef.id,
          isMutation ? 'unknown_completion' : 'protocol',
          'stream capability missing cap_on_response for non-2xx neutral receipt',
        );
        return;
      }
      const errRead = await readBoundedStreamBytes(
        resp,
        remainingBodyBytes,
        streamLimits,
        () => isEffectLive(ef.id, ctrl),
        maxRespBytes,
      );
      if (errRead.cancelled || !isEffectLive(ef.id, ctrl)) {
        cancelBrokerEffect(ef.id);
        return;
      }
      const errBuf = errRead.bytes;
      let compKind;
      let compPayload;
      let errMessage = `HTTP ${resp.status}`;
      const errHdrStage = stageCapResponseHeaders(capEx, resp, route);
      if (!errHdrStage.ok) {
        cancelBrokerEffect(ef.id);
        deliverError(
          ef.id,
          isMutation ? 'unknown_completion' : (errHdrStage.code || 'protocol'),
          errHdrStage.reason || `cap_set_response_headers failed (rc=${errHdrStage.rc})`,
        );
        return;
      }
      const onErrResp = callCapWasm2(capEx, 'cap_on_response', resp.status, errBuf);
      if (onErrResp.rc === 3) {
        const decoded = decodeStrictCapFailure(onErrResp.out);
        if (!decoded.ok) {
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', 'malformed capability failure payload');
          return;
        }
        compKind = 'failed';
        compPayload = decoded.code;
        errMessage = decoded.message || `HTTP ${resp.status}`;
      } else if (onErrResp.rc === 2) {
        compKind = 'ok';
        compPayload = decodeUtf8Strict(onErrResp.out, 'WASM capability output');
      } else {
        cancelBrokerEffect(ef.id);
        const code = isMutation
          ? 'unknown_completion'
          : (onErrResp.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol');
        deliverError(ef.id, code, `cap_on_response unexpected rc=${onErrResp.rc}`);
        return;
      }
      const receipt=await decideResponse(ef,route,resp,errBuf,compKind,compPayload);
      if(!isEffectLive(ef.id,ctrl)){cancelBrokerEffect(ef.id);return;}
      cancelBrokerEffect(ef.id);
      reportResponseFailure(ef,route,receipt,errMessage);
      return;
    }
    cancelBrokerEffect(ef.id);
    const refusalCode = httpRefusalCode(resp.status);
    call.refused = Boolean(refusalCode);
    if(call.refused && Object.hasOwn(ef,'refused'))ef.refused(1);
    deliverError(ef.id, refusalCode || 'unavailable', `HTTP ${resp.status}`);
    return;
  }

  // Transport EOF and capability EOF are independent. Once the capability
  // ends, keep accounting for empty packets but never call it a second time.
  async function readWasmStream(call, response, {drainChunk, empty, rawStreamChunks}) {
    const {ef, ctrl, isMutation} = call;
    const {resp, maxChunks, maxChunkBytes, stagingBytes, maxRespBytes, remainingBodyBytes} = response;
    const reader = resp.body && typeof resp.body.getReader === 'function' ? resp.body.getReader() : null;
    const trailing = 'capability ended stream before browser EOF with unread bytes remaining';
    const chunksExceeded = `STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`;
    let receivedChunks = 0, streamBytes = 0;
    let streamOutcome = 'more';
    let readerDone = false;

    let cancelled = false;
    async function cancelUnread() {
      if (!reader || readerDone || cancelled) return;
      cancelled = true;
      try { await reader.cancel(); } catch {}
    }
    async function stop(code, detail) {
      await cancelUnread();
      if (!code) return; // The capability already handled this failure.
      cancelBrokerEffect(ef.id);
      if (detail) deliverError(ef.id, isMutation ? 'unknown_completion' : code, detail);
    }
    try {
      while (!readerDone) {
        const packet = reader ? await reader.read()
          : {done:false, value:await readBoundedResponseBytes(resp, remainingBodyBytes)};
        if (!isEffectLive(ef.id, ctrl)) return await stop('cancelled');
        if (packet.done) {
          readerDone = true;
          break;
        }
        // An arrayBuffer response has one complete packet, including EOF.
        readerDone = !reader;
        const value = packet.value;
        if (value == null && streamOutcome !== 'eof') continue;
        const bytes = value instanceof Uint8Array ? value : new Uint8Array(value ?? 0);
        if (!bytes.length) {
          if (reader && maxChunks !== null && ++receivedChunks > maxChunks)
            return await stop('budget', chunksExceeded);
          continue;
        }
        if (streamOutcome === 'eof') return await stop('protocol', trailing);
        if (stagingBytes !== null && bytes.length > stagingBytes)
          return await stop('budget', `STREAM_STAGING_EXCEEDED: native chunk ${bytes.length} exceeded ${stagingBytes} staging_bytes`);
        streamBytes += bytes.length;
        if (remainingBodyBytes !== null && streamBytes > remainingBodyBytes)
          return await stop('budget', `RESPONSE_BUDGET_EXCEEDED: stream exceeded ${maxRespBytes} bytes`);
        if (rawStreamChunks) rawStreamChunks.push(reader ? bytes.slice() : bytes);
        const size = maxChunkBytes ?? bytes.length;
        for (let off = 0; off < bytes.length; off += size) {
          if (maxChunks !== null && ++receivedChunks > maxChunks)
            return await stop('budget', chunksExceeded);
          const end = Math.min(off + size, bytes.length);
          const slice = off === 0 && end === bytes.length ? bytes : bytes.subarray(off, end);
          streamOutcome = drainChunk(slice, readerDone && end === bytes.length ? 1 : 0);
          if (streamOutcome === 'more') continue;
          if (streamOutcome !== 'eof') return await stop();
          if (end < bytes.length) return await stop('protocol', trailing);
          break;
        }
      }
      if (streamOutcome === 'more') streamOutcome = drainChunk(empty, 1);
      return {streamBytes, streamOutcome, readerDone};
    } catch (err) {
      await cancelUnread();
      throw err;
    } finally {
      if (reader) { try { reader.releaseLock(); } catch {} }
    }
  }

  // A streaming transport can back a single-result actor operation.
  // Buffer through EOF before giving the actor any result in that case.
  async function runWasmSingle(call, capEx, response, usesStreamTransport) {
    const {ef, ctrl, isMutation} = call;
    const {resp, neutralEval, streamLimits, maxRespBytes, remainingBodyBytes} = response;
    let rawBuf;
    if (usesStreamTransport) {
      const hasCapOnResponse = typeof capEx.cap_on_response === 'function';
      if (!resp.ok && !hasCapOnResponse) {
        try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
        cancelBrokerEffect(ef.id);
        if (neutralEval) {
          deliverError(
            ef.id,
            isMutation ? 'unknown_completion' : 'protocol',
            'stream capability missing cap_on_response for non-2xx neutral receipt',
          );
          return;
        }
        const refusalCode = httpRefusalCode(resp.status);
        call.refused = Boolean(refusalCode);
        if(call.refused && Object.hasOwn(ef,'refused'))ef.refused(1);
        deliverError(
          ef.id,
          (isMutation && !call.refused) ? 'unknown_completion' : (refusalCode || 'unavailable'),
          `HTTP ${resp.status}`,
        );
        return;
      }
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
      const fullBytes = streamRead.bytes;
      if (!hasCapOnResponse) return finishWasmChunks(call, capEx, response, fullBytes);
      rawBuf = fullBytes;
    } else {
      rawBuf = await readBoundedResponseBytes(resp, remainingBodyBytes);
      if (!isEffectLive(ef.id, ctrl)) {
        cancelBrokerEffect(ef.id);
        return;
      }
    }
    return finishWasmResponse(call, capEx, response, rawBuf);
  }

  async function finishWasmChunks(call, capEx, response, fullBytes) {
    const {ef, ctrl, route, opened, isMutation} = call;
    const {resp, neutralEval, maxChunkBytes, maxStreamItems} = response;
    const empty = new Uint8Array(0);
    const collectedItems = [];
    let chunkCapFailure = null;
    const drainBufferedChunk = (chunkBytes, isEof) => {
      let first = true;
      while (true) {
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          return 'cancelled';
        }
        const res = callCapChunk(capEx, first ? chunkBytes : empty, isEof);
        first = false;
        if (res.rc === 4) {
          collectedItems.push(decodeUtf8Strict(res.out, 'WASM capability stream item'));
          if (maxStreamItems !== null && collectedItems.length > maxStreamItems) {
            cancelBrokerEffect(ef.id);
            deliverError(ef.id, isMutation ? 'unknown_completion' : 'budget', `STREAM_ITEMS_EXCEEDED: stream exceeded ${maxStreamItems} items`);
            return 'error';
          }
          continue;
        }
        if (res.rc === 0) return 'more';
        if (res.rc === 2) return 'eof';
        if (res.rc === 3) {
          const decoded = decodeStrictCapFailure(res.out);
          if (!decoded.ok) {
            cancelBrokerEffect(ef.id);
            deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', 'malformed capability failure payload');
            return 'error';
          }
          chunkCapFailure = decoded;
          return 'cap_error';
        }
        cancelBrokerEffect(ef.id);
        const code = isMutation
          ? 'unknown_completion'
          : (res.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol');
        deliverError(ef.id, code, `cap_on_chunk unexpected rc=${res.rc}`);
        return 'error';
      }
    };
    let chunkOutcome = 'more';
    if (fullBytes.byteLength === 0) {
      chunkOutcome = drainBufferedChunk(empty, 1);
    } else {
      const sliceSize = maxChunkBytes !== null ? maxChunkBytes : fullBytes.byteLength;
      for (let off = 0; off < fullBytes.byteLength; off += sliceSize) {
        const nextOff = Math.min(off + sliceSize, fullBytes.byteLength);
        const isLastSlice = nextOff === fullBytes.byteLength;
        const slice = (off === 0 && isLastSlice)
          ? fullBytes
          : fullBytes.subarray(off, nextOff);
        chunkOutcome = drainBufferedChunk(slice, 0);
        if (chunkOutcome !== 'more') {
          if (chunkOutcome === 'eof' && !isLastSlice) {
            cancelBrokerEffect(ef.id);
            deliverError(
              ef.id,
              isMutation ? 'unknown_completion' : 'protocol',
              'capability ended stream before browser EOF with unread bytes remaining',
            );
            return;
          }
          break;
        }
      }
      if (chunkOutcome === 'more') {
        chunkOutcome = drainBufferedChunk(empty, 1);
      }
    }
    if (chunkOutcome === 'error' || chunkOutcome === 'cancelled') return;
    if (chunkOutcome === 'cap_error' && chunkCapFailure) {
      const capCode = chunkCapFailure.code;
      const capMessage = chunkCapFailure.message || `HTTP ${resp.status}`;
      if (neutralEval) {
        const receipt=await decideResponse(ef,route,resp,fullBytes,'failed',capCode);
        if(!isEffectLive(ef.id,ctrl)){cancelBrokerEffect(ef.id);return;}
        cancelBrokerEffect(ef.id);
        reportResponseFailure(ef,route,receipt,capMessage);
        return;
      }
      cancelBrokerEffect(ef.id);
      deliverError(ef.id, isMutation ? 'unknown_completion' : capCode, capMessage);
      return;
    }
    if (chunkOutcome !== 'eof') {
      cancelBrokerEffect(ef.id);
      deliverError(
        ef.id,
        isMutation ? 'unknown_completion' : 'protocol',
        'stream ended without capability completion',
      );
      return;
    }
    if (collectedItems.length !== 1) {
      cancelBrokerEffect(ef.id);
      deliverError(
        ef.id,
        isMutation ? 'unknown_completion' : 'protocol',
        `single-result streaming transport decoded ${collectedItems.length} items (expected 1)`,
      );
      return;
    }
    const singlePayload = collectedItems[0];
    if (neutralEval) {
      const receipt=await decideResponse(ef,route,resp,fullBytes,'ok',singlePayload);
      if(!isEffectLive(ef.id,ctrl)){cancelBrokerEffect(ef.id);return;}
      if(!acceptResponse(ef,route,receipt,'ok'))return;
      call.refused=receipt.refused;
      if(!isValidJsonText(singlePayload)){
        cancelBrokerEffect(ef.id);
        deliverError(ef.id,isMutation && !call.refused?'unknown_completion':'protocol','neutral response completion is not valid JSON');
        return;
      }
    }
    if (!isEffectLive(ef.id, ctrl)) {
      cancelBrokerEffect(ef.id);
      return;
    }
    const retObs = brokerReturn(opened, [{ tag: 0 }]);
    liveBrokerCalls.delete(ef.id);
    if (retObs.obs.t !== 5) {
      stats.blockedAttacks += 1;
      deliverError(ef.id, isMutation && !call.refused ? 'unknown_completion' : 'denied', 'broker Return denied');
      return;
    }
    stats.wasmCapCalls += 1;
    deliverJson(ef.id, singlePayload);
  }

  async function finishWasmResponse(call, capEx, response, rawBuf) {
    const {ef, ctrl, route, opened, isMutation} = call;
    const {resp, neutralEval} = response;
    // Always run `cap_on_response` FIRST to extract the capability's actual
    // typed completion (`ok` + payload or `failed` + code), then evaluate BOTH
    // HTTP evidence and typed completion against `route.neutral_responses`.
    const hdrStage = stageCapResponseHeaders(capEx, resp, route);
    if (!hdrStage.ok) {
      cancelBrokerEffect(ef.id);
      deliverError(
        ef.id,
        isMutation ? 'unknown_completion' : (hdrStage.code || 'protocol'),
        hdrStage.reason || `cap_set_response_headers failed (rc=${hdrStage.rc})`,
      );
      return;
    }
    const onResp = callCapWasm2(capEx, 'cap_on_response', resp.status, rawBuf);
    if (onResp.rc === 2) {
      const outText = decodeUtf8Strict(onResp.out, 'WASM capability output');
      if (neutralEval) {
        const receipt=await decideResponse(ef,route,resp,rawBuf,'ok',outText);
        if(!isEffectLive(ef.id,ctrl)){cancelBrokerEffect(ef.id);return;}
        if(!acceptResponse(ef,route,receipt,'ok'))return;
        call.refused=receipt.refused;
        if(!isValidJsonText(outText)){
          cancelBrokerEffect(ef.id);
          deliverError(ef.id,isMutation && !call.refused?'unknown_completion':'protocol','neutral response completion is not valid JSON');
          return;
        }
      }
      if (!isEffectLive(ef.id, ctrl)) {
        cancelBrokerEffect(ef.id);
        return;
      }
      const retObs = brokerReturn(opened, [{ tag: 0 }]);
      liveBrokerCalls.delete(ef.id);
      if (retObs.obs.t !== 5) {
        stats.blockedAttacks += 1;
        deliverError(ef.id, isMutation && !call.refused ? 'unknown_completion' : 'denied', 'broker Return denied');
        return;
      }
      stats.wasmCapCalls += 1;
      deliverJson(ef.id, outText);
    } else if (onResp.rc === 3) {
      const decoded = decodeStrictCapFailure(onResp.out);
      if (!decoded.ok) {
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', 'malformed capability failure payload');
        return;
      }
      const capCode = decoded.code;
      const capMessage = decoded.message || `HTTP ${resp.status}`;
      if (neutralEval) {
        const receipt=await decideResponse(ef,route,resp,rawBuf,'failed',capCode);
        if(!isEffectLive(ef.id,ctrl)){cancelBrokerEffect(ef.id);return;}
        cancelBrokerEffect(ef.id);
        reportResponseFailure(ef,route,receipt,capMessage);
        return;
      } else {
        cancelBrokerEffect(ef.id);
        const refusalCode = httpRefusalCode(resp.status);
        call.refused = Boolean(refusalCode);
        if(call.refused && Object.hasOwn(ef,'refused'))ef.refused(1);
        const code = (isMutation && !call.refused)
          ? 'unknown_completion'
          : (capCode || refusalCode || 'unavailable');
        deliverError(ef.id, code, capMessage);
      }
    } else {
      cancelBrokerEffect(ef.id);
      const code = isMutation && !call.refused
        ? 'unknown_completion'
        : (onResp.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol');
      deliverError(ef.id, code, `cap_on_response unexpected rc=${onResp.rc}`);
    }
  }
