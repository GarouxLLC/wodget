
  function brokerCheckData(atoms) {
    const w = new BW(64 + atoms.length * 2);
    w.u32(DATA_CHECK_LIMIT);
    w.atoms(atoms);
    const r = callWasm(brokerEx, 'broker', 'broker_check_data', w.out());
    return r.rc === 1;
  }

  // ---- Provider Kind 2: Injected JS Capability (Broker-Mediated + Data-Only) ----
  async function runJsCapability(ef, bindingName, capSpec, route, ctrl) {
    const actorId = (ef.actor ?? 0) + 1;
    const isMutation = ef.opKind === 1 || Boolean(route && route.kind === 'mutation');
    let dispatched = false;
    let refused = false;

    if (typeof capSpec.create !== 'function') {
      deliverError(ef.id, 'protocol', 'JS capability missing create(ctx)');
      return;
    }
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

    let decodedArg = {};
    try { decodedArg = JSON.parse(ef.body || '{}'); } catch {}
    const frozenArg = deepFreeze(decodedArg);

    const neutralEval = hasNeutralEvaluator(route);
    let lastNeutralEval = null;
    let evalFailure = null;
    let budgetFailure = null;
    let credFailure = null;
    let protocolFailure = null;
    let brokerDenied = null;
    let requestBudgetDenied = null;
    const mediatedFetch = async (reqOrUrl, maybeInit) => {
      const priorFailure = brokerDenied
        || requestBudgetDenied
        || credFailure
        || budgetFailure
        || protocolFailure
        || evalFailure;
      if (priorFailure) {
        throw new Error(priorFailure.message);
      }
      if (!opened || (route && route.local_only)) {
        stats.blockedAttacks += 1;
        const msg = route && route.local_only
          ? 'WASM_BROKER_DENIED: local-only capability has no transport authority'
          : 'WASM_BROKER_DENIED: no declared route for JS capability';
        if (!brokerDenied) {
          brokerDenied = { code: 'denied', message: msg };
        }
        throw new Error(msg);
      }
      if (!isEffectLive(ef.id, ctrl)) {
        cancelBrokerEffect(ef.id);
        throw new Error('EFFECT_CANCELLED');
      }
      const isObj = reqOrUrl && typeof reqOrUrl === 'object';
      const urlStr = isObj ? String(reqOrUrl.url || '') : String(reqOrUrl || '');
      const initObj = isObj ? reqOrUrl : (maybeInit || {});
      const methodStr = String(initObj.method || (route ? METHOD_NAMES[route.plan.method] : 'POST')).toUpperCase();
      const hasBody = methodStr !== 'GET' && initObj.body !== undefined && initObj.body !== null;
      const bodyStr = hasBody ? (typeof initObj.body === 'string' ? initObj.body : JSON.stringify(initObj.body)) : '';
      const bodyBytes = hasBody ? enc.encode(bodyStr) : new Uint8Array(0);
      const rawHeaders = initObj.headers
        ? initObj.headers
        : (hasBody ? { 'content-type': 'application/json' } : {});
      const credentialsCode = route && route.plan ? (Number(route.plan.credentials) & 0xff) : 0;
      const request = browserRequest(ef, route, ctrl, opened);
      try {
        const deferBudget = Boolean(getDeclaredCredentialHeaders(route));
        const canonical = buildCanonicalFetchRequest(urlStr, methodStr, hasBody, bodyBytes, rawHeaders, credentialsCode, request.signal, route, !deferBudget);
        if (canonical.invalidReason) {
          stats.blockedAttacks += 1;
          if (canonical.errorCode === 'budget') {
            const msg = canonical.invalidReason;
            if (!requestBudgetDenied) {
              requestBudgetDenied = { code: 'budget', message: msg };
            }
            throw new Error(msg);
          }
          const msg = `WASM_BROKER_DENIED: ${canonical.invalidReason}`;
          if (!brokerDenied) {
            brokerDenied = { code: 'denied', message: msg };
          }
          throw new Error(msg);
        }
        const credOverride = checkProviderCredentialHeaderOverride(canonical, route);
        if (credOverride) {
          if (credOverride.blocked) stats.blockedAttacks += 1;
          if (!credFailure) {
            credFailure = { code: credOverride.code, message: credOverride.message };
          }
          throw new Error(credOverride.message);
        }
        if (!checkRequestByteBudget(canonical, route)) {
          stats.blockedAttacks += 1;
          const msg = 'REQUEST_BUDGET_EXCEEDED: JS capability request exceeds route request_bytes';
          if (!requestBudgetDenied) {
            requestBudgetDenied = { code: 'budget', message: msg };
          }
          throw new Error(msg);
        }
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          throw new Error('EFFECT_CANCELLED');
        }
        const stagedIssue = request.staged;
        if (!stagedIssue && !brokerIssue(opened, canonical.wireReq).ok) {
          stats.blockedAttacks += 1;
          const msg = `WASM_BROKER_DENIED: unauthorized or replayed fetch (${canonical.init.method} ${canonical.url})`;
          if (!brokerDenied) {
            brokerDenied = { code: 'denied', message: msg };
          }
          throw new Error(msg);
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
          throw new Error('EFFECT_CANCELLED');
        }
        if (!credInjected.ok) {
          if (credInjected.blocked) stats.blockedAttacks += 1;
          if (!credFailure) {
            credFailure = { code: credInjected.code, message: credInjected.message };
          }
          throw new Error(credInjected.message);
        }
        const stickyAfterCred = brokerDenied
          || requestBudgetDenied
          || credFailure
          || budgetFailure
          || protocolFailure
          || evalFailure;
        if (stickyAfterCred) {
          throw new Error(stickyAfterCred.message);
        }
        if (stagedIssue && !brokerIssue(opened, canonical.wireReq).ok) {
          stats.blockedAttacks += 1;
          const msg = `WASM_BROKER_DENIED: unauthorized or replayed fetch (${canonical.init.method} ${canonical.url})`;
          if (!brokerDenied) {
            brokerDenied = { code: 'denied', message: msg };
          }
          throw new Error(msg);
        }
        const ready=Object.hasOwn(credInjected,'materialize')?credInjected.materialize():credInjected;
        if(!ready.ok){
          cancelBrokerEffect(ef.id);
          stats.blockedAttacks++;
          deliverError(ef.id,ready.code,ready.message);
          throw new Error(ready.message);
        }
        const outboundInit = ready.init;
        const hadPriorNonRefusedDispatch = dispatched && !refused;
        const attempt = request.dispatch(canonical);
        dispatched = true;
        const resp = await baseFetch(canonical.url, outboundInit);
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          throw new Error('EFFECT_CANCELLED');
        }
        const streamLimits = route && route.stream_limits ? route.stream_limits : null;
        const routeRespLimit = getRouteResponseLimit(route);
        const maxRespBytes = (streamLimits && streamLimits.max_bytes > 0)
          ? (routeRespLimit !== null ? Math.min(routeRespLimit, streamLimits.max_bytes) : streamLimits.max_bytes)
          : routeRespLimit;
        const hdrBudget = measureResponseHeaders(resp, route, maxRespBytes);
        if (!hdrBudget.ok) {
          try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
          if (!budgetFailure) {
            budgetFailure = {
              code: isMutation && dispatched && !refused ? 'unknown_completion' : 'budget',
              message: hdrBudget.reason,
            };
          }
          throw new Error(hdrBudget.reason);
        }
        let rawU8;
        try {
          if (streamLimits) {
            const streamRead = await readBoundedStreamBytes(
              resp,
              hdrBudget.remainingBodyBytes,
              streamLimits,
              () => isEffectLive(ef.id, ctrl),
              maxRespBytes,
            );
            if (streamRead.cancelled || !isEffectLive(ef.id, ctrl)) {
              cancelBrokerEffect(ef.id);
              throw new Error('EFFECT_CANCELLED');
            }
            rawU8 = streamRead.bytes;
          } else {
            rawU8 = await readBoundedResponseBytes(resp, hdrBudget.remainingBodyBytes);
          }
        } catch (readErr) {
          const readMsg = String(readErr && readErr.message || readErr);
          if (readMsg.includes('RESPONSE_BUDGET_EXCEEDED')
            || readMsg.includes('STREAM_STAGING_EXCEEDED')
            || readMsg.includes('STREAM_CHUNKS_EXCEEDED')) {
            if (!budgetFailure) {
              budgetFailure = {
                code: isMutation && dispatched && !refused ? 'unknown_completion' : 'budget',
                message: readMsg,
              };
            }
          }
          throw readErr;
        }
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          throw new Error('EFFECT_CANCELLED');
        }
        if (neutralEval) {
          lastNeutralEval = await decideResponse(ef,route,resp,rawU8,null,null,attempt);
          if (!isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            throw new Error('EFFECT_CANCELLED');
          }
          if (!lastNeutralEval) throw Error('EFFECT_CANCELLED');
          if (lastNeutralEval.error && !evalFailure) evalFailure=lastNeutralEval.error;
          refused=lastNeutralEval.refused && !hadPriorNonRefusedDispatch;
        } else if (!resp.ok && httpRefusalCode(resp.status)) {
          if (!hadPriorNonRefusedDispatch) refused = true;
          if(stagedIssue)ef.refused(attempt);
        } else {
          refused = false;
        }
        let decodedText;
        let hasDecodedText = false;
        const decodeTextLazy = () => {
          if (hasDecodedText) return decodedText;
          try {
            decodedText = decodeUtf8Strict(rawU8);
            hasDecodedText = true;
            return decodedText;
          } catch (utf8Err) {
            if (!protocolFailure) {
              protocolFailure = {
                code: isMutation && dispatched && !refused ? 'unknown_completion' : 'protocol',
                message: String(utf8Err && utf8Err.message || 'INVALID_UTF8_RESPONSE: response is not valid UTF-8'),
              };
            }
            throw utf8Err;
          }
        };
        return Object.freeze({
          ok: resp.ok,
          status: resp.status,
          text: async () => decodeTextLazy(),
          json: async () => JSON.parse(decodeTextLazy()),
          arrayBuffer: async () => rawU8.buffer.slice(rawU8.byteOffset, rawU8.byteOffset + rawU8.byteLength),
        });
      } finally {
        request.close();
      }
    };

    const ctx = Object.freeze({
      operation: ef.op,
      binding: bindingName || ef.op,
      exportId: route && route.export ? route.export : null,
      planDigest: route && route.plan_digest ? route.plan_digest : null,
      signal: ctrl.signal,
      fetch: mediatedFetch,
      transport: Object.freeze({ fetch: mediatedFetch }),
    });

    function unwrapJsProviderCompletion(snapshot, neutralRule) {
      if (snapshot && typeof snapshot === 'object' && !Array.isArray(snapshot)) {
        const keys = Object.keys(snapshot);
        const expectedVariant = neutralRule && neutralRule.completion && neutralRule.completion.variant;
        if (
          snapshot.tag === 'ok'
          && expectedVariant !== 'ok'
          && keys.length === 2
          && Object.prototype.hasOwnProperty.call(snapshot, 'value')
        ) {
          return { kind: 'ok', value: snapshot.value };
        }
        if (
          snapshot.tag === 'failed'
          && expectedVariant !== 'failed'
          && typeof snapshot.code === 'string'
          && snapshot.code.length > 0
          && keys.every((k) => k === 'tag' || k === 'code' || k === 'message')
        ) {
          return {
            kind: 'failed',
            code: snapshot.code,
            message: typeof snapshot.message === 'string' && snapshot.message.length > 0 ? snapshot.message : snapshot.code,
          };
        }
      }
      return { kind: 'ok', value: snapshot };
    }

    let inst = null;
    try {
      inst = capSpec.create(ctx);
      if (!inst || typeof inst.invoke !== 'function') {
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, 'protocol', 'JS capability create(ctx) must return { invoke }');
        return;
      }
      const rawResult = await inst.invoke(frozenArg);
      if (!effectStillLive()) {
        cancelBrokerEffect(ef.id);
        return;
      }
      if (brokerDenied) {
        cancelBrokerEffect(ef.id);
        deliverError(
          ef.id,
          isMutation && dispatched && !refused ? 'unknown_completion' : brokerDenied.code,
          brokerDenied.message,
        );
        return;
      }
      if (requestBudgetDenied) {
        cancelBrokerEffect(ef.id);
        deliverError(
          ef.id,
          isMutation && dispatched && !refused ? 'unknown_completion' : requestBudgetDenied.code,
          requestBudgetDenied.message,
        );
        return;
      }
      if (credFailure) {
        cancelBrokerEffect(ef.id);
        deliverError(
          ef.id,
          isMutation && dispatched && !refused ? 'unknown_completion' : credFailure.code,
          credFailure.message,
        );
        return;
      }
      if (budgetFailure) {
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, budgetFailure.code, budgetFailure.message);
        return;
      }
      if (protocolFailure) {
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, protocolFailure.code, protocolFailure.message);
        return;
      }
      if (neutralEval && dispatched) {
        if (evalFailure) {
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, evalFailure.code, evalFailure.message);
          return;
        }
      }
      const result = checkedDataSnapshot(rawResult, valueProfile === 'complete' || hasCompleteNeutralResponse(route), brokerCheckData);
      if (result === undefined) {
        stats.blockedAttacks += 1;
        stats.dataOnlyRejections += 1;
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'protocol', 'DATA_ONLY_VIOLATION: JS capability returned non-data value');
        return;
      }
      const completion = unwrapJsProviderCompletion(
        result,
        lastNeutralEval?.rule,
      );
      if (completion.kind === 'failed') {
        cancelBrokerEffect(ef.id);
        if (neutralEval && dispatched) {
          if(!confirmResponse(ef,lastNeutralEval,'failed',completion.code)){
            deliverError(ef.id,isMutation?'unknown_completion':'protocol','JS capability failure violates approved neutral evaluator rule');
            return;
          }
          reportResponseFailure(ef,route,lastNeutralEval,completion.message);
          return;
        }
        deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : completion.code, completion.message);
        return;
      }
      if (neutralEval && dispatched) {
        if(!confirmResponse(ef,lastNeutralEval,'ok',completion.value)){
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'protocol', 'JS capability completion violates approved neutral evaluator rule');
          return;
        }
      }
      const encoded = JSON.stringify(completion.value);
      if (!effectStillLive()) {
        cancelBrokerEffect(ef.id);
        return;
      }
      if (opened) {
        const retObs = brokerReturn(opened, [{ tag: 0 }]);
        liveBrokerCalls.delete(ef.id);
        if (retObs.obs.t !== 5) {
          stats.blockedAttacks += 1;
          deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'denied', 'broker Return denied');
          return;
        }
      }
      stats.jsCapCalls += 1;
      deliverJson(ef.id, encoded);
    } catch (err) {
      const wasLive = effectStillLive();
      cancelBrokerEffect(ef.id);
      if (!wasLive) return;
      const msg = String(err && err.message || err);
      const isBudget = msg.includes('RESPONSE_BUDGET_EXCEEDED')
        || msg.includes('REQUEST_BUDGET_EXCEEDED')
        || msg.includes('STREAM_STAGING_EXCEEDED')
        || msg.includes('STREAM_CHUNKS_EXCEEDED');
      if (brokerDenied) {
        deliverError(
          ef.id,
          isMutation && dispatched && !refused ? 'unknown_completion' : brokerDenied.code,
          brokerDenied.message,
        );
        return;
      }
      if (requestBudgetDenied) {
        deliverError(
          ef.id,
          isMutation && dispatched && !refused ? 'unknown_completion' : requestBudgetDenied.code,
          requestBudgetDenied.message,
        );
        return;
      }
      if (credFailure) {
        deliverError(
          ef.id,
          isMutation && dispatched && !refused ? 'unknown_completion' : credFailure.code,
          credFailure.message,
        );
        return;
      }
      if (budgetFailure) {
        deliverError(ef.id, budgetFailure.code, budgetFailure.message);
        return;
      }
      if (protocolFailure) {
        deliverError(ef.id, protocolFailure.code, protocolFailure.message);
        return;
      }
      if (neutralEval && dispatched) {
        if (evalFailure) {
          deliverError(ef.id, evalFailure.code, evalFailure.message);
          return;
        }
        const errCode = (err && typeof err.code === 'string' && err.code) ? err.code : null;
        if(errCode!==null && confirmResponse(ef,lastNeutralEval,'failed',errCode)){
          reportResponseFailure(ef,route,lastNeutralEval,msg);
          return;
        }
        if (lastNeutralEval) {
          if (msg.includes('WASM_BROKER_DENIED')) {
            deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'denied', msg);
            return;
          }
          if (isBudget) {
            deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'budget', msg);
            return;
          }
          deliverError(
            ef.id,
            isMutation ? 'unknown_completion' : 'protocol',
            `JS capability threw after neutral HTTP response without matching failed rule: ${msg}`,
          );
          return;
        }
      }
      const code = (isMutation && dispatched && !refused)
        ? 'unknown_completion'
        : (msg.includes('WASM_BROKER_DENIED')
          ? 'denied'
          : (isBudget ? 'budget' : 'unavailable'));
      deliverError(ef.id, code, msg);
    } finally {
      if (inst && typeof inst.dispose === 'function') {
        try { inst.dispose(); } catch {}
      }
    }
  }
