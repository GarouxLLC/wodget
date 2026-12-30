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
