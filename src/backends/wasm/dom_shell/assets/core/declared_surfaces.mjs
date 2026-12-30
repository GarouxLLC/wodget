  function initDeclaredSurfaces() {
    slotOwners.clear();
    hostSurfaceSlots.clear();
    hostSurfaceElements.clear();
    if (config.surfaces !== undefined && config.surfaces !== null && !Array.isArray(config.surfaces)) {
      invalidSurface('manifest.surfaces must be an array');
    }
    const declaredSurfaces = Array.isArray(config.surfaces) ? config.surfaces : [];
    if (declaredSurfaces.length > MAX_TOTAL_SURFACES) {
      invalidSurface(`manifest.surfaces exceeds maximum total surface count (${MAX_TOTAL_SURFACES})`);
    }
    const declaredActorCount = Number.isInteger(Number(config.actor_count)) && Number(config.actor_count) > 0
      ? Number(config.actor_count)
      : null;
    const actorSurfaceCounts = new Map();
    for (const s of declaredSurfaces) {
      if (!s || typeof s !== 'object' || Array.isArray(s)) {
        invalidSurface('manifest.surfaces entry must be an object');
      }
      if (typeof s.slot_id !== 'string' || !SLOT_ID_RE.test(s.slot_id)) {
        invalidSurface(`invalid declared surface slot_id "${String(s.slot_id ?? '')}"`);
      }
      if (!Number.isInteger(s.actor_idx) || s.actor_idx < 0 || (declaredActorCount !== null && s.actor_idx >= declaredActorCount)) {
        invalidSurface(`invalid actor_idx for declared surface "${s.slot_id}"`);
      }
      if (Array.isArray(config.actor_names) && s.actor_name !== undefined && !actorNameMatchesManifest(s.actor_idx, s.actor_name)) {
        invalidSurface(`actor_name mismatch for declared surface "${s.slot_id}"`);
      }
      if (slotOwners.has(s.slot_id)) {
        conflictingSurface(`duplicate declared surface slot "${s.slot_id}"`);
      }
      const nextActorCount = (actorSurfaceCounts.get(s.actor_idx) || 0) + 1;
      if (nextActorCount > MAX_SURFACES_PER_ACTOR) {
        invalidSurface(`actor_idx ${s.actor_idx} exceeds maximum surface count (${MAX_SURFACES_PER_ACTOR})`);
      }
      actorSurfaceCounts.set(s.actor_idx, nextActorCount);
      slotOwners.set(s.slot_id, s.actor_idx);
    }
    if (hostEnv.surfaces === undefined || hostEnv.surfaces === null) {
      registerBrokerDomSlots(declaredSurfaces, declaredActorCount);
      return;
    }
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
    registerBrokerDomSlots(declaredSurfaces, declaredActorCount);
  }

  function clearPureAncestors(node) {
    let cur = node;
    while (cur && cur._pureActor !== undefined) {
      delete cur._pureActor;
      cur = cur.parentNode;
    }
  }

  function canMutateActorNode(el, expectedActor = null) {
    if (!el) return false;
    const ownerActor = nodeActorIdx(el);
    if (ownerActor < 0) return false;
    if (expectedActor !== null && ownerActor !== expectedActor) return false;
    if (typeof el._actorIdx === 'number' && el._actorIdx !== ownerActor) return false;
    const roots = actorRoots.get(ownerActor);
    if (!roots || roots.size === 0) return false;
    // Single upward walk from `el` to an active actor root, verifying no
    // foreign `_actorIdx` sits along the ancestor chain.
    let cur = el;
    while (cur) {
      if (roots.has(cur)) {
        return isActiveActorRoot(cur);
      }
      if (cur !== el && typeof cur._actorIdx === 'number' && cur._actorIdx !== ownerActor) {
        return false;
      }
      cur = cur.parentNode;
    }
    return false;
  }

  function canMutatePatchNode(el, expectedActor = null) {
    if (!el || el._isActorRoot) return false;
    // Fast path for private newly constructed detached subtrees (Recovery Plan §3.4):
    // avoids redundant `rootEl.contains` + `subtreeHasForeignActor` walks on
    // freshly created nodes while preserving full checks on connected, moved,
    // hydrated, or externally accessible nodes.
    if (rootEl.isConnected && !el.isConnected && el._pureActor !== undefined) {
      return expectedActor !== null ? el._pureActor === expectedActor : el._pureActor === -2;
    }
    // For connected nodes the ancestor walk checks the active root as well.
    if (el.isConnected || isWithinAnyMountedRoot(el)) {
      return canMutateActorNode(el, expectedActor);
    }
    const ownerActor = nodeActorIdx(el);
    if (expectedActor !== null) {
      return ownerActor === expectedActor && !subtreeHasForeignActor(el, expectedActor);
    }
    if (ownerActor >= 0) {
      return canMutateActorNode(el, expectedActor);
    }
    return true;
  }

  function findActorElementById(actorIdx, id) {
    if (typeof id !== 'string' || !id || !Number.isInteger(actorIdx) || actorIdx < 0) return null;
    const roots = actorRoots.get(actorIdx);
    if (!roots || roots.size === 0) return null;
    const fast = typeof document !== 'undefined' && typeof document.getElementById === 'function'
      ? document.getElementById(id)
      : null;
    if (fast && isWithinActorRoots(actorIdx, fast) && nodeActorIdx(fast) === actorIdx) return fast;
    for (const actorRoot of roots) {
      if (!isActiveActorRoot(actorRoot)) continue;
      if (typeof actorRoot.querySelectorAll === 'function') {
        for (const cand of actorRoot.querySelectorAll('[id]')) {
          if (cand.id === id && nodeActorIdx(cand) === actorIdx) return cand;
        }
      }
    }
    return null;
  }

  function resolveActorTargetElement(actorIdx, t) {
    if (!Number.isInteger(actorIdx) || actorIdx < 0) return null;
    if (!hasActorRoot(actorIdx)) return null;
    if (typeof t === 'number') {
      const el = actorNodesMap(actorIdx).get(t);
      return (el && isWithinActorRoots(actorIdx, el) && nodeActorIdx(el) === actorIdx) ? el : null;
    }
    const id = typeof t === 'string' ? t : (t && typeof t.id === 'string' ? t.id : null);
    if (!id) return null;
    return findActorElementById(actorIdx, id);
  }

  function resolveAssetUrl(symbol) {
    if (typeof symbol !== 'string' || !symbol) return null;
    const entry = config.assets && Object.prototype.hasOwnProperty.call(config.assets, symbol)
      ? config.assets[symbol]
      : null;
    if (!entry || !entry.path || hasUnsafeBasePath(entry.path)) return null;
    try {
      const resolved = new URL(entry.path, assetBase);
      if (resolved.protocol !== 'http:' && resolved.protocol !== 'https:') return null;
      if (resolved.username || resolved.password) return null;
      if (allowedImageOrigins && !allowedImageOrigins.has(resolved.origin)) return null;
      return resolved.href;
    } catch {
      return null;
    }
  }

  function applyInlineStyle(el, cssText) {
    const prev = el._styleProps || new Set();
    const next = new Set();
    for (const decl of String(cssText || '').split(';')) {
      const idx = decl.indexOf(':');
      if (idx <= 0) continue;
      const prop = decl.slice(0, idx).trim();
      const val = decl.slice(idx + 1).trim();
      if (!prop) continue;
      el.style.setProperty(prop, val);
      next.add(prop);
    }
    for (const oldProp of prev) {
      if (!next.has(oldProp)) el.style.removeProperty(oldProp);
    }
    el._styleProps = next;
  }

  function clearInlineStyle(el) {
    if (el._styleProps) {
      for (const oldProp of el._styleProps) el.style.removeProperty(oldProp);
      el._styleProps.clear();
    }
  }

  function syncImgSrc(el, raw) {
    const url = resolveAssetUrl(raw);
    if (!url) {
      if (el._imgApplied !== null && el._imgApplied !== undefined) {
        el._imgRev = (el._imgRev || 0) + 1;
        el._imgApplied = null;
        el.removeAttribute('src');
      }
      return;
    }
    if (el._imgApplied === raw) return;
    const rev = (el._imgRev = (el._imgRev || 0) + 1);
    el._imgApplied = raw;
    if (el.getAttribute('src') !== url && el.src !== url) {
      el.src = url;
    }
    const notify = (loaded) => {
      if (stats.disposed || el._imgRev !== rev || !el.isConnected) return;
      if (isHydrationGateBlocked()) {
        deferredImgNotifies.push({ actorIdx: nodeActorIdx(el), run: () => notify(loaded) });
        return;
      }
      const evName = loaded ? 'load' : 'error';
      const ownerActor = nodeActorIdx(el);
      const rec = actorListenersMap(ownerActor).get(`${el._wid}:${evName}`);
      if (rec && rec.lid) dispatchJsonEventForActor(ownerActor, rec.lid, { loaded });
    };
    if (typeof el.decode === 'function') {
      el.decode().then(() => notify(true), () => notify(false));
    } else if (el.complete) {
      Promise.resolve().then(() => notify(el.naturalWidth > 0));
    } else {
      el.addEventListener('load', () => notify(true), { once: true, signal: shellDomAbort.signal });
      el.addEventListener('error', () => notify(false), { once: true, signal: shellDomAbort.signal });
    }
  }

  function syncSelectValue(el, rawVal) {
    el._pv = rawVal;
    const opts = Array.from(el.options || []);
    if (el.multiple) {
      let keys = [];
      if (typeof rawVal === 'string' && rawVal.length > 0) {
        if (rawVal.startsWith('[')) {
          try { const parsed = JSON.parse(rawVal); if (Array.isArray(parsed)) keys = parsed.map(String); } catch { keys = rawVal.split(','); }
        } else {
          keys = rawVal.split(',');
        }
      }
      const selectedSet = new Set(keys);
      const presentKeys = new Set();
      for (const opt of opts) {
        const k = opt._optKey !== undefined ? opt._optKey : opt.value;
        presentKeys.add(k);
        opt.selected = selectedSet.has(k);
      }
      const missing = keys.some((k) => !presentKeys.has(k));
      el.dataset.selectionMissing = String(missing);
      if (typeof el.setCustomValidity === 'function') el.setCustomValidity(missing && el.required ? 'selection_missing' : '');
      return;
    }
    let matched = false;
    for (const opt of opts) {
      const k = opt._optKey !== undefined ? opt._optKey : opt.value;
      if (!matched && k === rawVal) {
        opt.selected = true;
        matched = true;
      } else {
        opt.selected = false;
      }
    }
    if (!matched) el.selectedIndex = -1;
    const missing = rawVal !== '' && !matched;
    el.dataset.selectionMissing = String(missing);
    if (typeof el.setCustomValidity === 'function') el.setCustomValidity(missing && el.required ? 'selection_missing' : '');
  }

  function nativeFormValidation(form) {
    const issues = [];
    let first = null;
    const elems = Array.from(form.elements || []);
    for (let index = 0; index < elems.length; index++) {
      const el = elems[index];
      if (!el.isConnected || !form.contains(el) || el.form !== form || (el.matches && el.matches(':disabled'))) continue;
      const validity = el.validity;
      const tooShort = el.willValidate && typeof el.value === 'string' && el.value.length > 0 && el.minLength >= 0 && el.value.length < el.minLength;
      let code = null;
      if (el._comp) code = 'composing';
      else if (el._invalidDraft) code = 'invalid_draft';
      else if (tooShort) code = 'tooShort';
      else if (el.willValidate && validity && !validity.valid) {
        code = ['valueMissing', 'typeMismatch', 'tooLong', 'tooShort', 'rangeUnderflow', 'rangeOverflow', 'stepMismatch', 'badInput', 'customError'].find((k) => validity[k]) || 'invalid';
      }
      if (code) {
        issues.push({ index, code });
        if (!first && typeof el.focus === 'function') first = el;
      }
    }
    return { issues, first };
  }

  function checkControlValidity(el) {
    if (!el || (el.tagName !== 'INPUT' && el.tagName !== 'TEXTAREA')) return true;
    const val = String(el.value ?? '');
    if (el.maxLength >= 0 && val.length > el.maxLength) return false;
    if (enc.encode(val).length > 65536) return false;
    if (el.type === 'number' && ((el.validity && el.validity.badInput) || (val !== '' && !Number.isFinite(el.valueAsNumber)))) return false;
    if (['date', 'time', 'datetime-local', 'month', 'week'].includes(el.type) && !nativeDateValid(el.type, val)) return false;
    return true;
  }
