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
      const preparation=prepareRequest(call,request,canonical);
      if (!preparation) return;
      const prepared=await preparation;
      const resp=await sendRequest(call,request,canonical,prepared);
      if (!call.live()) return stopRequest(call);
      const wire=route.wire_plan?.schema_version===2;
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
    if (wire) {
      const w=new BW(4);
      guard(Number.isInteger(resp.status) && resp.status>=0 && resp.status<=65535);
      w.u32(resp.status);
      const r=responseStep(ef,HOST_EVALUATE,1,w.out());
      if (!r) return stopRequest(call);
      const matched=r.b();
      r.end();
      if (!matched) return stopRequest(call,'protocol',`unmatched wire status ${resp.status}`);
    }

    const head=responseBudget(call,resp);
    if (!head.ok) return rejectBody(call,resp,'budget',head.reason);
    const stream=ef.opKind===2;
    if (!wire && stream && resp.ok) return readStream(call,resp,head,directPacket);
    const bytes=await readResponse(call,resp,head);
    if (!call.live()) return stopRequest(call);
    if (wire) return returnWire(call,bytes);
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

  function returnWire(call,bytes) {
    let text;
    try {text=decFatal.decode(bytes);}
    catch {return stopRequest(call,'protocol','INVALID_UTF8_RESPONSE: wire response body is not valid UTF-8');}
    const r=responseStep(call.ef,HOST_MATCH,1,new Uint8Array([text.trim()?0:1,0,0,0,0]));
    if (!r) return stopRequest(call);
    const ordinal=r.y(),json=ordinal && r.b();
    r.end();
    if (!ordinal) return stopRequest(call,'protocol','expected empty wire response body');
    const receipt=call.route.wire_plan.responses[ordinal-1];
    guard(receipt);
    // Preserve integer lexemes. The actor rejects duplicate keys and trailing tokens.
    returnRequest(call,json?text:'null',receipt);
  }

  function directPacket(call,bytes,eof) {
    if(bytes.length>maxHostFrame)throw Object.assign(Error('STREAM_STAGING_EXCEEDED'),{code:'budget'});
    const r=observeHostBody(hostStep,call.ef.id,eof?1:0,bytes);
    guard(r.tag===WORK);
    const stop=r.y(),count=r.u(),lines=[];
    guard(stop<=6 && count<=bytes.length+1);
    for(let i=0;i<count;i++)lines.push(r.s());
    r.end();
    // Delivery may reenter the broker. Consume the entire reply first.
    for(const line of lines)if(!deliverStreamItem(call,line))return false;
    checkReader(stop);
    return true;
  }
