
export function createDragAdapter(ctx) {
  const {
    stats,
    shellDomAbort,
    isBlocked,
    nodeActorIdx,
    findContainingActorRoot,
    actorNodesMap,
    actorRoots,
    isActiveActorRoot,
    stageAuxBinding,
    dispatchDragDrop,
  } = ctx;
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

  function cancelForActor(actorIdx) {
    if (dragSession && dragSession.sourceActor === actorIdx) cancelDragSession();
  }

