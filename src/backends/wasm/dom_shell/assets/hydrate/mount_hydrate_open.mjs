
  let fallbackRecovery = null;

  function endFallbackRecovery() {
    if (!fallbackRecovery) return;
    const rec = fallbackRecovery;
    fallbackRecovery = null;
    if (rec.timer !== null) clearTimeout(rec.timer);
    if (rec.onControlEdit) {
      rootEl.removeEventListener('input', rec.onControlEdit, true);
      rootEl.removeEventListener('change', rec.onControlEdit, true);
    }
    if (rec.onFocusChange) {
      rootEl.removeEventListener('focusin', rec.onFocusChange, true);
    }
    preHydrateJournal.clearRoot(rootEl);
  }

  function advanceFallbackRecovery() {
    if (!fallbackRecovery || fallbackRecovery.active) return;
    const rec = fallbackRecovery;
    rec.active = true;
    rec.steps += 1;
    let remaining = 0;
    try {
      remaining = preHydrateJournal.replayPendingEdits(rootEl, getAllListeners(), rec.focus);
    } finally {
      rec.active = false;
    }
    if (
      remaining === 0 ||
      rec.steps >= 16 ||
      Date.now() >= rec.deadline ||
      (inFlightCtrl.size === 0 && liveBrokerCalls.size === 0 && timers.size === 0)
    ) {
      endFallbackRecovery();
    }
  }

  function settleFallbackRecoveryIfIdle() {
    if (
      fallbackRecovery &&
      !fallbackRecovery.active &&
      inFlightCtrl.size === 0 &&
      liveBrokerCalls.size === 0 &&
      timers.size === 0
    ) {
      endFallbackRecovery();
    }
  }

  function finalizeHydratedRoot() {
    if (rootEl.dataset) rootEl.dataset.wodgetHydrated = 'true';
    if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_STOP_STREAM_SWAP__ === 'function') {
      globalThis.__WODGET_STOP_STREAM_SWAP__(rootEl);
    }
    preHydrateJournal.cleanupIfDone();
  }

