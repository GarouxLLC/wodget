//! Browser service host adapters: clipboard/print/external_open (`has_clipboard_print`)
//! and preferences/session (`has_preferences_session`).

pub(super) const TOP_LEVEL_EXTERNAL_URL: &str = r#"
function validateExternalUrl(cfg, value) {
  if (typeof value !== 'string' || enc.encode(value).length > 65536 || /[\u0000-\u0020\u007f\\]/.test(value)) {
    return null;
  }
  let url;
  try { url = new URL(value); } catch { return null; }
  const hosts = Array.isArray(cfg && cfg.hosts) ? cfg.hosts : [];
  if (url.protocol !== 'https:' || url.username || url.password || url.port || !hosts.includes(url.hostname)) {
    return null;
  }
  return url.href;
}
"#;

pub(super) const TOP_LEVEL_SERVICE_REPLIES: &str = r#"
function makeServiceOk(value) {
  return { tag: 'Ok', value };
}

function makeServiceError(code, message, retry = 'never') {
  return { tag: 'Error', value: { code, retry, message } };
}
"#;

pub(super) const MOUNT_CLIPBOARD_PRINT_HELPERS: &str = r#"
  function runActivationService(adapter, arg, nativeEvent) {
    if (adapter === 'print_page' && config.target === 'wasm-embed') {
      return Promise.resolve(makeServiceError('denied', 'print_page is not allowed in embedded shared-document mode.'));
    }
    const isTrusted = Boolean(nativeEvent && nativeEvent.isTrusted);
    const isActive = Boolean(navigator.userActivation && navigator.userActivation.isActive);
    if (!isTrusted || !isActive) {
      return Promise.resolve(makeServiceError('activation_required', 'A new native user activation is required.'));
    }
    const isClipboard = adapter === 'clipboard_write';
    const hasHook = isClipboard
      ? Boolean(hostEnv.clipboard && typeof hostEnv.clipboard.writeText === 'function')
      : Boolean(hostEnv.print && typeof hostEnv.print === 'function');
    const hasNative = isClipboard
      ? Boolean(navigator.clipboard && typeof navigator.clipboard.writeText === 'function')
      : typeof window.print === 'function';
    if (!hasHook && !hasNative) {
      return Promise.resolve(makeServiceError('unsupported', 'This browser service is unavailable.'));
    }
    const mapError = (err) => {
      if (err && (err.name === 'NotAllowedError' || err.name === 'SecurityError')) {
        return makeServiceError('denied', 'The browser refused this operation.');
      }
      return makeServiceError('io_failure', String((err && err.message) || err || 'service error'));
    };
    try {
      const res = isClipboard
        ? (hasHook ? hostEnv.clipboard.writeText(String((arg && arg.text) ?? '')) : navigator.clipboard.writeText(String((arg && arg.text) ?? '')))
        : (hasHook ? hostEnv.print() : window.print());
      return Promise.resolve(res).then(() => makeServiceOk(isClipboard ? 'copied' : 'requested'), mapError);
    } catch (err) {
      return Promise.resolve(mapError(err));
    }
  }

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
"#;

pub(super) const HOST_OP_CLIPBOARD_PRINT: &str = r#"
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
"#;

pub(super) const HOST_OP_PREFERENCES_SESSION: &str = r#"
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
"#;
