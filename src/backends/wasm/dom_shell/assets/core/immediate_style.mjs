  function resolveAssetUrl(symbol) {
    if (typeof symbol !== 'string' || !symbol) return null;
    const entry = config.assets && Object.prototype.hasOwnProperty.call(config.assets, symbol)
      ? config.assets[symbol]
      : null;
    if (!entry || !entry.path || hasUnsafeBasePath(entry.path)) return null;
    try {
      const resolved = new URL(entry.path, assetBase);
      if (resolved.protocol !== 'http:' && resolved.protocol !== 'https:') return null;
      if (resolved.username || resolved.password) return null;
      if (allowedImageOrigins && !allowedImageOrigins.has(resolved.origin)) return null;
      return resolved.href;
    } catch {
      return null;
    }
  }

  function applyInlineStyle(el, cssText) {
    const prev = el._styleProps || new Set();
    const next = new Set();
    for (const decl of String(cssText || '').split(';')) {
      const idx = decl.indexOf(':');
      if (idx <= 0) continue;
      const prop = decl.slice(0, idx).trim();
      const val = decl.slice(idx + 1).trim();
      if (!prop) continue;
      el.style.setProperty(prop, val);
      next.add(prop);
    }
    for (const oldProp of prev) {
      if (!next.has(oldProp)) el.style.removeProperty(oldProp);
    }
    el._styleProps = next;
  }

