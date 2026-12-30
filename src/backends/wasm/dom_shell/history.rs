//! History, route URL formatting, and navigation-guard adapters (`has_history`).

pub(super) const MOUNT_HISTORY_HELPERS: &str = r#"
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
"#;

pub(super) const MOUNT_HISTORY_PER_ACTOR_HELPERS: &str = r#"
  function registerReplayHistoryWatcher(ef, entry) {
    const replayHostOp = config.host_ops && Object.prototype.hasOwnProperty.call(config.host_ops, ef.op)
      ? config.host_ops[ef.op]
      : null;
    const replayHostOpAllowed = brokerAdmitHostOp(ef.actor, ef.op);
    if (entry.kind === 'ok' && replayHostOp && replayHostOp.adapter === 'history_watch' && replayHostOpAllowed) {
      historyWatchers.set(ef.id, { op: ef.op, cfg: replayHostOp.configuration || {} });
      markShellEffectPersistent(ef.id);
      return true;
    }
    return false;
  }

  function clearActorHistoryWatchers(actorIdx) {
    for (const id of Array.from(historyWatchers.keys())) {
      const meta = shellEffectMeta.get(id);
      if (meta && meta.actorIdx === actorIdx) {
        historyWatchers.delete(id);
      }
    }
  }
"#;

pub(super) const ALLOW_NAV_STUB: &str = r#"
  async function allowNavigation() { return true; }
"#;

pub(super) const HOST_VIEW_NAVIGATION_GUARD: &str = r#"
  viewFactories.push(mountNavigationGuard);
  function mountNavigationGuard(el,adapter,cfg,getLid,dispatchJsonEvent) {
    if (adapter === 'navigation_guard') {
      let cur = { dirty: false, answer: 0, allow: false }, pending = null;
      const g = {
        ask() {
          if (stats.disposed || strictHydrationHold) return Promise.resolve(false);
          if (isHydrationGateBlocked()) return Promise.resolve(false);
          if (!cur.dirty) return Promise.resolve(true);
          if (pending) return Promise.resolve(false);
          return new Promise((resolve) => {
            const id = ++guardSeq; pending = { id, resolve };
            queueMicrotask(() => { if (pending && pending.id === id) dispatchJsonEvent(getLid(), { id }); });
          });
        },
      };
      navGuards.add(g);
      return {
        update(v) { cur = v || cur; if (pending && cur.answer === pending.id) { const p = pending; pending = null; p.resolve(!!cur.allow); } },
        dispose() { navGuards.delete(g); if (pending) { const p = pending; pending = null; p.resolve(false); } },
      };
    }
  }
"#;

pub(super) const HOST_OP_HISTORY: &str = r#"
  serviceHandlers.push(tryHistory);
  function tryHistory(ef,adapter,cfg,arg,triggerEvent) {
    if (adapter === 'history_watch') return (async () => {
      historyWatchers.set(ef.id, { op: ef.op, cfg });
      markShellEffectPersistent(ef.id);
      const loc = historyApi.location();
      deliverJson(ef.id, parseRouteUrl(cfg, loc.pathname, loc.search));
      return;
    })();
    if (adapter === 'history_push' || adapter === 'history_replace') return (async () => {
      if (!(await allowNavigation())) { deliverError(ef.id, 'cancelled', 'navigation blocked'); return; }
      if (typeof hostTarget === 'function' && !hostTarget(ef.id,HOST_LIVE)) return;
      const url = formatRouteUrl(cfg, arg);
      if (adapter === 'history_replace') historyApi.replaceState(url);
      else historyApi.pushState(url);
      const loc = historyApi.location();
      const next = parseRouteUrl(cfg, loc.pathname, loc.search);
      notifyHistoryWatchers();
      deliverJson(ef.id, next);
      return;
    })();
  }
"#;
