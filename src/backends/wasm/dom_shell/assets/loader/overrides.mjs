  const resolvePerActorOverride = (overrides, modRef, refPath, allowBaseName = false) => {
    if (overrides === undefined || overrides === null) return undefined;
    if (Array.isArray(overrides)) return overrides[modRef.actor_idx];
    if (typeof overrides === 'object' && !(overrides instanceof Uint8Array) && !(overrides instanceof ArrayBuffer) && !(overrides instanceof WebAssembly.Module)) {
      const idxKey = String(modRef.actor_idx);
      if (Object.prototype.hasOwnProperty.call(overrides, idxKey)) return overrides[idxKey];
      if (Object.prototype.hasOwnProperty.call(overrides, modRef.actor_name)) return overrides[modRef.actor_name];
      if (typeof refPath === 'string') {
        if (Object.prototype.hasOwnProperty.call(overrides, refPath)) return overrides[refPath];
        const cleaned = refPath.replace(/^\.\//, '');
        if (Object.prototype.hasOwnProperty.call(overrides, cleaned)) return overrides[cleaned];
        if (allowBaseName) {
          const baseName = cleaned.split('/').pop();
          if (baseName && Object.prototype.hasOwnProperty.call(overrides, baseName)) return overrides[baseName];
        }
      }
    }
    return undefined;
  };

