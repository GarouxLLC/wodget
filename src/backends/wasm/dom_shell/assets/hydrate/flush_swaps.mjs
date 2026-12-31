  function flushSwaps(markHydrated = true) {
    const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
    if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_FLUSH_SWAPS__ === 'function') {
      registerBrokerSwapAdmitter();
      globalThis.__WODGET_FLUSH_SWAPS__(rootEl);
    } else if (typeof document !== 'undefined') {
      const allowUnsentineled = document.readyState !== 'loading';
      const matchesPrefix = (el) => {
        const p = el.getAttribute('data-wodget-prefix') || '';
        if (p) return Boolean(domPrefix) && p === domPrefix;
        return !domPrefix || rootEl === document.getElementById('app');
      };
      const swapTokenRe = /^[A-Za-z0-9_-]{1,64}$/;
      for (const tpl of document.querySelectorAll('template[data-wodget-swap]')) {
        const slotId = tpl.getAttribute('data-wodget-swap');
        if (!slotId || !swapTokenRe.test(slotId)) continue;
        if (!matchesPrefix(tpl)) continue;
        const tplPrefix = tpl.getAttribute('data-wodget-prefix') || '';
        if (tplPrefix && !swapTokenRe.test(tplPrefix)) continue;
        const sentinelSel = tplPrefix
          ? `meta[data-wodget-swap-end="${slotId}"][data-wodget-prefix="${tplPrefix}"]`
          : `meta[data-wodget-swap-end="${slotId}"]`;
        let sentinel = null;
        for (const m of document.querySelectorAll(sentinelSel)) {
          if ((m.getAttribute('data-wodget-prefix') || '') === tplPrefix) {
            sentinel = m;
            break;
          }
        }
        if (!allowUnsentineled && !sentinel) continue;
        let slot = hostSurfaceSlots.get(slotId) || null;
        if (!slot && hostSurfaceSlots.size === 0 && rootEl && typeof rootEl.querySelectorAll === 'function') {
          for (const cand of rootEl.querySelectorAll(`[data-wodget-slot="${slotId}"]`)) {
            if (hasSlotAncestorWithin(cand, rootEl)) continue;
            slot = cand;
            break;
          }
        }
        if (slot) {
          try {
            validateSwapFragmentWithBroker(slotId, tpl.content);
          } catch (swapErr) {
            tpl.remove();
            if (sentinel) sentinel.remove();
            throw swapErr;
          }
          recordStrictSwapRollback(slot, tpl, sentinel);
          preHydrateJournal.swapSlot(rootEl, slot, tpl.content);
          tpl.remove();
          if (sentinel) sentinel.remove();
        }
      }
      for (const meta of document.querySelectorAll('meta[data-wodget-swap-end]')) {
        if (matchesPrefix(meta)) meta.remove();
      }
    }
    if (markHydrated) {
      finalizeHydratedRoot();
    }
  }

  function replayPrefixMatches(el, domPrefix) {
    const p = el.getAttribute('data-wodget-prefix') || '';
    if (confirmReplay) {
      return domPrefix ? (p === domPrefix) : !p;
    }
    if (p) return Boolean(domPrefix) && p === domPrefix;
    return !domPrefix || (typeof document !== 'undefined' && rootEl === document.getElementById('app'));
  }

