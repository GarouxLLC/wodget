
  serviceHandlers.push(tryPreferencesOrSession);
  function tryPreferencesOrSession(ef,adapter,cfg,arg,triggerEvent) {
    if (adapter === 'preference_read' || adapter === 'preference_write') return (async () => {
      const actorName = (Array.isArray(config.actor_names) && typeof ef.actor === 'number' && typeof config.actor_names[ef.actor] === 'string')
        ? config.actor_names[ef.actor]
        : String(ef.actor ?? 0);
      const scopePart = cfg.scope === 'application' ? ['application'] : ['actor', actorName];
      const k = config.target === 'wasm-embed'
        ? JSON.stringify(['interface-pn-preference', config.approval_digest ?? null, cfg.namespace, cfg.session, cfg.version, scopePart, cfg.key])
        : JSON.stringify(['interface-preference', cfg.namespace, cfg.session, cfg.version, scopePart, cfg.key]);
      const maxBytes = (typeof cfg.max_bytes === 'number' && Number.isFinite(cfg.max_bytes) && cfg.max_bytes > 0)
        ? cfg.max_bytes
        : null;
      try {
        if (adapter === 'preference_write') {
          const encoded = JSON.stringify({ value: arg });
          if (maxBytes !== null && enc.encode(encoded).length > maxBytes) {
            deliverError(ef.id, 'budget', 'VALUE_REJECTED');
            return;
          }
          sessionStorage.setItem(k, encoded);
          deliverJson(ef.id, encoded);
        } else {
          const raw = sessionStorage.getItem(k);
          if (raw === null) {
            deliverJson(ef.id, { value: null });
            return;
          }
          if (maxBytes !== null && enc.encode(raw).length > maxBytes) {
            deliverError(ef.id, 'budget', 'VALUE_REJECTED');
            return;
          }
          deliverJson(ef.id, raw);
        }
      } catch {
        deliverError(ef.id, 'unavailable', 'PREFERENCE_UNAVAILABLE');
      }
      return;
    })();
    if (adapter === 'session_info') return (async () => {
      if (hostEnv.session && typeof hostEnv.session.info === 'function') {
        deliverJson(ef.id, await hostEnv.session.info());
      } else {
        deliverJson(ef.id, { available: sessionStorage.getItem('interface-signed-out') !== 'yes', principal: 'user:local:synthetic-user', name: 'Synthetic member' });
      }
      return;
    })();
    if (adapter === 'session_end') return (async () => {
      if (hostEnv.session && typeof hostEnv.session.end === 'function') {
        await hostEnv.session.end();
      } else {
        sessionStorage.setItem('interface-signed-out', 'yes');
      }
      deliverJson(ef.id, {});
      return;
    })();
  }
