  const events = new AbortController();
  let domAbort = new AbortController();

  el.setAttribute('role', 'textbox');
  el.setAttribute('aria-multiline', 'true');
  if (!el.hasAttribute('aria-label')) el.setAttribute('aria-label', 'Document editor');

  const escapeId = (s) => (typeof CSS !== 'undefined' && typeof CSS.escape === 'function'
    ? CSS.escape(String(s))
    : String(s).replace(/["\\]/g, '\\$&'));

  const sendEvent = (ev) => {
    if (!live) return;
    if (pendingUpdateEvents) pendingUpdateEvents.push(ev);
    else emit(ev);
  };

