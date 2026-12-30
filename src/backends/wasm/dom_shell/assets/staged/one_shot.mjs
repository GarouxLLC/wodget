  // Direct fetch and confined WASM each get one broker dispatch. Only
  // the broker knows whether a failure leaves a mutation unresolved.
  function openRequest(ef,route,ctrl) {
    const actor=ef.actor+1,grant=findActorGrant(actor,ef.op,route);
    const opened=grant && brokerOpenCall(actor,grant);
    if (!opened?.ok) {
      stats.blockedAttacks++;
      deliverError(ef.id,'denied','broker Call denied');
      return null;
    }
    liveBrokerCalls.set(ef.id,{opened,cancelled:false});
    const live=()=>isEffectLive(ef.id,ctrl);
    return {ef,route,ctrl,opened,live,neutral:hasNeutralEvaluator(route)};
  }

  function stopRequest(call,code,message,blocked=false) {
    if (blocked) stats.blockedAttacks++;
    cancelBrokerEffect(call.ef.id);
    if (code) deliverError(call.ef.id,code,message);
    return null;
  }

  function requestException(call,err) {
    if (!call.live()) return stopRequest(call);
    const message=String(err?.message || err);
    const budget=err?.code==='budget' || message.includes('CAP_INPUT_BUDGET_EXCEEDED') ||
      message.includes('REQUEST_BUDGET_EXCEEDED') || message.includes('RESPONSE_BUDGET_EXCEEDED') ||
      message.includes('STREAM_STAGING_EXCEEDED') || message.includes('STREAM_CHUNKS_EXCEEDED');
    const protocol=err?.code==='protocol' || message.includes('INVALID_UTF8_RESPONSE');
    return stopRequest(call,budget?'budget':protocol?'protocol':'unavailable',message);
  }

  // Return the original promises. An async wrapper would add microtasks
  // before a ready transport refusal can reach the actor during mount.
  function prepareRequest(call,request,canonical) {
    const {ef,route,live}=call;
    const override=checkProviderCredentialHeaderOverride(canonical,route);
    if (override) return stopRequest(call,override.code,override.message,override.blocked);
    if (!checkRequestByteBudget(canonical,route)) {
      const source=ef.driver===1?'WASM capability request':'request';
      return stopRequest(call,'budget','REQUEST_BUDGET_EXCEEDED: '+source+' exceeds route request_bytes',true);
    }
    if (!live()) return stopRequest(call);
    return resolveAndInjectCredentialHeaders(ef,route,canonical,request.signal,live);
  }

  function sendRequest(call,request,canonical,prepared) {
    const {ef,live,opened}=call;
    if (prepared.cancelled || !live()) return stopRequest(call);
    if (!prepared.ok) return stopRequest(call,prepared.code,prepared.message,prepared.blocked);
    if (!brokerIssue(opened,canonical.wireReq).ok) {
      return stopRequest(call,'denied',ef.driver===1?'broker denied WASM capability request':'broker Issue denied',true);
    }
    const ready=Object.hasOwn(prepared,'materialize')?prepared.materialize():prepared;
    if (!ready.ok) return stopRequest(call,ready.code,ready.message,true);
    request.dispatch(canonical);
    return baseFetch(canonical.url,ready.init);
  }

  function failHttp(call,resp,code,message) {
    const refusal=httpRefusalCode(resp.status);
    if (refusal) call.ef.refused(1);
    return stopRequest(call,code || refusal || 'unavailable',message || `HTTP ${resp.status}`);
  }

  async function rejectBody(call,resp,code,message) {
    try {await resp.body?.cancel();} catch {}
    if (!call.live()) return stopRequest(call);
    return stopRequest(call,code,message);
  }

  function responseBudget(call,resp) {
    const {route}=call,limits=route.stream_limits;
    const routeLimit=getRouteResponseLimit(route);
    const max=limits?.max_bytes>0?Math.min(routeLimit??limits.max_bytes,limits.max_bytes):routeLimit;
    const head=measureResponseHeaders(resp,route,max);
    return {...head,max,limits};
  }

  function returnRequest(call,text,wire) {
    const {ef,opened}=call;
    if (!call.live()) return stopRequest(call);
    const result=brokerReturn(opened,[{tag:0}]);
    liveBrokerCalls.delete(ef.id);
    if (result.obs.t!==5) return stopRequest(call,'denied','broker Return denied',true);
    if (ef.driver===0) stats.directBrokerCalls++;
    else stats.wasmCapCalls++;
    if (wire) deliverTaggedJson(ef.id,wire.variant,text);
    else if (ef.opKind===2) completeStream(ef.id);
    else deliverJson(ef.id,text);
  }

  function reportResponseFailure(ef,receipt,message) {
    if (!receipt) return;
    if (receipt.error) deliverError(ef.id,receipt.error.code,receipt.error.message);
    else deliverError(ef.id,receipt.kind==='failed'?receipt.code:'protocol',message);
  }

  function acceptResponse(call,receipt,expected,message='unexpected neutral completion') {
    if (!call.live()) return stopRequest(call);
    if (receipt?.kind===expected) return true;
    cancelBrokerEffect(call.ef.id);
    reportResponseFailure(call.ef,receipt,message);
    return false;
  }

  async function finishStream(call,resp,chunks,total) {
    if (!call.live()) return stopRequest(call);
    if (call.neutral) {
      const bytes=chunks?concatByteChunks(chunks,total):new Uint8Array();
      const receipt=await decideResponse(call.ef,call.route,resp,bytes,'end');
      if (!acceptResponse(call,receipt,'end')) return;
    }
    returnRequest(call);
  }
