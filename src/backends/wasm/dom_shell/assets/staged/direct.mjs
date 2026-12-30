  async function runDirectBrokerFetch(ef,route,ctrl) {
    if (route.local_only) {
      stats.blockedAttacks++;
      deliverError(ef.id,'denied','local-only capability has no transport authority');
      return;
    }
    const call=openRequest(ef,route,ctrl);
    if (!call) return;
    const request=browserRequest(ef,route,ctrl,call.opened);
    try {
      const {canonical,error}=buildDirectCanonicalRequest(ef,route,request.signal);
      if (error) return stopRequest(call,error.code,error.message,error.code==='denied');
      const prepared=await prepareRequest(call,request,canonical);
      if (!prepared) return;
      const resp=await sendRequest(call,request,canonical,prepared);
      if (!call.live()) return stopRequest(call);
      const plan=route.wire_plan;
      const wire=plan?.schema_version===2 && Array.isArray(plan.responses) && plan.responses.length;
      if (!wire && !call.neutral && !resp.ok) return failHttp(call,resp);
      await receiveDirect(call,resp,wire);
    } catch (err) {
      requestException(call,err);
    } finally {
      request.close();
    }
  }

  async function receiveDirect(call,resp,wire) {
    const {ef,route,neutral}=call;
    let receipt;
    if (wire) {
      receipt=route.wire_plan.responses.find(r=>r.status===resp.status);
      if (!receipt) return stopRequest(call,'protocol',`unmatched wire status ${resp.status}`);
      if (receipt.effect==='not_applied') ef.refused(1);
    }

    const head=responseBudget(call,resp);
    if (!head.ok) return rejectBody(call,resp,'budget',head.reason);
    const stream=ef.opKind===2;
    if (!wire && stream && resp.ok) return readDirectItems(call,resp,head);
    const bytes=await readResponse(call,resp,head,!wire && (stream || route.ndjson || head.limits));
    if (!call.live()) return stopRequest(call);
    if (wire) return returnWire(call,receipt,bytes);
    if (!neutral) return returnRequest(call,decodeUtf8Strict(bytes,'response body'));

    const decision=await decideResponse(ef,route,resp,bytes);
    // A non-success stream status can only report a failure.
    if (!acceptResponse(call,decision,stream?null:'ok',`HTTP ${resp.status}`)) return;
    let text;
    try {text=decFatal.decode(bytes);}
    catch {return stopRequest(call,'protocol','neutral response body is not valid UTF-8');}
    if (!isValidJsonText(text) || !confirmResponse(ef,decision,'ok',text)) {
      return stopRequest(call,'protocol','neutral response completion violates approved evaluator rule');
    }
    returnRequest(call,text);
  }

  function returnWire(call,receipt,bytes) {
    let text;
    try {text=decFatal.decode(bytes);}
    catch {return stopRequest(call,'protocol','INVALID_UTF8_RESPONSE: wire response body is not valid UTF-8');}
    if (receipt.body==='empty' && text.trim()) return stopRequest(call,'protocol','expected empty wire response body');
    // Preserve integer lexemes. The actor rejects duplicate keys and trailing tokens.
    returnRequest(call,receipt.body==='json'?text:'null',receipt);
  }

  async function readDirectItems(call,resp,head) {
    const {ef,ctrl,opened,route,neutral}=call;
    if (neutral) {
      const start=evaluateNeutralStreamStart(route,resp,ef);
      if (!start.matched) return rejectBody(call,resp,'protocol',start.reason);
    }
    const chunks=neutral && ruleHeaders.get(route.slot).hashBody?[]:null;
    const total=await readDirectStream(ef,ctrl,opened,resp,head.remainingBodyBytes,chunks);
    if (total===null) return stopRequest(call);
    return finishStream(call,resp,chunks,total);
  }
