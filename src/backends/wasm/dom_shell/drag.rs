//! Pointer & keyboard drag-and-drop adapter chunk (`has_drag`).

pub(super) const MOUNT_DRAG: &str = r#"
  let dragSession = null;

  // ---- Classic-Parity Pointer & Keyboard Drag & Drop (Preview + Column Highlight) ----
  function dragStyle(el, values) {
    for (const [name, value] of Object.entries(values)) el.style.setProperty(name, value, 'important');
  }

  function makeDragOverlayRoot() {
    const host = document.createElement('div');
    host.className = 'lab-drag-layer';
    host.setAttribute('aria-hidden', 'false');
    dragStyle(host, { all: 'initial', display: 'contents', visibility: 'visible', opacity: '1', 'pointer-events': 'none' });
    const shadow = host.attachShadow({ mode: 'open' });
    document.body.appendChild(host);
    return { host, shadow };
  }

  function makeSafeDragClone(sourceEl) {
    const origin = (sourceEl.closest && sourceEl.closest('[data-drag-preview]')) || sourceEl;
    if (origin.matches('canvas,video,audio,iframe,object') || origin.querySelector('canvas,video,audio,iframe,object')) {
      const fb = document.createElement('div');
      fb.textContent = sourceEl.getAttribute('aria-label') || sourceEl.textContent || 'Item';
      fb.className = 'lab-drag-fallback';
      dragStyle(fb, { background: '#fff', color: '#222', padding: '8px', border: '1px solid #888' });
      fb.inert = true;
      fb.setAttribute('aria-hidden', 'true');
      return fb;
    }
    const clone = origin.cloneNode(true);
    const originals = [origin, ...origin.querySelectorAll('*')];
    const cloned = [clone, ...clone.querySelectorAll('*')];
    clone.inert = true;
    for (let i = 0; i < cloned.length; i++) {
      const el = cloned[i], orig = originals[i];
      if (!orig) continue;
      const cs = getComputedStyle(orig);
      for (const name of cs) el.style.setProperty(name, cs.getPropertyValue(name));
      el.style.animation = 'none';
      el.style.transition = 'none';
      el.style.setProperty('pointer-events', 'none', 'important');
      for (const a of Array.from(el.attributes)) {
        if (a.name === 'id' || a.name === 'for' || a.name.startsWith('aria-') || a.name.startsWith('data-') || a.name.startsWith('on') || a.name === 'autofocus') {
          el.removeAttribute(a.name);
        }
      }
      if (el.matches('input,textarea,select,button')) el.disabled = true;
      el.setAttribute('tabindex', '-1');
    }
    clone.setAttribute('aria-hidden', 'true');
    return clone;
  }

  function resolveDragSurface(el) {
    const sourceActor = nodeActorIdx(el);
    if (sourceActor < 0) return null;
    const actorRoot = findContainingActorRoot(sourceActor, el);
    if (!actorRoot) return null;
    const declared = el.closest ? el.closest('[data-drag-surface]') : null;
    const explicitSurface = Boolean(declared && actorRoot.contains(declared) && nodeActorIdx(declared) === sourceActor);
    const surfaceEl = explicitSurface ? declared : actorRoot;
    return { sourceActor, actorRoot, surfaceEl, explicitSurface };
  }

  function clearDragVisuals(sourceActor) {
    if (!Number.isInteger(sourceActor) || sourceActor < 0) return;
    for (const n of actorNodesMap(sourceActor).values()) {
      if (n.nodeType === 1 && nodeActorIdx(n) === sourceActor) {
        n.removeAttribute('data-dragging');
        n.removeAttribute('data-drag-over');
      }
    }
  }

  function setDragTargetOver(session, targetEl) {
    if (session.targetEl === targetEl) return;
    if (session.targetEl) session.targetEl.removeAttribute('data-drag-over');
    session.targetEl = targetEl || null;
    if (session.targetEl) {
      session.targetEl.setAttribute('data-drag-over', 'true');
      if (session.statusEl) {
        const label = session.targetEl.getAttribute('aria-label') || session.targetEl.dataset.dragLabel || 'destination';
        session.statusEl.textContent = `Move to ${label}. Drop to apply; Escape to cancel.`;
      }
    }
  }

  function hitTestDragTarget(session, clientX, clientY) {
    const sourceActor = session.sourceActor;
    if (!Number.isInteger(sourceActor) || sourceActor < 0) return null;
    const searchRoots = session.explicitSurface && session.surfaceEl
      ? [session.surfaceEl]
      : Array.from(actorRoots.get(sourceActor) || []).filter(isActiveActorRoot);
    if (!searchRoots.length) return null;
    const rawSourceCol = session.sourceEl.closest('[data-drag-target]');
    const sourceCol = (rawSourceCol && nodeActorIdx(rawSourceCol) === sourceActor) ? rawSourceCol : null;
    const isEligible = (el) => {
      if (!el || !el.hasAttribute || !el.hasAttribute('data-drag-target')) return false;
      if (nodeActorIdx(el) !== sourceActor) return false;
      if (el === sourceCol) return false;
      if (el.getAttribute('data-drag-disabled') === 'true') return false;
      return true;
    };
    let cur = document.elementFromPoint(clientX, clientY);
    while (cur && searchRoots.some((s) => s.contains(cur))) {
      if (isEligible(cur)) return cur;
      cur = cur.parentElement;
    }
    for (const surface of searchRoots) {
      const candidates = surface.querySelectorAll('[data-drag-target]');
      for (const el of candidates) {
        if (!isEligible(el)) continue;
        const r = el.getBoundingClientRect();
        if (r.width > 0 && r.height > 0 && clientX >= r.left && clientX <= r.right && clientY >= r.top && clientY <= r.bottom) {
          return el;
        }
      }
    }
    return null;
  }

  function cancelDragSession() {
    if (!dragSession) return;
    const s = dragSession;
    dragSession = null;
    if (s.abort) s.abort.abort();
    if (s.previewEl) s.previewEl.remove();
    if (s.overlayHost) s.overlayHost.remove();
    if (s.sourceEl && s.sourceEl.removeAttribute) s.sourceEl.removeAttribute('data-dragging');
    if (s.targetEl && s.targetEl.removeAttribute) s.targetEl.removeAttribute('data-drag-over');
    clearDragVisuals(s.sourceActor);
  }

  function dispatchDragDrop(srcId, tgtId, actorIdx = null) {
    cancelDragSession();
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked()) return;
    const ex = getActorExports(actorIdx);
    if (!ex) return;
    const w = new BW(16);
    w.u8(1); w.u32(srcId); w.u32(tgtId);
    try {
      const r = callWasm(ex, 'actor', 'actor_dispatch_event', w.out());
      stats.eventCount += 1;
      if (r.rc >= 0) applyFrame(r.out, null, false, isPerActor ? actorIdx : null);
    } catch (err) {
      if (isPerActor && actorIdx !== null && actorIdx !== undefined) {
        isolateActorFault(actorIdx, 'actor_dispatch_event', String(err && err.message || err));
      } else {
        throw err;
      }
    }
  }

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
    if (isHydrationGateBlocked()) {
      stageAuxBinding('drag', nodeActorIdx(el), id, el, (targetEl) => bindDrag(targetEl, id));
      return;
    }
    el._dragBound = true;

    el.addEventListener('dragstart', (e) => {
      if (stats.disposed || strictHydrationHold) return;
      if (isHydrationGateBlocked()) return;
      if (!el.hasAttribute('data-drag-source') || el.disabled) return;
      e.preventDefault();
    }, { signal: shellDomAbort.signal });

    el.addEventListener('pointerdown', (e) => {
      if (stats.disposed || strictHydrationHold) return;
      if (isHydrationGateBlocked()) return;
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
        if (hit && hit._wid && nodeActorIdx(hit) === session.sourceActor) dispatchDragDrop(session.srcId, hit._wid, session.sourceActor);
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
      if (stats.disposed || strictHydrationHold) return;
      if (isHydrationGateBlocked()) return;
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
          if (tgt && tgt._wid && nodeActorIdx(tgt) === dragSession.sourceActor) dispatchDragDrop(dragSession.srcId, tgt._wid, dragSession.sourceActor);
          else cancelDragSession();
        } else if (dragSession.targets.length) {
          const delta = (e.key === 'ArrowDown' || e.key === 'ArrowRight') ? 1 : -1;
          dragSession.targetIdx = (dragSession.targetIdx + delta + dragSession.targets.length) % dragSession.targets.length;
          setDragTargetOver(dragSession, dragSession.targets[dragSession.targetIdx]);
        }
      }
    }, { signal: shellDomAbort.signal });
  }
"#;
