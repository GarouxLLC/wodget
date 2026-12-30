
  async function readDirectStream(ef,ctrl,opened,resp,remainingBodyBytes,rawStreamChunks,
    maxRespBytes,maxChunks,maxChunkBytes,stagingBytes,maxStreamItems){
    let emittedItems = 0;
    let receivedChunks = 0;
    let streamBytes = 0;
    const deliverLine = (line) => {
      const trimmed = line.trim();
      if (!trimmed) return true;
      emittedItems += 1;
      if (maxStreamItems !== null && emittedItems > maxStreamItems) {
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, 'budget', `STREAM_ITEMS_EXCEEDED: stream exceeded ${maxStreamItems} items`);
        return false;
      }
      if (!isEffectLive(ef.id, ctrl)) {
        cancelBrokerEffect(ef.id);
        return false;
      }
      const delObs = brokerDeliver(opened, [{ tag: 0 }]);
      if (delObs.obs.t !== 6) {
        cancelBrokerEffect(ef.id);
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', 'broker Deliver denied');
        return false;
      }
      stats.streamItems += 1;
      deliverJson(ef.id, trimmed);
      return true;
    };
    if (resp.body && typeof resp.body.getReader === 'function') {
      const reader = resp.body.getReader();
      const streamDec = new TextDecoder('utf-8', { fatal: true });
      let buf = '';
      let failed = false;
      try {
        while (true) {
          const { done, value } = await reader.read();
          if (!isEffectLive(ef.id, ctrl)) {
            try { await reader.cancel(); } catch {}
            cancelBrokerEffect(ef.id);
            failed = true;
            break;
          }
          if (done) {
            try {
              buf += streamDec.decode();
            } catch {
              cancelBrokerEffect(ef.id);
              deliverError(ef.id, 'protocol', 'INVALID_UTF8_RESPONSE: stream response body is not valid UTF-8');
              failed = true;
              break;
            }
            if (buf.trim() && !deliverLine(buf)) failed = true;
            break;
          }
          if (value !== undefined && value !== null) {
            const u8 = value instanceof Uint8Array ? value : new Uint8Array(value);
            if (u8.byteLength === 0) {
              receivedChunks += 1;
              if (maxChunks !== null && receivedChunks > maxChunks) {
                try { await reader.cancel(); } catch {}
                cancelBrokerEffect(ef.id);
                deliverError(ef.id, 'budget', `STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
                failed = true;
                break;
              }
              continue;
            }
            if (stagingBytes !== null && u8.byteLength > stagingBytes) {
              try { await reader.cancel(); } catch {}
              cancelBrokerEffect(ef.id);
              deliverError(ef.id, 'budget', `STREAM_STAGING_EXCEEDED: native chunk ${u8.byteLength} exceeded ${stagingBytes} staging_bytes`);
              failed = true;
              break;
            }
            streamBytes += u8.byteLength;
            if (remainingBodyBytes !== null && streamBytes > remainingBodyBytes) {
              try { await reader.cancel(); } catch {}
              cancelBrokerEffect(ef.id);
              deliverError(ef.id, 'budget', `RESPONSE_BUDGET_EXCEEDED: stream exceeded ${maxRespBytes} bytes`);
              failed = true;
              break;
            }
            if (rawStreamChunks) rawStreamChunks.push(u8.slice());
            const sliceSize = maxChunkBytes !== null ? maxChunkBytes : u8.byteLength;
            for (let off = 0; off < u8.byteLength; off += sliceSize) {
              receivedChunks += 1;
              if (maxChunks !== null && receivedChunks > maxChunks) {
                try { await reader.cancel(); } catch {}
                cancelBrokerEffect(ef.id);
                deliverError(ef.id, 'budget', `STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
                failed = true;
                break;
              }
              const nextOff = Math.min(off + sliceSize, u8.byteLength);
              const slice = (off === 0 && nextOff === u8.byteLength)
                ? u8
                : u8.subarray(off, nextOff);
              try {
                buf += streamDec.decode(slice, { stream: true });
              } catch {
                try { await reader.cancel(); } catch {}
                cancelBrokerEffect(ef.id);
                deliverError(ef.id, 'protocol', 'INVALID_UTF8_RESPONSE: stream response body is not valid UTF-8');
                failed = true;
                break;
              }
              let nl;
              while ((nl = buf.indexOf('\n')) !== -1) {
                const line = buf.slice(0, nl);
                buf = buf.slice(nl + 1);
                if (!deliverLine(line)) {
                  try { await reader.cancel(); } catch {}
                  failed = true;
                  break;
                }
              }
              if (failed) break;
            }
          }
          if (failed) break;
        }
      } finally {
        try { reader.releaseLock(); } catch {}
      }
      if (failed) return null;
    } else {
      const rawBytes = await readBoundedResponseBytes(resp, remainingBodyBytes);
      if (!isEffectLive(ef.id, ctrl)) {
        cancelBrokerEffect(ef.id);
        return null;
      }
      if (stagingBytes !== null && rawBytes.byteLength > stagingBytes) {
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, 'budget', `STREAM_STAGING_EXCEEDED: native chunk ${rawBytes.byteLength} exceeded ${stagingBytes} staging_bytes`);
        return null;
      }
      streamBytes = rawBytes.byteLength;
      if (rawStreamChunks && rawBytes.byteLength > 0) rawStreamChunks.push(rawBytes);
      if (rawBytes.byteLength > 0) {
        const sliceSize = maxChunkBytes !== null ? maxChunkBytes : rawBytes.byteLength;
        const totalSlices = Math.ceil(rawBytes.byteLength / sliceSize);
        receivedChunks = totalSlices;
        if (maxChunks !== null && receivedChunks > maxChunks) {
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, 'budget', `STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
          return null;
        }
      }
      const text = decodeUtf8Strict(rawBytes, 'stream response body');
      for (const line of text.split('\n')) {
        if (!deliverLine(line)) return null;
      }
    }
    return streamBytes;
  }
