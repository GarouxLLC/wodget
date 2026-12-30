  async function loadConfined(ef,bindingName,capSpec) {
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
    return compiled;
  }

  async function runWasmCapability(ef,bindingName,capSpec,route,ctrl) {
    const compiled=await loadConfined(ef,bindingName,capSpec);
    if (!compiled || stats.disposed || strictHydrationHold || isHydrationGateBlocked() ||
        brokerDisposed || ctrl.signal.aborted) return;
    const call=openRequest(ef,route,ctrl);
    if (!call) return;
    let cap;
    try {
      // Only the compiled module is cached. A late instance still owns disposal.
      const instance=await WebAssembly.instantiate(compiled.mod,makeWasiImports(()=>cap?.memory,compiled.allowedSet));
      cap=instance.exports;
      if (!call.live()) return stopRequest(call);
      const plan=startWasmCall(call,cap,bindingName,capSpec,call.live);
      if (plan) await dispatchConfined(call,cap,plan);
    } catch (err) {
      requestException(call,err);
    } finally {
      try {cap?.cap_dispose?.();} catch {}
    }
  }

  async function dispatchConfined(call,cap,{capReq,isActorStream,usesStreamTransport}) {
    const {ef,route,ctrl,opened}=call;
    const request=browserRequest(ef,route,ctrl,opened);
    try {
      const canonical=buildCanonicalCapRequest(capReq,route,request.signal);
      if (canonical.invalidReason) {
        const code=canonical.errorCode || (canonical.invalidReason.startsWith('missing required query parameter')?'protocol':'denied');
        return stopRequest(call,code,canonical.invalidReason,true);
      }
      const preparation=prepareRequest(call,request,canonical);
      if (!preparation) return;
      const prepared=await preparation;
      const resp=await sendRequest(call,request,canonical,prepared);
      if (!call.live()) return stopRequest(call);
      const head=responseBudget(call,resp);
      if (!head.ok) return await rejectBody(call,resp,'budget',head.reason);
      if (isActorStream && resp.ok) return await readStream(call,resp,head,confinedPackets(call,cap,head));

      const chunkOnly=usesStreamTransport && typeof cap.cap_on_response!=='function';
      if (!resp.ok) {
        if (isActorStream && !call.neutral) return failHttp(call,resp);
        if (chunkOnly) {
          if (call.neutral) return await rejectBody(call,resp,'protocol',
            'stream capability missing cap_on_response for non-2xx neutral receipt');
          try {await resp.body?.cancel();} catch {}
          if (!call.live()) return stopRequest(call);
          return failHttp(call,resp);
        }
      }
      const bytes=await readResponse(call,resp,head,usesStreamTransport);
      if (!call.live()) return stopRequest(call);
      const completion=chunkOnly?bufferConfined(call,cap,head,bytes):resumeConfined(call,cap,resp,bytes);
      if (completion) await finishConfined(call,resp,bytes,completion,isActorStream);
    } finally {
      request.close();
    }
  }

  function confinedFailure(call,bytes) {
    const failure=decodeStrictCapFailure(bytes);
    if (!failure.ok) return stopRequest(call,'protocol','malformed capability failure payload');
    return {kind:'failed',payload:failure.code,message:failure.message};
  }

  function resumeConfined(call,cap,resp,bytes) {
    const headers=stageCapResponseHeaders(cap,resp,call.route);
    if (!headers.ok) return stopRequest(call,headers.code || 'protocol',
      headers.reason || `cap_set_response_headers failed (rc=${headers.rc})`);
    const {rc,out}=callCapWasm2(cap,'cap_on_response',resp.status,bytes);
    if (rc===2) return {kind:'ok',payload:decodeUtf8Strict(out,'WASM capability output')};
    if (rc===3) return confinedFailure(call,out);
    return stopRequest(call,rc===ERR_LIMIT_EXCEEDED?'budget':'protocol',`cap_on_response unexpected rc=${rc}`);
  }

  async function finishConfined(call,resp,bytes,completion,streamFailure) {
    const {kind,payload,message}=completion;
    const detail=message || `HTTP ${resp.status}`;
    if (call.neutral) {
      // Observe the actual synchronous capability result before deciding
      // whether the response can authorize delivery.
      const receipt=await decideResponse(call.ef,call.route,resp,bytes,kind,payload);
      const expectValue=!streamFailure && kind==='ok';
      if (!acceptResponse(call,receipt,expectValue?'ok':null,detail)) return;
      if (!isValidJsonText(payload)) return stopRequest(call,'protocol','neutral response completion is not valid JSON');
    } else if (kind==='failed') return failHttp(call,resp,payload,detail);
    returnRequest(call,payload);
  }
