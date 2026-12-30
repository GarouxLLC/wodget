async function loadWasmModule(src, fetcher, artifactBytesHint = 0) {
  const hint = Number(artifactBytesHint);
  const fallbackBytes = Number.isFinite(hint) && hint > 0 ? hint : 0;
  if (src instanceof WebAssembly.Module) return { mod: src, bytesLen: fallbackBytes };
  if (typeof src === 'string') {
    const cacheMode = fetcher === snapshottedFetch ? 'default' : 'no-store';
    const resp = await fetcher(src, { cache: cacheMode, redirect: 'error' });
    if (!resp.ok) throw new Error(`failed to fetch ${src}: HTTP ${resp.status}`);
    if (typeof WebAssembly.compileStreaming === 'function' && fetcher === snapshottedFetch) {
      const streamResp = typeof resp.clone === 'function' ? resp.clone() : resp;
      try {
        const mod = await WebAssembly.compileStreaming(Promise.resolve(streamResp));
        if (streamResp !== resp && resp.body && typeof resp.body.cancel === 'function') {
          resp.body.cancel().catch(() => {});
        }
        const cl = resp.headers ? Number(resp.headers.get('content-length')) : 0;
        const encHeader = resp.headers ? resp.headers.get('content-encoding') : null;
        const bytesLen = (!encHeader && Number.isFinite(cl) && cl > 0) ? cl : fallbackBytes;
        return { mod, bytesLen };
      } catch {
        if (streamResp === resp) throw new Error(`failed to compile wasm module ${src}`);
        // Fall back to arrayBuffer() + WebAssembly.compile() without a second network request.
        const bytes = new Uint8Array(await resp.arrayBuffer());
        const mod = await WebAssembly.compile(bytes);
        return { mod, bytesLen: bytes.length };
      }
    }
    const raw = new Uint8Array(await resp.arrayBuffer());
    const bytes = hasExclusiveNativeBufferOwnership(src, fetcher, raw)
      ? raw
      : copyIntoPrivateUint8Array(raw);
    const mod = await WebAssembly.compile(bytes);
    return { mod, bytesLen: bytes.length };
  }
  const raw = await loadBinaryResource(src, fetcher);
  const bytes = copyIntoPrivateUint8Array(raw);
  const mod = await WebAssembly.compile(bytes);
  return { mod, bytesLen: bytes.length };
}

