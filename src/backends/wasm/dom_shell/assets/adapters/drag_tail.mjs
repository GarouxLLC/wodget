  function activateDragVisuals(session) {
    if (session.active) return;
    session.active = true;
    session.sourceEl.setAttribute('data-dragging', 'true');
    const overlay = makeDragOverlayRoot();
    session.overlayHost = overlay.host;
    const statusEl = document.createElement('div');
    statusEl.className = 'lab-drag-status';
    dragStyle(statusEl, { position: 'fixed', width: '1px', height: '1px', overflow: 'hidden', 'clip-path': 'inset(50%)' });
    statusEl.setAttribute('role', 'status');
    statusEl.setAttribute('aria-live', 'polite');
    statusEl.textContent = 'Picked up item. Drag to a destination column or use arrow keys.';
    overlay.shadow.appendChild(statusEl);
    session.statusEl = statusEl;
    if (!session.keyboard) {
      const origin = (session.sourceEl.closest && session.sourceEl.closest('[data-drag-preview]')) || session.sourceEl;
      const clone = makeSafeDragClone(session.sourceEl);
      clone.classList.add('lab-drag-overlay');
      dragStyle(clone, {
        position: 'fixed',
        'z-index': '2147483647',
        'pointer-events': 'none',
        opacity: '.9',
        'box-shadow': '0 8px 24px #0003',
        margin: '0',
      });
      clone.style.width = `${origin.getBoundingClientRect().width}px`;
      clone.style.left = `${session.x + 12}px`;
      clone.style.top = `${session.y + 12}px`;
      overlay.shadow.appendChild(clone);
      session.previewEl = clone;
    }
  }

  function bindDrag(el, id) {
    if (el._dragBound) return;
    if (isBlocked()) {
      stageAuxBinding('drag', nodeActorIdx(el), id, el, (targetEl) => bindDrag(targetEl, id));
      return;
    }
    el._dragBound = true;

    el.addEventListener('dragstart', (e) => {
      if (isBlocked()) return;
      if (!el.hasAttribute('data-drag-source') || el.disabled) return;
      e.preventDefault();
    }, { signal: shellDomAbort.signal });

    el.addEventListener('pointerdown', (e) => {
      if (isBlocked()) return;
      if (e.button !== 0 || !e.isPrimary) return;
      if (!el.hasAttribute('data-drag-source') || el.disabled) return;
      const resolved = resolveDragSurface(el);
      if (!resolved) return;
      const { sourceActor, surfaceEl, explicitSurface } = resolved;
      if (surfaceEl.getAttribute('data-drag-disabled') === 'true') return;
      cancelDragSession();
      const abort = new AbortController();
      const session = {
        srcId: id,
        sourceActor,
        sourceEl: el,
        surfaceEl,
        explicitSurface,
        keyboard: false,
        active: false,
        pointerId: e.pointerId,
        startX: e.clientX,
        startY: e.clientY,
        x: e.clientX,
        y: e.clientY,
        targetEl: null,
        targets: [],
        targetIdx: -1,
        previewEl: null,
        overlayHost: null,
        statusEl: null,
        abort,
      };
      dragSession = session;
      try { el.setPointerCapture(e.pointerId); } catch {}
      const sig = { signal: abort.signal };
      window.addEventListener('blur', () => { if (dragSession === session) cancelDragSession(); }, sig);
      el.addEventListener('pointermove', (mv) => {
        if (dragSession !== session || mv.pointerId !== session.pointerId) return;
        session.x = mv.clientX;
        session.y = mv.clientY;
        if (!session.active && Math.hypot(session.x - session.startX, session.y - session.startY) >= 5) {
          activateDragVisuals(session);
        }
        if (session.active) {
          mv.preventDefault();
          if (session.previewEl) {
            session.previewEl.style.left = `${session.x + 12}px`;
            session.previewEl.style.top = `${session.y + 12}px`;
          }
          const hit = hitTestDragTarget(session, session.x, session.y);
          setDragTargetOver(session, hit);
        }
      }, sig);
      el.addEventListener('pointerup', (up) => {
        if (dragSession !== session || up.pointerId !== session.pointerId) return;
        if (!session.active) { cancelDragSession(); return; }
        const hit = hitTestDragTarget(session, up.clientX, up.clientY) || session.targetEl;
        if (hit && hit._wid && nodeActorIdx(hit) === session.sourceActor) finishDragDrop(session.srcId, hit._wid, session.sourceActor);
        else cancelDragSession();
      }, sig);
      el.addEventListener('pointercancel', (ce) => {
        if (dragSession === session && ce.pointerId === session.pointerId) cancelDragSession();
      }, sig);
      el.addEventListener('lostpointercapture', (le) => {
        if (dragSession === session && le.pointerId === session.pointerId) cancelDragSession();
      }, sig);
    }, { signal: shellDomAbort.signal });

    el.addEventListener('keydown', (e) => {
      if (isBlocked()) return;
      if (!el.hasAttribute('data-drag-source') || el.disabled) return;
      if ((e.key === ' ' || e.code === 'Space') && !dragSession) {
        const resolved = resolveDragSurface(el);
        if (!resolved) return;
        const { sourceActor, surfaceEl, explicitSurface } = resolved;
        if (surfaceEl.getAttribute('data-drag-disabled') === 'true') return;
        e.preventDefault();
        stats.syncPreventCount += 1;
        const rawSourceCol = el.closest('[data-drag-target]');
        const sourceCol = (rawSourceCol && nodeActorIdx(rawSourceCol) === sourceActor) ? rawSourceCol : null;
        const targetRoots = explicitSurface
          ? [surfaceEl]
          : Array.from(actorRoots.get(sourceActor) || []).filter(isActiveActorRoot);
        const allTargets = [];
        for (const tRoot of targetRoots) {
          for (const n of tRoot.querySelectorAll('[data-drag-target]')) {
            if (n._wid && n !== sourceCol && nodeActorIdx(n) === sourceActor && n.getAttribute('data-drag-disabled') !== 'true') {
              allTargets.push(n);
            }
          }
        }
        if (!allTargets.length) return;
        const abort = new AbortController();
        const session = {
          srcId: id,
          sourceActor,
          sourceEl: el,
          surfaceEl,
          explicitSurface,
          keyboard: true,
          active: false,
          pointerId: -1,
          startX: 0,
          startY: 0,
          x: 0,
          y: 0,
          targetEl: null,
          targets: allTargets,
          targetIdx: 0,
          previewEl: null,
          overlayHost: null,
          statusEl: null,
          abort,
        };
        dragSession = session;
        activateDragVisuals(session);
        setDragTargetOver(session, allTargets[0]);
      } else if (dragSession && dragSession.keyboard && dragSession.srcId === id && dragSession.sourceEl === el && /^(Arrow(Down|Right|Up|Left)|Enter| |Escape)$/.test(e.key)) {
        e.preventDefault();
        stats.syncPreventCount += 1;
        if (e.key === 'Escape') {
          cancelDragSession();
        } else if (e.key === 'Enter' || e.key === ' ') {
          const tgt = dragSession.targetEl;
          if (tgt && tgt._wid && nodeActorIdx(tgt) === dragSession.sourceActor) finishDragDrop(dragSession.srcId, tgt._wid, dragSession.sourceActor);
          else cancelDragSession();
        } else if (dragSession.targets.length) {
          const delta = (e.key === 'ArrowDown' || e.key === 'ArrowRight') ? 1 : -1;
          dragSession.targetIdx = (dragSession.targetIdx + delta + dragSession.targets.length) % dragSession.targets.length;
          setDragTargetOver(dragSession, dragSession.targets[dragSession.targetIdx]);
        }
      }
    }, { signal: shellDomAbort.signal });
  }

  return { bindDrag, cancelDragSession, cancelForActor };
}
const __wReg = globalThis[Symbol.for('wodget.lazyAdapterRegister.v1')];
if (typeof __wReg === 'function') __wReg('drag', { createDragAdapter });
