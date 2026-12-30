  // A provider receives only frozen data and this mediated transport. Rust
  // correlates each attempt and classifies the final mutation outcome.
  function trustedCompletion(value,receipt) {
    if (!value || typeof value !== 'object' || Array.isArray(value)) return {value};
    const variant=receipt?.rule?.completion?.variant;
    const keys=Object.keys(value);
    if (value.tag==='ok' && variant!=='ok' && keys.length===2 && Object.hasOwn(value,'value')) {
      return {value:value.value};
    }
    if (value.tag==='failed' && variant!=='failed' && typeof value.code==='string' && value.code &&
        keys.every(key=>key==='tag' || key==='code' || key==='message')) {
      return {code:value.code,message:typeof value.message==='string' && value.message || value.code};
    }
    return {value};
  }

  function trustedRequest(route,signal,reqOrUrl,init) {
    const object=reqOrUrl && typeof reqOrUrl==='object';
    const url=String((object?reqOrUrl.url:reqOrUrl)||'');
    const options=object?reqOrUrl:init||{};
    const method=String(options.method || METHOD_NAMES[route.plan.method]).toUpperCase();
    const hasBody=method!=='GET' && options.body!=null;
    const body=hasBody ? enc.encode(typeof options.body==='string'?options.body:JSON.stringify(options.body)) : new Uint8Array();
    const headers=options.headers || (hasBody?{'content-type':'application/json'}:{});
    return buildCanonicalFetchRequest(url,method,hasBody,body,headers,Number(route.plan.credentials)&255,
      signal,route,!getDeclaredCredentialHeaders(route));
  }

  function trustedBudgetError(message) {
    return message.includes('RESPONSE_BUDGET_EXCEEDED') || message.includes('REQUEST_BUDGET_EXCEEDED') ||
      message.includes('STREAM_STAGING_EXCEEDED') || message.includes('STREAM_CHUNKS_EXCEEDED');
  }

  // Keep the first diagnostic at each stage even when a provider catches
  // the rejected fetch and later returns a value.
  function trustedFailure(call) {
    const f=call.failures;
    return f.denied || f.request || f.credentials || f.response || f.protocol || f.evaluator;
  }

  function rejectTrustedRequest(call,stage,code,message,blocked=true) {
    if (blocked) stats.blockedAttacks++;
    call.failures[stage]??={code,message};
    throw Error(message);
  }

  function trustedResponse(call,resp,bytes) {
    let text;
    function decode() {
      try {return text??=decodeUtf8Strict(bytes);}
      catch (err) {
        call.failures.protocol??={code:'protocol',message:String(err?.message || 'INVALID_UTF8_RESPONSE: response is not valid UTF-8')};
        throw err;
      }
    }
    return Object.freeze({
      ok:resp.ok,status:resp.status,
      text:async()=>decode(),
      json:async()=>JSON.parse(decode()),
      arrayBuffer:async()=>bytes.buffer.slice(bytes.byteOffset,bytes.byteOffset+bytes.byteLength),
    });
  }

  async function readTrustedResponse(call,resp,attempt) {
    const {ef,route,live}=call;
    const limits=route.stream_limits,routeLimit=getRouteResponseLimit(route);
    const max=limits?.max_bytes>0?Math.min(routeLimit??limits.max_bytes,limits.max_bytes):routeLimit;
    const headers=measureResponseHeaders(resp,route,max);
    if (!headers.ok) {
      call.failures.response??={code:'budget',message:headers.reason};
      try {await resp.body?.cancel();} catch {}
      throw Error(headers.reason);
    }
    let bytes;
    try {
      if (limits) {
        const read=await readBoundedStreamBytes(resp,headers.remainingBodyBytes,limits,live,max);
        if (read.cancelled) throw Error('EFFECT_CANCELLED');
        bytes=read.bytes;
      } else bytes=await readBoundedResponseBytes(resp,headers.remainingBodyBytes);
    } catch (err) {
      const message=String(err?.message || err);
      if (trustedBudgetError(message)) call.failures.response??={code:'budget',message};
      throw err;
    }
    if (!live()) throw Error('EFFECT_CANCELLED');
    if (call.neutral) {
      const receipt=await decideResponse(ef,route,resp,bytes,null,null,attempt);
      if (!receipt || !live()) throw Error('EFFECT_CANCELLED');
      call.receipt=receipt;
      if (receipt.error) call.failures.evaluator??=receipt.error;
    } else if (!resp.ok && httpRefusalCode(resp.status)) ef.refused(attempt);
    return trustedResponse(call,resp,bytes);
  }

  async function trustedFetch(call,url,init) {
    const {ef,route,ctrl,opened,live}=call;
    const prior=trustedFailure(call);
    if (prior) throw Error(prior.message);
    if (route.local_only) rejectTrustedRequest(call,'denied','denied',
      'WASM_BROKER_DENIED: local-only capability has no transport authority');
    if (!live()) throw Error('EFFECT_CANCELLED');
    const request=browserRequest(ef,route,ctrl,opened);
    try {
      const canonical=trustedRequest(route,request.signal,url,init);
      if (canonical.invalidReason) {
        if (canonical.errorCode==='budget') rejectTrustedRequest(call,'request','budget',canonical.invalidReason);
        rejectTrustedRequest(call,'denied','denied','WASM_BROKER_DENIED: '+canonical.invalidReason);
      }
      const override=checkProviderCredentialHeaderOverride(canonical,route);
      if (override) rejectTrustedRequest(call,'credentials',override.code,override.message,!!override.blocked);
      if (!checkRequestByteBudget(canonical,route)) rejectTrustedRequest(call,'request','budget',
        'REQUEST_BUDGET_EXCEEDED: JS capability request exceeds route request_bytes');
      if (!live()) throw Error('EFFECT_CANCELLED');
      const credentials=await resolveAndInjectCredentialHeaders(ef,route,canonical,request.signal,live);
      if (credentials.cancelled || !live()) throw Error('EFFECT_CANCELLED');
      if (!credentials.ok) rejectTrustedRequest(call,'credentials',credentials.code,credentials.message,!!credentials.blocked);
      const concurrent=trustedFailure(call);
      if (concurrent) throw Error(concurrent.message);
      if (!brokerIssue(opened,canonical.wireReq).ok) rejectTrustedRequest(call,'denied','denied',
        `WASM_BROKER_DENIED: unauthorized or replayed fetch (${canonical.init.method} ${canonical.url})`);
      const ready=Object.hasOwn(credentials,'materialize')?credentials.materialize():credentials;
      if (!ready.ok) rejectTrustedRequest(call,'credentials',ready.code,ready.message);
      const attempt=request.dispatch(canonical);
      if (call.neutral) call.receipt=null;
      const resp=await baseFetch(canonical.url,ready.init);
      if (!live()) throw Error('EFFECT_CANCELLED');
      return await readTrustedResponse(call,resp,attempt);
    } finally {
      request.close();
    }
  }

  function finishTrustedFailure(call,code,message) {
    cancelBrokerEffect(call.ef.id);
    deliverError(call.ef.id,code,message);
  }

  function settleTrustedResult(call,result) {
    const {ef,receipt,route,opened,live}=call;
    const completion=trustedCompletion(result,receipt);
    if (Object.hasOwn(completion,'code')) {
      if (receipt===undefined) return finishTrustedFailure(call,completion.code,completion.message);
      cancelBrokerEffect(ef.id);
      if (confirmResponse(ef,receipt,'failed',completion.code)) reportResponseFailure(ef,route,receipt,completion.message);
      else deliverError(ef.id,'protocol','JS capability failure violates approved neutral evaluator rule');
      return;
    }
    if (receipt!==undefined && !confirmResponse(ef,receipt,'ok',completion.value)) {
      return finishTrustedFailure(call,'protocol','JS capability completion violates approved neutral evaluator rule');
    }
    const encoded=JSON.stringify(completion.value);
    if (!live()) return;
    const ret=brokerReturn(opened,[{tag:0}]);
    liveBrokerCalls.delete(ef.id);
    if (ret.obs.t!==5) {
      stats.blockedAttacks++;
      deliverError(ef.id,'denied','broker Return denied');
      return;
    }
    stats.jsCapCalls++;
    deliverJson(ef.id,encoded);
  }

  function settleTrustedException(call,err) {
    const {ef,receipt,route}=call;
    const message=String(err?.message || err);
    const code=typeof err?.code==='string' && err.code;
    cancelBrokerEffect(ef.id);
    if (receipt && code && confirmResponse(ef,receipt,'failed',code)) {
      reportResponseFailure(ef,route,receipt,message);
    } else if (message.includes('WASM_BROKER_DENIED')) deliverError(ef.id,'denied',message);
    else if (trustedBudgetError(message)) deliverError(ef.id,'budget',message);
    else if (receipt) deliverError(ef.id,'protocol','JS capability threw after neutral HTTP response without matching failed rule: '+message);
    else deliverError(ef.id,'unavailable',message);
  }

  async function runJsCapability(ef,bindingName,capSpec,route,ctrl) {
    if (typeof capSpec.create!=='function') return deliverError(ef.id,'protocol','JS capability missing create(ctx)');
    const actor=ef.actor+1,grant=findActorGrant(actor,ef.op,route);
    const opened=grant && brokerOpenCall(actor,grant);
    if (!opened?.ok) {
      stats.blockedAttacks++;
      return deliverError(ef.id,'denied','broker Call denied');
    }
    liveBrokerCalls.set(ef.id,{opened,cancelled:false});
    const live=()=>isEffectLive(ef.id,ctrl);
    // Undefined means a local result. Null means a request has
    // been sent but its neutral response has not arrived.
    const call={ef,route,ctrl,opened,live,neutral:hasNeutralEvaluator(route),receipt:undefined,failures:Object.create(null)};
    const fetch=(url,init)=>trustedFetch(call,url,init);
    let inst;
    try {
      const ctx=Object.freeze({operation:ef.op,binding:bindingName||ef.op,
        exportId:route.export||null,planDigest:route.plan_digest||null,
        signal:ctrl.signal,fetch,transport:Object.freeze({fetch})});
      let arg={};
      try {arg=JSON.parse(ef.body||'{}');} catch {}
      const frozenArg=deepFreeze(arg);
      inst=capSpec.create(ctx);
      if (typeof inst?.invoke!=='function') return finishTrustedFailure(call,'protocol','JS capability create(ctx) must return { invoke }');
      const raw=await inst.invoke(frozenArg);
      if (!live()) return;
      const failure=trustedFailure(call);
      if (failure) return finishTrustedFailure(call,failure.code,failure.message);
      const result=checkedDataSnapshot(raw,valueProfile==='complete'||hasCompleteNeutralResponse(route),brokerCheckData);
      if (result===undefined) {
        stats.blockedAttacks++;
        stats.dataOnlyRejections++;
        return finishTrustedFailure(call,'protocol','DATA_ONLY_VIOLATION: JS capability returned non-data value');
      }
      settleTrustedResult(call,result);
    } catch (err) {
      if (!live()) return;
      const failure=trustedFailure(call);
      if (failure) finishTrustedFailure(call,failure.code,failure.message);
      else settleTrustedException(call,err);
    } finally {
      if (!live()) cancelBrokerEffect(ef.id);
      try {inst?.dispose?.();} catch {}
    }
  }
