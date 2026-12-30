  // A live stream grants an immediate delivery. A single-result operation
  // waits for browser EOF before presenting its joined buffer to the decoder.
  function confinedDecoder(call,cap,single) {
    const id=call.ef.id,empty=new Uint8Array(),length=new DataView(new ArrayBuffer(4));
    const state={ended:false,failure:null,write,finish};
    function push(bytes,last) {
      while (call.live()) {
        const {rc,out}=callCapChunk(cap,bytes,last?1:0);
        // Drain further items synchronously with empty input.
        bytes=empty;
        if (rc===0) return true;
        if (rc===2) {
          confinedStep(id,CAP_END,empty);
          state.ended=true;
          return true;
        }
        if (rc===3) {
          const failure=confinedFailure(call,out);
          if (single) state.failure=failure;
          else if (failure) stopRequest(call,failure.payload,failure.message || 'stream error');
          return false;
        }
        if (rc!==4) return stopRequest(call,rc===ERR_LIMIT_EXCEEDED?'budget':'protocol',
          `cap_on_chunk unexpected rc=${rc}`);
        const ordinal=confinedStep(id,CAP_ITEM,empty);
        guard(single ? ordinal>0 : ordinal===0);
        const text=decodeUtf8Strict(out,'WASM capability stream item');
        if (single) {
          if (ordinal===1) state.text=text;
        } else if (!deliverStreamItem(call,text)) return false;
      }
      return false;
    }

    function finish() {
      if (!single) confinedStep(id,CAP_EOF,empty);
      if (!state.ended && !push(empty,true)) return false;
      if (!state.ended) return stopRequest(call,'protocol','stream ended without capability completion');
      return true;
    }

    function write(bytes,wholeResponse=false) {
      if (wholeResponse && !bytes.length) return true;
      guard(bytes.length<=0xffffffff);
      length.setUint32(0,bytes.length,true);
      let size=confinedStep(id,CAP_PACKET,new Uint8Array(length.buffer));
      for (let offset=0;offset<bytes.length;) {
        guard(size>0 && size<=bytes.length-offset);
        const end=offset+size;
        if (!push(bytes.subarray(offset,end),wholeResponse && end===bytes.length)) return false;
        offset=end;
        if (offset<bytes.length) size=confinedStep(id,CAP_NEXT,empty);
      }
      return true;
    }
    return state;
  }

  function confinedStep(id,phase,data) {
    const r=observeHostBody(hostStep,id,phase,data);
    guard(r.tag===WORK);
    const stop=r.y(),value=r.u();
    r.end();
    if (stop===CAP_UNREAD) throw trailingStreamBytes();
    if (stop===CAP_CARDINALITY) throw Object.assign(Error(
      `single-result streaming transport decoded ${value} items (expected 1)`),{code:'protocol'});
    guard(stop<=6 && (phase===CAP_PACKET || phase===CAP_NEXT || phase===CAP_ITEM || value===0));
    checkReader(stop);
    return value;
  }

  function confinedPackets(call,cap) {
    const decoder=confinedDecoder(call,cap,false);
    return (_,bytes,eof,wholeResponse)=>eof ? decoder.finish() : decoder.write(bytes,wholeResponse);
  }

  function bufferConfined(call,cap,bytes) {
    const decoder=confinedDecoder(call,cap,true);
    if (!decoder.write(bytes) || !decoder.finish()) return decoder.failure;
    return {kind:'ok',payload:decoder.text};
  }
