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
