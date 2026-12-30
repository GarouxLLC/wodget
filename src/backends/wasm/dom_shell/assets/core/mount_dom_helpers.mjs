
  let activePendingDomSync = null;

  function nodeActorIdx(el) {
    let cur = el;
    while (cur && cur !== rootEl) {
      if (typeof cur._actorIdx === 'number') return cur._actorIdx;
      cur = cur.parentNode;
    }
    return -1;
  }

  function actorAllowedHostOps(actorIdx) {
    if (Array.isArray(config.actor_host_ops)) {
      if (Number.isInteger(actorIdx) && actorIdx >= 0 && actorIdx < config.actor_host_ops.length && Array.isArray(config.actor_host_ops[actorIdx])) {
        return config.actor_host_ops[actorIdx];
      }
      return [];
    }
    return [];
  }

  function subtreeHasForeignActor(node, targetActor) {
    if (!node) return false;
    if (typeof node._actorIdx === 'number' && node._actorIdx !== targetActor) return true;
    if (node.childNodes && node.childNodes.length) {
      for (const ch of node.childNodes) {
        if (subtreeHasForeignActor(ch, targetActor)) return true;
      }
    }
    return false;
  }

  function subtreeHasAnyActor(node) {
    if (!node) return false;
    if (typeof node._actorIdx === 'number') return true;
    if (node.childNodes && node.childNodes.length) {
      for (const ch of node.childNodes) {
        if (subtreeHasAnyActor(ch)) return true;
      }
    }
    return false;
  }

  function stampSubtreeActor(node, actorIdx) {
    if (!node || !Number.isInteger(actorIdx) || actorIdx < 0) return;
    node._actorIdx = actorIdx;
    if (node.childNodes && node.childNodes.length) {
      for (const ch of node.childNodes) {
        stampSubtreeActor(ch, actorIdx);
      }
    }
  }

  function isActiveActorRoot(r) {
    if (!r) return false;
    if (rootEl.contains(r)) return true;
    return hostSurfaceElements.has(r) && (!rootEl.isConnected || r.isConnected);
  }

  function addActorRoot(actorIdx, el) {
    let set = actorRoots.get(actorIdx);
    if (!set) {
      set = new Set();
      actorRoots.set(actorIdx, set);
    }
    set.add(el);
  }

  function hasActorRoot(actorIdx, el = null) {
    const set = actorRoots.get(actorIdx);
    if (!set || set.size === 0) return false;
    return el === null ? true : set.has(el);
  }

  function findContainingActorRoot(actorIdx, el) {
    if (!el) return null;
    const set = actorRoots.get(actorIdx);
    if (!set) return null;
    for (const r of set) {
      if (isActiveActorRoot(r) && r.contains(el)) return r;
    }
    return null;
  }

  function isWithinActorRoots(actorIdx, el) {
    return findContainingActorRoot(actorIdx, el) !== null;
  }

  function isWithinAnyMountedRoot(el) {
    if (!el) return false;
    if (rootEl.contains(el)) return true;
    for (const r of hostSurfaceElements) {
      if (isActiveActorRoot(r) && r.contains(el)) return true;
    }
    return false;
  }

  function hasSlotAncestorWithin(el, root) {
    let cur = el ? el.parentNode : null;
    while (cur && cur !== root) {
      if (cur.nodeType === 1 && cur.hasAttribute && cur.hasAttribute('data-wodget-slot')) {
        return true;
      }
      cur = cur.parentNode;
    }
    return false;
  }

  function actorNameMatchesManifest(actorIdx, name) {
    if (!Array.isArray(config.actor_names)) return true;
    return Number.isInteger(actorIdx) && actorIdx >= 0 && actorIdx < config.actor_names.length && config.actor_names[actorIdx] === name;
  }

  function clearHostSurfaceElements(releaseMounted = false, preserveChildren = false) {
    for (const sEl of hostSurfaceElements) {
      try {
        if (!preserveChildren) sEl.replaceChildren();
        delete sEl._actorIdx;
        delete sEl._isActorRoot;
        delete sEl._slotId;
      } catch {}
      if (releaseMounted) {
        mountedRoots.delete(sEl);
      }
    }
  }

  function nestsWithAnyActorRoot(candidateEl) {
    if (!candidateEl) return false;
    for (const set of actorRoots.values()) {
      for (const existingRoot of set) {
        if (existingRoot === candidateEl || existingRoot.contains(candidateEl) || candidateEl.contains(existingRoot)) {
          return true;
        }
      }
    }
    return false;
  }

  function buildLayoutSkeleton(layoutTree) {
    layoutSlots.clear();
    if (!Array.isArray(layoutTree)) {
      throw new Error('LAYOUT_INVALID: layout_tree must be an array');
    }
    let nodeCount = 0;
    const buildNodes = (list, depth) => {
      if (depth > MAX_LAYOUT_DEPTH) {
        throw new Error(`LAYOUT_INVALID: layout_tree exceeds maximum depth (${MAX_LAYOUT_DEPTH})`);
      }
      if (!Array.isArray(list)) {
        throw new Error('LAYOUT_INVALID: layout_tree children must be an array');
      }
      const frag = document.createDocumentFragment();
      for (const node of list) {
        if (!node || typeof node !== 'object') {
          throw new Error('LAYOUT_INVALID: layout_tree node must be an object');
        }
        nodeCount += 1;
        if (nodeCount > MAX_LAYOUT_NODES) {
          throw new Error(`LAYOUT_INVALID: layout_tree exceeds maximum node count (${MAX_LAYOUT_NODES})`);
        }
        if (node.kind === 'text') {
          if (typeof node.text !== 'string') {
            throw new Error('LAYOUT_INVALID: layout text node must have string text');
          }
          frag.appendChild(document.createTextNode(node.text));
        } else if (node.kind === 'slot') {
          const slotId = typeof node.slot_id === 'string' ? node.slot_id : '';
          if (!SLOT_ID_RE.test(slotId)) {
            throw new Error(`LAYOUT_INVALID: invalid layout slot_id "${slotId}"`);
          }
          if (layoutSlots.has(slotId)) {
            throw new Error(`LAYOUT_INVALID: duplicate layout slot_id "${slotId}"`);
          }
          if (layoutSlots.size >= MAX_LAYOUT_SLOTS) {
            throw new Error(`LAYOUT_INVALID: layout_tree exceeds maximum slot count (${MAX_LAYOUT_SLOTS})`);
          }
          const slotEl = document.createElement('div');
          slotEl.setAttribute('data-wodget-slot', slotId);
          layoutSlots.set(slotId, slotEl);
          frag.appendChild(slotEl);
        } else if (node.kind === 'element') {
          const tag = typeof node.tag === 'string' ? node.tag.toLowerCase() : '';
          if (!ALLOWED_LAYOUT_TAGS.has(tag)) {
            throw new Error(`LAYOUT_INVALID: disallowed layout tag "${String(node.tag ?? '')}"`);
          }
          if (depth + 1 > MAX_LAYOUT_DEPTH) {
            throw new Error(`LAYOUT_INVALID: layout_tree exceeds maximum depth (${MAX_LAYOUT_DEPTH})`);
          }
          const el = document.createElement(tag);
          if (node.attrs !== undefined) {
            if (!Array.isArray(node.attrs)) {
              throw new Error(`LAYOUT_INVALID: layout attrs for <${tag}> must be an array`);
            }
            for (const pair of node.attrs) {
              if (!Array.isArray(pair) || pair.length !== 2 || typeof pair[0] !== 'string' || typeof pair[1] !== 'string') {
                throw new Error(`LAYOUT_INVALID: invalid layout attribute pair on <${tag}>`);
              }
              const k = pair[0];
              if (!isAllowedLayoutAttr(k)) {
                throw new Error(`LAYOUT_INVALID: disallowed layout attribute "${pair[0]}" on <${tag}>`);
              }
              el.setAttribute(k, pair[1]);
            }
          }
          if (node.children !== undefined) {
            if (!Array.isArray(node.children)) {
              throw new Error(`LAYOUT_INVALID: layout children for <${tag}> must be an array`);
            }
            if (node.children.length > 0) {
              el.appendChild(buildNodes(node.children, depth + 1));
            }
          }
          frag.appendChild(el);
        } else {
          throw new Error(`LAYOUT_INVALID: unknown layout node kind "${String(node.kind ?? '')}"`);
        }
      }
      return frag;
    };
    return buildNodes(layoutTree, 0);
  }

  // Both broker admissions use the same slot order. Only the ownership
  // registration includes names. The browser rejects nesting before either call.
  function encodeSlotTable(count, slots, includeNames) {
    const w = new BW(64 + slots.length * 32);
    w.u32(count);
    w.u32(slots.length);
    for (const s of slots) {
      w.u32(s.slotIdNum);
      w.u32(s.actorIdx);
      w.u8(0);
      if (includeNames) w.str(s.slotName);
    }
    w.u32(0);
    return w.out();
  }

  function registerBrokerDomSlots(declaredSurfaces, declaredActorCount) {
    const effectiveActorCount = declaredIsolation === 'not_applicable'
      ? 0
      : Math.max(1, isPerActor ? actorSlots.length : (declaredActorCount || 1));
    if (effectiveActorCount <= 0) return;
    const brokerSlots = [];
    const seenNames = new Set();
    let nextSlotNum = 1;
    for (const s of declaredSurfaces) {
      brokerSlots.push({ slotIdNum: nextSlotNum++, actorIdx: s.actor_idx, slotName: s.slot_id });
      seenNames.add(s.slot_id);
    }
    for (let a = 0; a < effectiveActorCount; a++) {
      const defName = `a${a}`;
      if (!seenNames.has(defName) && brokerSlots.length < MAX_TOTAL_SURFACES) {
        brokerSlots.push({ slotIdNum: nextSlotNum++, actorIdx: a, slotName: defName });
        seenNames.add(defName);
      }
    }
    if (!brokerEx || typeof brokerEx.broker_validate_slot_table !== 'function' || typeof brokerEx.broker_init_dom_slots !== 'function') {
      shellFailure('BROKER_MISSING', 'broker_validate_slot_table / broker_init_dom_slots export required');
    }
    const stRes = callWasm(brokerEx, 'broker', 'broker_validate_slot_table', encodeSlotTable(effectiveActorCount, brokerSlots, false));
    if (stRes.rc !== 1) {
      invalidSurface(`broker_validate_slot_table rejected slot table (rc=${stRes.rc})`);
    }
    const dsRes = registerFrameSlots(encodeSlotTable(effectiveActorCount, brokerSlots, true));
    if (dsRes.rc !== 1) {
      invalidSurface(`broker_init_dom_slots rejected slot table (rc=${dsRes.rc})`);
    }
    domSlotsInitialized = true;
  }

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
