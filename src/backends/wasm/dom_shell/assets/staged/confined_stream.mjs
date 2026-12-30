  // cap_on_chunk can yield several items for a single packet. Resume it
  // synchronously with empty input until it asks for data or completes.
  function confinedDecoder(call,cap,head,buffered) {
    const {ef,opened}=call;
    const empty=new Uint8Array();
    const max=head.limits?.max_items;
    const state={count:0,ended:false,failure:null,push};
    function push(bytes,last) {
      while (call.live()) {
        const {rc,out}=callCapChunk(cap,bytes,last?1:0);
        bytes=empty;
        if (rc===0) return true;
        if (rc===2) {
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
        state.count++;
        if (max && state.count>max) return stopRequest(call,'budget',`STREAM_ITEMS_EXCEEDED: stream exceeded ${max} items`);
        const text=decodeUtf8Strict(out,'WASM capability stream item');
        if (buffered) {
          if (state.count===1) state.text=text;
          continue;
        }
        if (!call.live()) return false;
        if (brokerDeliver(opened,[{tag:0}]).obs.t!==6) return stopRequest(call,'denied','broker Deliver denied',true);
        stats.streamItems++;
        if (!deliverJson(ef.id,text)) return stopRequest(call,'protocol','stream delivery failed');
      }
      return false;
    }
    return state;
  }

  async function streamConfined(call,cap,resp,head) {
    const {ef,route,neutral}=call;
    if (neutral) {
      const start=evaluateNeutralStreamStart(route,resp,ef);
      if (!start.matched) return rejectBody(call,resp,'protocol',start.reason);
    }
    const decoder=confinedDecoder(call,cap,head,false);
    const input=await readPackets(call,resp,head,decoder,neutral && ruleHeaders.get(route.slot).hashBody);
    if (!input || !call.live()) return stopRequest(call);
    if (!decoder.ended) return stopRequest(call,'protocol','stream ended without capability completion');
    return finishStream(call,resp,input.chunks,input.total);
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
