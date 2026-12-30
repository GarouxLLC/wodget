
  function matchesNeutralCompletion(rule, kind, payloadOrCode) {
    if (typeof kind !== 'string') return false;
    if (!rule || !rule.completion || typeof rule.completion !== 'object' || Array.isArray(rule.completion)) return false;
    const c = rule.completion;
    if (typeof c.tag !== 'string' || c.tag !== kind) return false;
    if (kind === 'end') return true;
    if (kind === 'failed') {
      return typeof c.code === 'string' && c.code.length > 0 && typeof payloadOrCode === 'string' && c.code === payloadOrCode;
    }
    if (kind === 'ok') {
      if (c.variant === undefined || c.variant === null) return true;
      if (typeof c.variant !== 'string') return false;
      if (c.variant.length === 0) return true;
      let val = payloadOrCode;
      if (typeof val === 'string') {
        try { val = JSON.parse(val); } catch { return false; }
      }
      return Boolean(val && typeof val === 'object' && typeof val.tag === 'string' && val.tag === c.variant);
    }
    return false;
  }

  function confirmResponse(ef,receipt,kind,payload){
    return !!receipt && matchesNeutralCompletion(receipt.rule,kind,payload);
  }
