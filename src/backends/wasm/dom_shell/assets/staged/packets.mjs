  // The browser owns the reader. The synchronous consumer can stop it
  // between slices, including when an actor delivery retires the call.
  async function readPackets(call,resp,head,consumer=null,collect=true) {
    const {remainingBodyBytes,max,limits}=head;
    const chunks=collect?[]:null;
    const reader=resp.body?.getReader?.();
    let total=0,count=0,done=false;
    function charge() {
      if (limits?.max_chunks && ++count>limits.max_chunks) {
        throw Error(`STREAM_CHUNKS_EXCEEDED: stream exceeded ${limits.max_chunks} chunks`);
      }
    }
    try {
      while (call.live()) {
        const packet=reader?await reader.read():{value:await resp.arrayBuffer()};
        if (!call.live()) return null;
        done=!reader || packet.done;
        if (packet.done) break;
        const value=packet.value;
        if (value==null && reader) continue;
        const bytes=value instanceof Uint8Array?value:new Uint8Array(value);
        if (!bytes.length) {
          if (!reader) break;
          charge();
          continue;
        }
        if (consumer?.ended) throw trailingStreamBytes();
        if (limits?.staging_bytes && bytes.length>limits.staging_bytes) {
          throw Error(`STREAM_STAGING_EXCEEDED: native chunk ${bytes.length} exceeded ${limits.staging_bytes} staging_bytes`);
        }
        total+=bytes.length;
        if (remainingBodyBytes!==null && total>remainingBodyBytes) {
          throw Error(`RESPONSE_BUDGET_EXCEEDED: response exceeded ${max} bytes`);
        }
        if (chunks) chunks.push(bytes.slice());
        const size=limits?.max_chunk_bytes || bytes.length;
        for (let offset=0;offset<bytes.length;offset+=size) {
          if (consumer?.ended) throw trailingStreamBytes();
          charge();
          const end=Math.min(offset+size,bytes.length);
          if (consumer && !consumer.push(bytes.subarray(offset,end),done && end===bytes.length)) return null;
        }
        if (done) break;
      }
      if (!call.live()) return null;
      if (consumer && !consumer.ended && !consumer.push(new Uint8Array(),true)) return null;
      return consumer?{chunks,total}:concatByteChunks(chunks,total);
    } finally {
      if (reader) {
        if (!done) try {await reader.cancel();} catch {}
        try {reader.releaseLock();} catch {}
      }
    }
  }

  function trailingStreamBytes() {
    return Object.assign(Error('capability ended stream before browser EOF with unread bytes remaining'),{code:'protocol'});
  }

  function readResponse(call,resp,head,streaming) {
    return readPackets(call,resp,streaming?head:{...head,limits:null,max:head.remainingBodyBytes});
  }
