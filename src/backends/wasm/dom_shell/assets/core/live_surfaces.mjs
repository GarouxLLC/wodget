    if (typeof hostEnv.surfaces !== 'object' || Array.isArray(hostEnv.surfaces)) {
      missingSurface('hostEnv.surfaces must be an object mapping slot IDs to DOM elements');
    }
    const bound = [];
    const seenEls = new Set();
    for (const s of declaredSurfaces) {
      const slotId = s.slot_id;
      if (!Object.prototype.hasOwnProperty.call(hostEnv.surfaces, slotId)) {
        missingSurface(`missing hostEnv.surfaces entry for slot "${slotId}"`);
      }
      const el = hostEnv.surfaces[slotId];
      const isDomEl = Boolean(el && typeof el === 'object' && el.nodeType === 1 && typeof el.contains === 'function' && typeof el.setAttribute === 'function');
      if (!isDomEl) {
        missingSurface(`hostEnv.surfaces["${slotId}"] is not a valid DOM Element`);
      }
      if (
        el === rootEl
        || el.contains(rootEl)
        || (typeof document !== 'undefined' && (el === document.documentElement || el === document.body))
      ) {
        conflictingSurface(`hostEnv.surfaces["${slotId}"] must not alias or contain rootEl, documentElement, or body`);
      }
      if (mountedRoots.has(el) || el._isActorRoot || typeof el._actorIdx === 'number') {
        conflictingSurface(`hostEnv.surfaces["${slotId}"] is already mounted as a root or actor root`);
      }
      if (rootEl.isConnected && !el.isConnected) {
        invalidSurface(`hostEnv.surfaces["${slotId}"] is detached while rootEl is connected`);
      }
      if (seenEls.has(el)) {
        conflictingSurface(`duplicate DOM element supplied for slot "${slotId}"`);
      }
      seenEls.add(el);
      bound.push({ slotId, actorIdx: s.actor_idx, el });
    }
    for (let i = 0; i < bound.length; i++) {
      for (let j = i + 1; j < bound.length; j++) {
        const a = bound[i];
        const b = bound[j];
        if (a.el === b.el) {
          conflictingSurface(`slots "${a.slotId}" and "${b.slotId}" share the same DOM element`);
        }
        if (a.el.contains(b.el) || b.el.contains(a.el)) {
          shellFailure('SURFACE_NESTED', `surfaces "${a.slotId}" (actor ${a.actorIdx}) and "${b.slotId}" (actor ${b.actorIdx}) must not nest`);
        }
      }
    }
    for (const item of bound) {
      hostSurfaceSlots.set(item.slotId, item.el);
      hostSurfaceElements.add(item.el);
      mountedRoots.add(item.el);
    }
