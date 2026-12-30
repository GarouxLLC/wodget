  // Only the byte length crosses the boundary for buffered responses.
  // A trusted provider may have several reads pending on the same effect.
  function admitBufferedPacket(id,attempt,allowance,length) {
    guard(length<=0xffffffff);
    const w=new BW(12);
    w.u32(attempt);
    w.u32(allowance??0xffffffff);
    w.u32(length);
    const r=observeHostBody(hostStep,id,BUFFER_PACKET,w.out());
    guard(r.tag===WORK);
    const stop=r.y(),total=r.u();
    r.end();
    guard(stop<=3);
    checkReader(stop);
    return total;
  }

  async function readPackets(call,resp,head,consumer=null,collect=true,attempt=1) {
    const {remainingBodyBytes,max}=head;
    const chunks=collect?[]:null;
    const reader=resp.body?.getReader?.();
    let total=0,done=false;
    try {
      while (call.live()) {
        const packet=reader?await reader.read():{value:await resp.arrayBuffer()};
        if (!call.live()) return null;
        done=!reader || packet.done;
        if (packet.done) break;
        const value=packet.value;
        if (value==null && reader) continue;
        const bytes=value instanceof Uint8Array?value:new Uint8Array(value);
        if (consumer) {
          total+=bytes.length;
          if (remainingBodyBytes!==null && total>remainingBodyBytes)
            throw Error(`RESPONSE_BUDGET_EXCEEDED: response exceeded ${max} bytes`);
          if (!consumer(call,bytes,false,done)) return null;
        } else if (reader || bytes.length) {
          total=admitBufferedPacket(call.ef.id,attempt,remainingBodyBytes,bytes.length);
        }
        if (chunks && bytes.length) chunks.push(bytes.slice());
        if (done) break;
      }
      if (!call.live()) return null;
      if (consumer && !consumer(call,new Uint8Array(),true,false)) return null;
      return consumer?{chunks,total}:concatByteChunks(chunks,total);
    } finally {
      if (reader) {
        if (!done) try {await reader.cancel();} catch {}
        try {reader.releaseLock();} catch {}
      }
    }
  }

  async function readStream(call,resp,head,consumer) {
    const {ef,route,neutral}=call;
    if (neutral) {
      const start=evaluateNeutralStreamStart(route,resp,ef);
      if (!start.matched) return rejectBody(call,resp,'protocol',start.reason);
    }
    const input=await readPackets(call,resp,head,consumer,neutral && ruleHeaders.get(route.slot).hashBody);
    if (!input || !call.live()) return stopRequest(call);
    return finishStream(call,resp,input.chunks,input.total);
  }

  function trailingStreamBytes() {
    return Object.assign(Error('capability ended stream before browser EOF with unread bytes remaining'),{code:'protocol'});
  }

  function readResponse(call,resp,head,attempt=1) {
    return readPackets(call,resp,head,null,true,attempt);
  }
