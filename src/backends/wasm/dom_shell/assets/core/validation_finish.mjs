  if (requiredCaps !== null && ((flags & requiredCaps) >>> 0) !== requiredCaps) {
    incompatibleRuntime(`actor module (${label}) capabilities 0x${flags.toString(16)} do not satisfy required_capabilities 0x${requiredCaps.toString(16)}`);
  }
  return flags;
}

async function loadConfig(src, fetcher, baseHref = undefined) {
  if (src && typeof src === 'object') return src;
  if (typeof src === 'string') {
    if (fetcher === snapshottedFetch && typeof document !== 'undefined' && typeof location !== 'undefined') {
      const resolveBase = baseHref || location.href;
      let resolvedSrc = null;
      try {
        resolvedSrc = new URL(src, resolveBase).href;
      } catch {}
      if (resolvedSrc) {
        const docManifest = document.documentElement && document.documentElement.dataset
          ? document.documentElement.dataset.wodgetManifest
          : null;
        let resolvedDocManifest = null;
        if (docManifest) {
          try {
            resolvedDocManifest = new URL(docManifest, resolveBase).href;
          } catch {}
        }
        for (const inlineEl of document.querySelectorAll('script[type="application/json"][data-wodget-manifest]')) {
          if (!inlineEl.textContent) continue;
          const tag = inlineEl.getAttribute('data-wodget-manifest');
          let matches = false;
          if (tag && tag !== 'true') {
            try {
              matches = new URL(tag, resolveBase).href === resolvedSrc;
            } catch {}
          } else if (resolvedDocManifest && resolvedDocManifest === resolvedSrc) {
            matches = true;
          }
          if (matches) {
            return JSON.parse(inlineEl.textContent);
          }
        }
      }
    }
    const resp = await fetcher(src, { cache: 'no-store', redirect: 'error' });
    if (!resp.ok) throw new Error(`failed to fetch config ${src}: HTTP ${resp.status}`);
    return resp.json();
  }
  throw new Error('missing manifest/config for mount()');
}
