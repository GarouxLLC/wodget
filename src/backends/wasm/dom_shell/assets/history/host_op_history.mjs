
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
