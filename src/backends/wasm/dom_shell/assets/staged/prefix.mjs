  function resolveDomPrefix(preferredPrefix){
    const w=new BW();
    w.u8(DOM_PREFIX);
    w.str(typeof preferredPrefix==='string'?preferredPrefix:'');
    w.str(typeof hostEnv.domPrefix==='string'?hostEnv.domPrefix:'');
    const r=observeFacts(w);
    const prefix=r.s();
    r.end();
    return prefix||(typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
          ? `wm-${crypto.randomUUID()}`
          : `wm-${(globalThis.__WODGET_WASM_MOUNT_SEQ__ = (Number(globalThis.__WODGET_WASM_MOUNT_SEQ__) || 0) + 1)}`);
  }

