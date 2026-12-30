
  serviceHandlers.push(tryActivation);
  function tryActivation(ef,adapter,cfg,arg,triggerEvent) {
    if (adapter === 'external_open') return (async () => {
      const validHref = validateExternalUrl(cfg, arg);
      if (!validHref) {
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', 'EXTERNAL_URL');
        return;
      }
      if (!(await allowNavigation())) {
        deliverError(ef.id, 'cancelled', 'navigation blocked');
        return;
      }
      if (typeof hostTarget === 'function' && !hostTarget(ef.id,HOST_LIVE)) return;
      if (typeof hostEnv.externalOpen === 'function') hostEnv.externalOpen(validHref);
      else window.open(validHref, '_blank', 'noopener,noreferrer');
      deliverJson(ef.id, {});
      return;
    })();
    if (adapter === 'clipboard_write' || adapter === 'print_page') return (async () => {
      const reply = await runActivationService(adapter, arg, triggerEvent || activeNativeEvent);
      deliverJson(ef.id, reply);
      return;
    })();
  }
