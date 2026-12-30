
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

  const historyApi = hostEnv.history || {
    location: () => ({ pathname: location.pathname, search: location.search }),
    pushState: (url) => history.pushState(null, '', url),
    replaceState: (url) => history.replaceState(null, '', url),
  };

  function notifyHistoryWatchers() {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked()) return;
    const loc = historyApi.location();
    for (const [id, watcher] of Array.from(historyWatchers.entries())) {
      deliverJson(id, parseRouteUrl(watcher.cfg, loc.pathname, loc.search));
    }
  }
  const onPopState = () => {
    if (stats.disposed || strictHydrationHold || isHydrationGateBlocked()) return;
    notifyHistoryWatchers();
  };
  window.addEventListener('popstate', onPopState);

  async function allowNavigation() {
    if (stats.disposed || strictHydrationHold) return false;
    if (isHydrationGateBlocked()) return false;
    for (const g of Array.from(navGuards)) {
      if (!(await g.ask())) return false;
    }
    return true;
  }

  function syncRouteHref(el) {
    const attachRouteClick = (el) => {
      if (!el || el._routeClickBound) return;
      el._routeClickBound = true;
      const onRouteClick = (e) => {
        if (stats.disposed || strictHydrationHold) return;
        if (isHydrationGateBlocked()) return;
        if (actorListenersMap(nodeActorIdx(el)).has(`${el._wid}:click`)) return;
        const clickOp = el.dataset.routeOp;
        if (!clickOp) return;
        e.preventDefault();
        stats.syncPreventCount += 1;
        const opAllowed = brokerAdmitHostOp(nodeActorIdx(el), clickOp);
        const hOp = opAllowed && config.host_ops && Object.prototype.hasOwnProperty.call(config.host_ops, clickOp)
          ? config.host_ops[clickOp]
          : null;
        if (!hOp || (hOp.adapter !== 'history_push' && hOp.adapter !== 'history_replace') || !el.dataset.routeArg) return;
        void (async () => {
          if (!(await allowNavigation())) return;
          let parsedArg;
          try { parsedArg = JSON.parse(el.dataset.routeArg); } catch { return; }
          const url = formatRouteUrl(hOp.configuration, parsedArg);
          if (hOp.adapter === 'history_replace') historyApi.replaceState(url);
          else historyApi.pushState(url);
          notifyHistoryWatchers();
        })();
      };
      el._routeClickFn = onRouteClick;
      el.addEventListener('click', onRouteClick, { signal: shellDomAbort.signal });
    };
    const op = el.dataset.routeOp;
    const arg = el.dataset.routeArg;
    if (!el._routeClickBound && op) {
      if (isHydrationGateBlocked()) {
        stageAuxBinding('route', nodeActorIdx(el), el._wid, el, attachRouteClick);
      } else {
        attachRouteClick(el);
      }
    }
    if (!op) return;
    const actorIdx = nodeActorIdx(el);
    if (actorIdx < 0) {
      el.removeAttribute('href');
      if (activePendingDomSync) activePendingDomSync.set(el, syncRouteHref);
      return;
    }
    const opAllowed = brokerAdmitHostOp(actorIdx, op);
    const hostOp = opAllowed && config.host_ops && Object.prototype.hasOwnProperty.call(config.host_ops, op)
      ? config.host_ops[op]
      : null;
    if (hostOp && (hostOp.adapter === 'history_push' || hostOp.adapter === 'history_replace') && arg) {
      try { el.setAttribute('href', formatRouteUrl(hostOp.configuration, JSON.parse(arg))); } catch {}
    } else {
      el.removeAttribute('href');
    }
  }
