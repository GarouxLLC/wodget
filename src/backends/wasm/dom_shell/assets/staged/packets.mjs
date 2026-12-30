  // The browser owns the reader and measures response bytes including
  // headers. Live streams ask Rust to admit each packet before decoding.
  async function readPackets(call,resp,head,consumer=null,collect=true) {
    const {remainingBodyBytes,max,limits}=head;
    const chunks=collect?[]:null;
    const reader=resp.body?.getReader?.();
    let total=0,count=0,done=false;
    try {
      while (call.live()) {
        const packet=reader?await reader.read():{value:await resp.arrayBuffer()};
        if (!call.live()) return null;
        done=!reader || packet.done;
        if (packet.done) break;
        const value=packet.value;
        if (value==null && reader) continue;
        const bytes=value instanceof Uint8Array?value:new Uint8Array(value);
        total+=bytes.length;
        if (remainingBodyBytes!==null && total>remainingBodyBytes) {
          throw Error(`RESPONSE_BUDGET_EXCEEDED: response exceeded ${max} bytes`);
        }
        if (consumer) {
          if (!consumer(call,bytes,false,done)) return null;
        } else if (limits && (reader || bytes.length)) {
          // Buffered responses include trusted providers with multiple
          // attempts. They do not issue live stream delivery credits.
          if (limits.staging_bytes && bytes.length>limits.staging_bytes)
            throw Error(`STREAM_STAGING_EXCEEDED: native chunk ${bytes.length} exceeded ${limits.staging_bytes} staging_bytes`);
          count+=bytes.length && limits.max_chunk_bytes?Math.ceil(bytes.length/limits.max_chunk_bytes):1;
          if (limits.max_chunks && count>limits.max_chunks)
            throw Error(`STREAM_CHUNKS_EXCEEDED: stream exceeded ${limits.max_chunks} chunks`);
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

  function readResponse(call,resp,head,streaming) {
    return readPackets(call,resp,streaming?head:{...head,limits:null,max:head.remainingBodyBytes});
  }
