
  const openPopovers = new Set();
  let popoverDismissCtrl = null;

  function syncPopoverDismissListeners() {
    if (openPopovers.size > 0 && !popoverDismissCtrl) {
      popoverDismissCtrl = new AbortController();
      const sig = { signal: popoverDismissCtrl.signal };
      document.addEventListener('keydown', (e) => {
        if (e.key !== 'Escape' || e.defaultPrevented || e.isComposing) return;
        const top = Array.from(openPopovers).at(-1);
        if (!top || !top.isConnected || !top.matches(':popover-open')) return;
        e.preventDefault();
        e.stopPropagation();
        top.dispatchEvent(new CustomEvent('cancel', { detail: { reason: 'escape' } }));
      }, { capture: true, signal: popoverDismissCtrl.signal });
      document.addEventListener('pointerdown', (e) => {
        const top = Array.from(openPopovers).at(-1);
        if (!top || !top.isConnected || !top.matches(':popover-open')) return;
        if (top.contains(e.target)) return;
        const ownerActor = nodeActorIdx(top);
        const aid = top.dataset.anchor;
        if (aid && ownerActor >= 0) {
          const anchor = findActorElementById(ownerActor, aid);
          if (anchor && nodeActorIdx(anchor) === ownerActor && anchor.contains(e.target)) return;
        }
        top.dispatchEvent(new CustomEvent('cancel', { detail: { reason: 'backdrop' } }));
      }, sig);
    } else if (openPopovers.size === 0 && popoverDismissCtrl) {
      popoverDismissCtrl.abort();
      popoverDismissCtrl = null;
    }
  }

  function positionAnchoredPopover(el) {
    const aid = el.dataset.anchor;
    if (!aid) return;
    const ownerActor = nodeActorIdx(el);
    if (ownerActor < 0) return;
    const anchor = findActorElementById(ownerActor, aid);
    if (!anchor || nodeActorIdx(anchor) !== ownerActor) return;
    let rect = null;
    if (el.dataset.anchorSpec && typeof anchor._hostAnchor === 'function') {
      try { rect = anchor._hostAnchor(JSON.parse(el.dataset.anchorSpec)); } catch {}
    }
    if (!rect) rect = anchor.getBoundingClientRect();
    el.style.position = 'fixed';
    el.style.margin = '0';
    el.style.left = `${Math.max(8, Math.min(window.innerWidth - 220, Math.round(rect.left)))}px`;
    el.style.top = `${Math.max(8, Math.min(window.innerHeight - 80, Math.round(rect.bottom + 4)))}px`;
  }
