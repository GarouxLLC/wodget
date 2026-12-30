
  let guardSeq = 0;
  const historyWatchers = new Map();
  const navGuards = new Set();

  // ---- Route URL parsing & formatting for history_* ----
  function routeSpecs(cfg) {
    if (!cfg || !cfg.routes) return [];
    if (Array.isArray(cfg.routes)) {
      return cfg.routes.map((spec) => {
        const segs = Array.isArray(spec.segments)
          ? spec.segments.map((s) => (s && s.field != null ? ':' + s.field : String((s && s.literal) || '')))
          : [];
        const literals = segs.filter((s) => !s.startsWith(':')).length;
        return { tag: spec.tag, payload: !!spec.payload, query: spec.query || {}, segs, literals };
      });
    }
    const entries = Object.entries(cfg.routes).map(([tag, spec]) => {
      const segs = !spec.path || spec.path === '/' ? [] : spec.path.slice(1).split('/');
      const literals = segs.filter((s) => !s.startsWith(':')).length;
      return { tag, payload: null, query: spec.query || {}, segs, literals };
    });
    entries.sort((a, b) => b.literals - a.literals);
    return entries;
  }

  function parseRouteUrl(cfg, pathname, search) {
    const base = applicationBase;
    const trimBase = base.endsWith('/') ? base.slice(0, -1) : base;
    let rel = pathname;
    if (trimBase && (pathname === trimBase || pathname.startsWith(trimBase + '/'))) {
      rel = pathname.slice(trimBase.length) || '/';
    }
    if (!rel || rel === '/index.html') rel = '/';
    if (!rel.startsWith('/')) rel = '/' + rel;
    if (rel.length > 1 && rel.endsWith('/')) rel = rel.slice(0, -1);
    const parts = rel === '/' ? [] : rel.slice(1).split('/').map((p) => { try { return decodeURIComponent(p); } catch { return p; } });
    const params = new URLSearchParams(search || '');
    for (const { tag, payload: hasDeclaredPayload, query: qSpec, segs } of routeSpecs(cfg)) {
      if (segs.length !== parts.length) continue;
      const payload = {};
      let ok = true;
      for (let i = 0; i < segs.length; i++) {
        if (segs[i].startsWith(':')) payload[segs[i].slice(1)] = parts[i];
        else if (segs[i] !== parts[i]) { ok = false; break; }
      }
      if (!ok) continue;
      for (const [qk, qDef] of Object.entries(qSpec)) {
        const field = (qDef && typeof qDef === 'object') ? qDef.field : qDef;
        const kind = (qDef && typeof qDef === 'object') ? qDef.kind : 'text';
        if (!params.has(qk)) {
          payload[field] = null;
        } else {
          const raw = params.get(qk);
          if (kind === 'number') {
            let parsed;
            try { parsed = JSON.parse(raw); } catch { ok = false; break; }
            if (typeof parsed !== 'number' || !Number.isFinite(parsed)) { ok = false; break; }
            payload[field] = parsed;
          } else if (kind === 'bool') {
            if (raw !== 'true' && raw !== 'false') { ok = false; break; }
            payload[field] = raw === 'true';
          } else {
            payload[field] = raw;
          }
        }
      }
      if (!ok) continue;
      const usePayload = hasDeclaredPayload !== null ? hasDeclaredPayload : Object.keys(payload).length > 0;
      return { route: { tag, value: usePayload ? payload : null } };
    }
    if (cfg && cfg.fallback) return { route: { tag: cfg.fallback, value: null } };
    return { route: null };
  }

  function formatRouteUrl(cfg, route) {
    const base = applicationBase;
    const trimBase = base.endsWith('/') ? base.slice(0, -1) : base;
    if (!cfg || !cfg.routes || !route) return base;
    const spec = routeSpecs(cfg).find((entry) => entry.tag === route.tag);
    if (!spec) return base;
    const val = (route && route.value) || {};
    const path = spec.segs.length === 0
      ? '/'
      : '/' + spec.segs.map((s) => (s.startsWith(':') ? encodeURIComponent(String(val[s.slice(1)] ?? '')) : s)).join('/');
    const q = new URLSearchParams();
    for (const [qk, qDef] of Object.entries(spec.query || {})) {
      const field = (qDef && typeof qDef === 'object') ? qDef.field : qDef;
      if (val[field] !== null && val[field] !== undefined && val[field] !== '') q.set(qk, String(val[field]));
    }
    const qs = q.toString();
    return trimBase + path + (qs ? `?${qs}` : '');
  }

