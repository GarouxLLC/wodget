  function clearReplayScripts(domPrefix) {
    if (typeof document === 'undefined') return;
    for (const scriptEl of document.querySelectorAll('script[type="application/json"][data-wodget-replay], script[type="application/wodget-replay+json"]')) {
      const tag = scriptEl.getAttribute('data-wodget-replay') || '';
      const isPerActorTag = /^a\d+$/.test(tag);
      const matches = isPerActorTag
        ? replayPrefixMatches(scriptEl, domPrefix)
        : (domPrefix ? (tag === domPrefix) : (!tag || tag === 'true'));
      if (matches) scriptEl.remove();
    }
  }

  function clearSwapTemplates(domPrefix) {
    if (typeof document === 'undefined') return;
    const matchesPrefix = (el) => {
      const p = el.getAttribute('data-wodget-prefix') || '';
      if (p) return Boolean(domPrefix) && p === domPrefix;
      return !domPrefix || rootEl === document.getElementById('app');
    };
    for (const el of document.querySelectorAll('template[data-wodget-swap], meta[data-wodget-swap-end]')) {
      if (matchesPrefix(el)) el.remove();
    }
  }

