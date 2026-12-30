      rootEl.replaceChildren();
      clearHostSurfaceElements(false);
      layoutSlots.clear();
      await resetActorInstance();
      stats.hydrationFallback = true;
      mountCsrFallback(domPrefix, savedFocus);
    }
  }

  function mountCsrFallback(domPrefix, savedFocus) {
    mountLayoutSkeletonIfNeeded();
    loadActorProgramIfNeeded();
    setActorDomPrefix(domPrefix || null);
    const hasPendingEdits = preHydrateJournal.hasEdits(rootEl);
    const hasPendingCidRestore = hasPendingEdits || Boolean(savedFocus && savedFocus.cid);
    if (hasPendingCidRestore) {
      const onControlEdit = (ev) => {
        if (preHydrateJournal.isReplaying() || !fallbackRecovery) return;
        const target = ev && ev.target;
        if (fallbackRecovery.focus && fallbackRecovery.focus.cid) {
          fallbackRecovery.focus.cid = null;
        }
        const remaining = preHydrateJournal.supersedeControl(rootEl, target);
        if (remaining === 0) endFallbackRecovery();
      };
      const onFocusChange = (ev) => {
        if (preHydrateJournal.isReplaying() || !fallbackRecovery) return;
        const focus = fallbackRecovery.focus;
        if (!focus || !focus.cid) return;
        const target = ev && ev.target;
        const targetCid = target && target.getAttribute ? target.getAttribute('data-wodget-cid') : null;
        if (targetCid !== focus.cid) {
          focus.cid = null;
        }
      };
      rootEl.addEventListener('input', onControlEdit, true);
      rootEl.addEventListener('change', onControlEdit, true);
      rootEl.addEventListener('focusin', onFocusChange, true);
      fallbackRecovery = {
        focus: savedFocus,
        steps: 0,
        deadline: Date.now() + 5000,
        active: false,
        onControlEdit,
        onFocusChange,
        timer: setTimeout(endFallbackRecovery, 5000),
      };
