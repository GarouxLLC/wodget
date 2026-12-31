  async function readBoundedStreamBytes(resp, remainingBodyBytes, streamLimits, isLive = () => true, maxRespBytes = remainingBodyBytes) {
    const hasBodyLimit = typeof remainingBodyBytes === 'number' && Number.isFinite(remainingBodyBytes) && remainingBodyBytes >= 0;
    const maxChunks = streamLimits && typeof streamLimits.max_chunks === 'number' && streamLimits.max_chunks > 0
      ? streamLimits.max_chunks
      : null;
    const maxChunkBytes = streamLimits && typeof streamLimits.max_chunk_bytes === 'number' && streamLimits.max_chunk_bytes > 0
      ? streamLimits.max_chunk_bytes
      : null;
    const stagingBytes = streamLimits && typeof streamLimits.staging_bytes === 'number' && streamLimits.staging_bytes > 0
      ? streamLimits.staging_bytes
      : null;
    const displayMaxBytes = (typeof maxRespBytes === 'number' && Number.isFinite(maxRespBytes) && maxRespBytes >= 0)
      ? maxRespBytes
      : remainingBodyBytes;
    let receivedChunks = 0;
    if (resp.body && typeof resp.body.getReader === 'function') {
      const reader = resp.body.getReader();
      const chunks = [];
      let total = 0;
      try {
        while (true) {
          const { done, value } = await reader.read();
          if (!isLive()) {
            try { await reader.cancel(); } catch {}
            return { cancelled: true, bytes: null };
          }
          if (done) break;
          if (value === undefined || value === null) continue;
          const u8 = value instanceof Uint8Array ? value : new Uint8Array(value);
          if (u8.byteLength === 0) {
            receivedChunks += 1;
            if (maxChunks !== null && receivedChunks > maxChunks) {
              try { await reader.cancel(); } catch {}
              throw new Error(`STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
            }
            continue;
          }
          if (stagingBytes !== null && u8.byteLength > stagingBytes) {
            try { await reader.cancel(); } catch {}
            throw new Error(`STREAM_STAGING_EXCEEDED: native chunk ${u8.byteLength} exceeded ${stagingBytes} staging_bytes`);
          }
          total += u8.byteLength;
          if (hasBodyLimit && total > remainingBodyBytes) {
            try { await reader.cancel(); } catch {}
            throw new Error(`RESPONSE_BUDGET_EXCEEDED: stream exceeded ${displayMaxBytes} bytes`);
          }
          const sliceSize = maxChunkBytes !== null ? maxChunkBytes : u8.byteLength;
          for (let off = 0; off < u8.byteLength; off += sliceSize) {
            receivedChunks += 1;
            if (maxChunks !== null && receivedChunks > maxChunks) {
              try { await reader.cancel(); } catch {}
              throw new Error(`STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
            }
          }
          chunks.push(u8.slice());
        }
      } finally {
        try { reader.releaseLock(); } catch {}
      }
      return { cancelled: false, bytes: concatByteChunks(chunks, total) };
    }
    const ab = await resp.arrayBuffer();
    if (!isLive()) return { cancelled: true, bytes: null };
    const out = new Uint8Array(ab);
    if (hasBodyLimit && out.byteLength > remainingBodyBytes) {
      throw new Error(`RESPONSE_BUDGET_EXCEEDED: stream exceeded ${displayMaxBytes} bytes`);
    }
    if (stagingBytes !== null && out.byteLength > stagingBytes) {
      throw new Error(`STREAM_STAGING_EXCEEDED: native chunk ${out.byteLength} exceeded ${stagingBytes} staging_bytes`);
    }
    if (out.byteLength > 0) {
      const sliceSize = maxChunkBytes !== null ? maxChunkBytes : out.byteLength;
      for (let off = 0; off < out.byteLength; off += sliceSize) {
        receivedChunks += 1;
        if (maxChunks !== null && receivedChunks > maxChunks) {
          throw new Error(`STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
        }
      }
    }
    return { cancelled: false, bytes: out };
  }

  async function readBoundedResponseBytes(resp, maxBytes) {
    const hasLimit = typeof maxBytes === 'number' && Number.isFinite(maxBytes) && maxBytes >= 0;
    if (resp.body && typeof resp.body.getReader === 'function') {
      const reader = resp.body.getReader();
      const chunks = [];
      let total = 0;
      try {
        while (true) {
          const { done, value } = await reader.read();
          if (done) break;
          if (!value || !value.length) continue;
          const u8 = value instanceof Uint8Array ? value : new Uint8Array(value);
          total += u8.byteLength;
          if (hasLimit && total > maxBytes) {
            try { await reader.cancel(); } catch {}
            throw new Error(`RESPONSE_BUDGET_EXCEEDED: response exceeded ${maxBytes} bytes`);
          }
          chunks.push(u8);
        }
      } finally {
        try { reader.releaseLock(); } catch {}
      }
      const out = new Uint8Array(total);
      let offset = 0;
      for (const c of chunks) {
        out.set(c, offset);
        offset += c.byteLength;
      }
      return out;
    }
    const ab = await resp.arrayBuffer();
    const out = new Uint8Array(ab);
    if (hasLimit && out.byteLength > maxBytes) {
      throw new Error(`RESPONSE_BUDGET_EXCEEDED: response exceeded ${maxBytes} bytes`);
    }
    return out;
  }

