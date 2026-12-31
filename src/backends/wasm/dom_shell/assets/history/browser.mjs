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
