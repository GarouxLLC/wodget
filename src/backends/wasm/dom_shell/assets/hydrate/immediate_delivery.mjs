  function deliverReplayEntryForActor(ex, effectId, entry) {
    if (entry.kind === 'ok') {
      const text = typeof entry.payload === 'string' ? entry.payload : JSON.stringify(entry.payload ?? null);
      const dw = new BW(text.length + 16);
      dw.u32(effectId);
      dw.str(text);
      return callWasm(ex, 'actor', 'actor_deliver_response', dw.out());
    }
    if (entry.kind === 'tagged') {
      const tagStr = String(entry.variant ?? '');
      const text = typeof entry.payload === 'string' ? entry.payload : JSON.stringify(entry.payload ?? null);
      const dw = new BW(tagStr.length + text.length + 24);
      dw.u32(effectId);
      dw.str(tagStr);
      dw.str(text);
      return callWasm(ex, 'actor', 'actor_deliver_tagged_response', dw.out());
    }
    if (entry.kind === 'error') {
      const code = String(entry.code ?? 'unavailable');
      const msg = String(entry.message ?? '');
      const dw = new BW(code.length + msg.length + 24);
      dw.u32(effectId);
      dw.str(code);
      dw.str(msg);
      return callWasm(ex, 'actor', 'actor_deliver_error', dw.out());
    }
    return null;
  }
