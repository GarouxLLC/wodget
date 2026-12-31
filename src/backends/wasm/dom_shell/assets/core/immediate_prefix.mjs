  function resolveDomPrefix(preferredPrefix) {
    return (typeof preferredPrefix === 'string' && /^[A-Za-z_][A-Za-z0-9_-]{0,63}$/.test(preferredPrefix))
      ? preferredPrefix
      : (typeof hostEnv.domPrefix === 'string' && /^[A-Za-z_][A-Za-z0-9_-]{0,63}$/.test(hostEnv.domPrefix))
        ? hostEnv.domPrefix
        : (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
          ? `wm-${crypto.randomUUID()}`
          : `wm-${(globalThis.__WODGET_WASM_MOUNT_SEQ__ = (Number(globalThis.__WODGET_WASM_MOUNT_SEQ__) || 0) + 1)}`);
  }

