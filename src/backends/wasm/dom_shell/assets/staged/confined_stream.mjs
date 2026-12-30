  // cap_on_chunk can yield several items for a single packet. Resume it
  // synchronously with empty input until it asks for data or completes.
  function confinedDecoder(call,cap,head,buffered) {
    const {ef}=call;
    const empty=new Uint8Array();
    const max=head.limits?.max_items;
    const state={count:0,ended:false,failure:null,push};
    function push(bytes,last) {
      while (call.live()) {
        const {rc,out}=callCapChunk(cap,bytes,last?1:0);
        bytes=empty;
        if (rc===0) return true;
        if (rc===2) {
          if (!buffered) confinedStep(ef.id,CAP_END,empty);
          state.ended=true;
          return true;
        }
        if (rc===3) {
          const failure=confinedFailure(call,out);
          if (buffered) state.failure=failure;
          else if (failure) stopRequest(call,failure.payload,failure.message || 'stream error');
          return false;
        }
        if (rc!==4) return stopRequest(call,rc===ERR_LIMIT_EXCEEDED?'budget':'protocol',
          `cap_on_chunk unexpected rc=${rc}`);
        if (buffered) {
          state.count++;
          if (max && state.count>max) return stopRequest(call,'budget',`STREAM_ITEMS_EXCEEDED: stream exceeded ${max} items`);
        } else confinedStep(ef.id,CAP_ITEM,empty);
        const text=decodeUtf8Strict(out,'WASM capability stream item');
        if (buffered) {
          if (state.count===1) state.text=text;
          continue;
        }
        if (!deliverStreamItem(call,text)) return false;
      }
      return false;
    }
    return state;
  }

  function confinedStep(id,phase,data) {
    const r=observeHostBody(hostStep,id,phase,data);
    guard(r.tag===WORK);
    const stop=r.y(),size=r.u();
    r.end();
    if (stop===CAP_UNREAD) throw trailingStreamBytes();
    guard(stop<=6 && (phase===CAP_PACKET || phase===CAP_NEXT || size===0));
    checkReader(stop);
    return size;
  }

  function confinedPackets(call,cap,head) {
    const decoder=confinedDecoder(call,cap,head,false);
    const id=call.ef.id,empty=new Uint8Array(),length=new DataView(new ArrayBuffer(4));
    return function packet(_,bytes,eof,buffered) {
      if (eof) {
        confinedStep(id,CAP_EOF,empty);
        if (!decoder.ended && !decoder.push(empty,true)) return false;
        if (!decoder.ended) return stopRequest(call,'protocol','stream ended without capability completion');
        return true;
      }
      if (buffered && !bytes.length) return true;
      guard(bytes.length<=0xffffffff);
      length.setUint32(0,bytes.length,true);
      let size=confinedStep(id,CAP_PACKET,new Uint8Array(length.buffer));
      for (let offset=0;offset<bytes.length;) {
        guard(size>0 && size<=bytes.length-offset);
        const end=offset+size;
        if (!decoder.push(bytes.subarray(offset,end),buffered && end===bytes.length)) return false;
        offset=end;
        if (offset<bytes.length) size=confinedStep(id,CAP_NEXT,empty);
      }
      return true;
    };
  }

  // A single-result operation waits for browser EOF before invoking the
  // chunk decoder. Only the first item needs storage to check cardinality.
  function bufferConfined(call,cap,head,bytes) {
    const decoder=confinedDecoder(call,cap,head,true);
    const size=head.limits?.max_chunk_bytes || bytes.length;
    for (let offset=0;offset<bytes.length;offset+=size) {
      if (decoder.ended) throw trailingStreamBytes();
      if (!decoder.push(bytes.subarray(offset,offset+size),false)) return decoder.failure;
    }
    if (!decoder.ended && !decoder.push(new Uint8Array(),true)) return decoder.failure;
    if (!decoder.ended) return stopRequest(call,'protocol','stream ended without capability completion');
    if (decoder.count!==1) return stopRequest(call,'protocol',
      `single-result streaming transport decoded ${decoder.count} items (expected 1)`);
    return {kind:'ok',payload:decoder.text};
  }
