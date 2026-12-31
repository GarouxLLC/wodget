  function syncExternalLink(el) {
    if (!el._externalClickBound) {
      if (isHydrationGateBlocked()) {
        stageAuxBinding('external', nodeActorIdx(el), el._wid, el, attachExternalClick);
      } else {
        attachExternalClick(el);
      }
    }
    const op = el.dataset.externalOp;
    if (!op) {
      if (el._rawExternalHref !== undefined) {
        el.removeAttribute('href');
      }
      return;
    }
    const actorIdx = nodeActorIdx(el);
    const rawHref = el._rawExternalHref !== undefined ? el._rawExternalHref : el.getAttribute('href');
    if (el._rawExternalHref === undefined && rawHref !== null) {
      el._rawExternalHref = rawHref;
    }
    if (actorIdx < 0) {
      el.removeAttribute('href');
      if (activePendingDomSync) activePendingDomSync.set(el, syncExternalLink);
      return;
    }
    const opAllowed = brokerAdmitHostOp(actorIdx, op);
    const hOp = opAllowed && config.host_ops && Object.prototype.hasOwnProperty.call(config.host_ops, op)
      ? config.host_ops[op]
      : null;
    const validHref = (hOp && hOp.adapter === 'external_open' && typeof rawHref === 'string')
      ? validateExternalUrl(hOp.configuration, rawHref)
      : null;
    if (validHref) {
      el.setAttribute('href', validHref);
    } else {
      el.removeAttribute('href');
      if (typeof rawHref === 'string' && rawHref.length > 0) {
        stats.blockedAttacks += 1;
        recordError('denied', 'EXTERNAL_URL');
      }
    }
    function attachExternalClick(el) {
      if (!el || el._externalClickBound) return;
      el._externalClickBound = true;
      const onExtClick = (e) => {
        if (stats.disposed || strictHydrationHold) return;
        if (isHydrationGateBlocked()) return;
        if (actorListenersMap(nodeActorIdx(el)).has(`${el._wid}:click`)) return;
        const op = el.dataset.externalOp;
        if (!op) return;
        e.preventDefault();
        stats.syncPreventCount += 1;
        const opAllowed = brokerAdmitHostOp(nodeActorIdx(el), op);
        const hOp = opAllowed && config.host_ops && Object.prototype.hasOwnProperty.call(config.host_ops, op)
          ? config.host_ops[op]
          : null;
        if (!hOp || hOp.adapter !== 'external_open') {
          el.removeAttribute('href');
          stats.blockedAttacks += 1;
          recordError('denied', 'EXTERNAL_URL');
          return;
        }
        const rawHref = el._rawExternalHref !== undefined ? el._rawExternalHref : (el.getAttribute('href') || '');
        const validHref = validateExternalUrl(hOp.configuration, rawHref);
        if (!validHref) {
          el.removeAttribute('href');
          stats.blockedAttacks += 1;
          recordError('denied', 'EXTERNAL_URL');
          return;
        }
        void (async () => {
          if (!(await allowNavigation())) return;
          if (typeof hostEnv.externalOpen === 'function') hostEnv.externalOpen(validHref);
          else window.open(validHref, '_blank', 'noopener,noreferrer');
        })();
      };
      el._externalClickFn = onExtClick;
      el.addEventListener('click', onExtClick, { signal: shellDomAbort.signal });
    }
  }
