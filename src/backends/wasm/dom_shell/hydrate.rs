//! In-place SSR hydration opcodes (`OP_BIND_ROOT = 14`, `OP_BIND_NODE = 15`),
//! canonical DOM reconciliation for HTML5 implicit `<tbody>`, boundary replay
//! keyed by deterministic `effect_id` in server completion order, shared
//! pre-hydration edit journal replay, and mismatch fallback (`has_hydration`).

pub(super) const TOP_LEVEL_HYDRATE: &str = r#"
class HydrationMismatchError extends Error {
  constructor(message) {
    super(message);
    this.name = 'HydrationMismatchError';
  }
}

const preHydrateJournal = ensurePreHydrateJournal();
if (
  typeof document !== 'undefined' &&
  document.querySelector &&
  document.querySelector('[data-wodget-ssr="true"]:not([data-wodget-hydrated="true"])')
) {
  preHydrateJournal.install();
}
"#;

pub(super) const APPLY_BIND_OPS: &str = r#"      } else if (op === 14) {
        const rid = r.u32(), actorIdx = r.u32(), name = r.str(), expectedChildren = r.u32();
        if (expectedActorIdx !== null && actorIdx !== expectedActorIdx) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindRoot denied for actor ${actorIdx}`);
        }
        if (nodes.has(rid) || hasActorRoot(actorIdx)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`duplicate BindRoot denied for node ${rid} / actor ${actorIdx}`);
        }
        const slotName = `a${actorIdx}`;
        let el = null;
        for (const cand of rootEl.children) {
          if (cand.getAttribute && cand.getAttribute('data-wodget-slot') === slotName) {
            el = cand;
            break;
          }
        }
        if (!el || el.parentNode !== rootEl || el.dataset.actorRoot !== name) {
          throw new HydrationMismatchError(`missing or mismatched actor root a${actorIdx} (${name})`);
        }
        if (el._isActorRoot || typeof el._actorIdx === 'number') {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindRoot collision on actor root a${actorIdx} (${name})`);
        }
        if (el.childNodes.length !== expectedChildren) {
          throw new HydrationMismatchError(`actor root a${actorIdx} (${name}) child count mismatch: expected ${expectedChildren}, got ${el.childNodes.length}`);
        }
        el._actorIdx = actorIdx;
        el._isActorRoot = true;
        nodes.set(rid, el);
        addActorRoot(actorIdx, el);
      } else if (op === 15) {
        const id = r.u32(), parentId = r.u32(), childIndex = r.u32(), kind = r.u8v(), tagOrText = r.str(), expectedChildren = r.u32();
        if (nodes.has(id)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`duplicate node id ${id} in BindNode`);
        }
        const parent = nodes.get(parentId);
        if (!parent) {
          throw new HydrationMismatchError(`missing parent ${parentId} for node ${id}`);
        }
        const parentActor = nodeActorIdx(parent);
        if (parentActor < 0) {
          throw new HydrationMismatchError(`unowned parent ${parentId} for node ${id}`);
        }
        if (expectedActorIdx !== null && parentActor !== expectedActorIdx) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindNode denied for node ${id} under parent ${parentId}`);
        }
        if (!isWithinActorRoots(parentActor, parent)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`parent ${parentId} outside actor root for node ${id}`);
        }
        const ltag = (kind === 0 || kind === 1) ? tagOrText.toLowerCase() : '';
        // Unwrap HTML5-parser-inserted implicit <tbody> directly into <table> so
        // hydrated table DOM matches CSR structure 1:1 for all subsequent patches.
        if (
          kind === 0 &&
          ltag === 'tr' &&
          parent.tagName === 'TABLE' &&
          parent.childNodes[childIndex] &&
          parent.childNodes[childIndex].nodeType === 1 &&
          parent.childNodes[childIndex].tagName === 'TBODY' &&
          parent.childNodes[childIndex].attributes.length === 0
        ) {
          const implicitTbody = parent.childNodes[childIndex];
          while (implicitTbody.firstChild) {
            parent.insertBefore(implicitTbody.firstChild, implicitTbody);
          }
          parent.removeChild(implicitTbody);
        }
        const child = parent.childNodes[childIndex];
        if (!child) {
          throw new HydrationMismatchError(`missing child[${childIndex}] under parent ${parentId} for node ${id}`);
        }
        if (child._isActorRoot || (typeof child._actorIdx === 'number' && child._actorIdx !== parentActor)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor bind conflict on node ${id} under parent ${parentId}`);
        }
        if (kind === 3) {
          if (child.nodeType !== 8 || child.nodeValue !== 'wte') {
            throw new HydrationMismatchError(`expected empty-text marker at child[${childIndex}] under parent ${parentId}`);
          }
          const tn = document.createTextNode('');
          tn._actorIdx = parentActor;
          parent.replaceChild(tn, child);
          nodes.set(id, tn);
        } else if (kind === 2) {
          if (child.nodeType !== 3 || child.nodeValue !== tagOrText) {
            throw new HydrationMismatchError(`expected text node at child[${childIndex}] under parent ${parentId}`);
          }
          child._actorIdx = parentActor;
          nodes.set(id, child);
        } else if (kind === 0 || kind === 1) {
          const nsOk = kind === 1 ? (child.namespaceURI === SVG_NS) : (child.namespaceURI !== SVG_NS);
          if (child.nodeType !== 1 || child.tagName.toLowerCase() !== ltag || !nsOk) {
            throw new HydrationMismatchError(`expected <${tagOrText}> at child[${childIndex}] under parent ${parentId}, got nodeType=${child.nodeType} tag=${child.tagName || ''}`);
          }
          if (expectedChildren !== 0xFFFFFFFF) {
            let actualChildren = child.childNodes.length;
            if (kind === 0 && ltag === 'table' && actualChildren !== expectedChildren) {
              let unwrapped = 0;
              for (const tc of child.childNodes) {
                if (tc.nodeType === 1 && tc.tagName === 'TBODY' && tc.attributes.length === 0) {
                  unwrapped += tc.childNodes.length;
                } else {
                  unwrapped += 1;
                }
              }
              if (unwrapped === expectedChildren) actualChildren = unwrapped;
            }
            if (actualChildren !== expectedChildren) {
              throw new HydrationMismatchError(`child count mismatch on <${tagOrText}> (${id}): expected ${expectedChildren}, got ${actualChildren}`);
            }
          }
          child._wid = id;
          child._actorIdx = parentActor;
          if (kind === 0) {
            if (ltag === 'input' || ltag === 'textarea') {
              child.addEventListener('compositionstart', () => { child._comp = true; });
              child.addEventListener('compositionend', () => { child._comp = false; });
            }
            if (ltag === 'form' && config.profile === 'web-uix-1') child.noValidate = true;
            if (ltag === 'button' && !child.hasAttribute('type')) child.type = 'button';
            if (ltag === 'option' && child.hasAttribute('value')) child._optKey = child.getAttribute('value');
          }
          nodes.set(id, child);
        } else {
          throw new HydrationMismatchError(`unknown bind kind ${kind} for node ${id}`);
        }
      } else if (op === 17) {
        const rid = r.u32(), actorIdx = r.u32(), slotId = r.str(), name = r.str(), expectedChildren = r.u32();
        if (expectedActorIdx !== null && actorIdx !== expectedActorIdx) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindSlotRoot denied for actor ${actorIdx}`);
        }
        if (!SLOT_ID_RE.test(slotId)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`invalid slot id in BindSlotRoot: ${slotId}`);
        }
        if (slotOwners.get(slotId) !== actorIdx) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindSlotRoot owner mismatch for slot ${slotId}`);
        }
        if (!actorNameMatchesManifest(actorIdx, name)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindSlotRoot actor name mismatch for slot ${slotId} (${name})`);
        }
        if (nodes.has(rid)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`duplicate BindSlotRoot denied for node ${rid}`);
        }
        let el = null;
        if (hostSurfaceSlots.size > 0) {
          el = hostSurfaceSlots.get(slotId) || null;
        } else if (rootEl && typeof rootEl.querySelectorAll === 'function') {
          for (const cand of rootEl.querySelectorAll(`[data-wodget-slot="${slotId}"]`)) {
            if (hasSlotAncestorWithin(cand, rootEl)) continue;
            if (cand._isActorRoot || typeof cand._actorIdx === 'number' || nodeActorIdx(cand) >= 0) continue;
            if (nestsWithAnyActorRoot(cand)) continue;
            el = cand;
            break;
          }
        }
        if (!el) {
          throw new HydrationMismatchError(`missing pre-rendered slot root ${slotId} (${name})`);
        }
        if (el.dataset && el.dataset.actorRoot && el.dataset.actorRoot !== name) {
          throw new HydrationMismatchError(`mismatched slot root ${slotId} (${name}): found ${el.dataset.actorRoot}`);
        }
        if (el.dataset && el.dataset.compartment && el.dataset.compartment !== name) {
          throw new HydrationMismatchError(`mismatched slot compartment ${slotId} (${name}): found ${el.dataset.compartment}`);
        }
        if (el._isActorRoot || typeof el._actorIdx === 'number' || nestsWithAnyActorRoot(el)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindSlotRoot collision on slot ${slotId} (${name})`);
        }
        if (el.childNodes.length !== expectedChildren) {
          throw new HydrationMismatchError(`slot root ${slotId} (${name}) child count mismatch: expected ${expectedChildren}, got ${el.childNodes.length}`);
        }
        el._actorIdx = actorIdx;
        el._isActorRoot = true;
        el._slotId = slotId;
        el.dataset.actorRoot = name;
        el.dataset.compartment = name;
        if (config.profile === 'web-uix-1') el.dataset.ifcActor = name;
        nodes.set(rid, el);
        addActorRoot(actorIdx, el);
"#;

pub(super) const MOUNT_HYDRATE_OPEN: &str = r#"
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
      remaining = preHydrateJournal.replayPendingEdits(rootEl, listeners, rec.focus);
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

  async function resetActorInstance() {
    aMem = null;
    const freshInst = await WebAssembly.instantiate(actorLoaded.mod, makeWasiImports(() => aMem, null));
    actorEx = freshInst.exports;
    aMem = actorEx.memory;
  }

  function flushSwaps() {
    const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
    if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_FLUSH_SWAPS__ === 'function') {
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
          preHydrateJournal.swapSlot(rootEl, slot, tpl.content);
          tpl.remove();
          if (sentinel) sentinel.remove();
        }
      }
      for (const meta of document.querySelectorAll('meta[data-wodget-swap-end]')) {
        if (matchesPrefix(meta)) meta.remove();
      }
    }
    if (rootEl.dataset) rootEl.dataset.wodgetHydrated = 'true';
    if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_STOP_STREAM_SWAP__ === 'function') {
      globalThis.__WODGET_STOP_STREAM_SWAP__(rootEl);
    }
    preHydrateJournal.cleanupIfDone();
  }

  function clearReplayScripts(domPrefix) {
    if (typeof document === 'undefined') return;
    for (const scriptEl of document.querySelectorAll('script[type="application/json"][data-wodget-replay], script[type="application/wodget-replay+json"]')) {
      const tag = scriptEl.getAttribute('data-wodget-replay') || '';
      const matches = domPrefix
        ? (tag === domPrefix)
        : (!tag || tag === 'true');
      if (matches) scriptEl.remove();
    }
  }

  function clearSwapTemplates(domPrefix) {
    if (typeof document === 'undefined') return;
    const matchesPrefix = (el) => {
      const p = el.getAttribute('data-wodget-prefix') || '';
      if (p) return Boolean(domPrefix) && p === domPrefix;
      return !domPrefix || rootEl === document.getElementById('app');
    };
    for (const el of document.querySelectorAll('template[data-wodget-swap], meta[data-wodget-swap-end]')) {
      if (matchesPrefix(el)) el.remove();
    }
  }

  function collectReplayEntries(domPrefix) {
    const entries = [];
    if (typeof document === 'undefined') return entries;
    const pushEntry = (entry) => {
      if (!entry || typeof entry !== 'object') return;
      entries.push(entry);
    };
    for (const scriptEl of document.querySelectorAll('script[type="application/json"][data-wodget-replay], script[type="application/wodget-replay+json"]')) {
      const tag = scriptEl.getAttribute('data-wodget-replay') || '';
      const matches = domPrefix
        ? (tag === domPrefix)
        : (!tag || tag === 'true');
      if (!matches) continue;
      const raw = scriptEl.textContent || '';
      if (!raw.trim()) continue;
      try {
        const parsed = JSON.parse(raw);
        if (Array.isArray(parsed)) {
          for (const item of parsed) pushEntry(item);
        } else {
          pushEntry(parsed);
        }
      } catch (err) {
        recordError('hydrate_replay_parse', String(err && err.message || err));
      }
    }
    return entries;
  }

  function decodeHydrateEffects(bytes) {
    const r = new BR(bytes);
    if (r.u32() !== WFRM) throw new Error('bad actor response frame magic');
    const pCount = r.u32();
    if (pCount !== 0) {
      throw new HydrationMismatchError(`expected 0 patches during hydrate prepare/replay, got ${pCount}`);
    }
    const eCount = r.u32();
    const effects = [];
    for (let i = 0; i < eCount; i++) {
      const ek = r.u8v();
      if (ek === 1) effects.push({ k: 1, id: r.u32(), actor: r.u32(), opKind: r.u8v(), op: r.str(), body: r.str() });
      else if (ek === 2) effects.push({ k: 2, id: r.u32() });
      else if (ek === 3) effects.push({ k: 3, id: r.u32(), ms: r.u32() });
    }
    for (let i = 0; i < 7; i++) stats.telemetry[i] = r.u32();
    return effects;
  }

  function deliverReplayEntry(effectId, entry) {
    if (entry.kind === 'ok') {
      const text = typeof entry.payload === 'string' ? entry.payload : JSON.stringify(entry.payload ?? null);
      const dw = new BW(text.length + 16);
      dw.u32(effectId);
      dw.str(text);
      return callWasm(actorEx, 'actor', 'actor_deliver_response', dw.out());
    }
    if (entry.kind === 'tagged') {
      const tagStr = String(entry.variant ?? '');
      const text = typeof entry.payload === 'string' ? entry.payload : JSON.stringify(entry.payload ?? null);
      const dw = new BW(tagStr.length + text.length + 24);
      dw.u32(effectId);
      dw.str(tagStr);
      dw.str(text);
      return callWasm(actorEx, 'actor', 'actor_deliver_tagged_response', dw.out());
    }
    if (entry.kind === 'error') {
      const code = String(entry.code ?? 'unavailable');
      const msg = String(entry.message ?? '');
      const dw = new BW(code.length + msg.length + 24);
      dw.u32(effectId);
      dw.str(code);
      dw.str(msg);
      return callWasm(actorEx, 'actor', 'actor_deliver_error', dw.out());
    }
    return null;
  }

  async function hydrateSsr() {
    flushSwaps();
    const savedFocus = preHydrateJournal.captureFocus(rootEl);
    const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
    const replayEntries = collectReplayEntries(domPrefix);
    const prevPatchTotal = stats.patchTotal;
    try {
      loadActorProgramIfNeeded();
      setActorDomPrefix(domPrefix || null);
      const activeEffects = new Map();
      const otherDeferred = [];
      const ingestEffects = (effects) => {
        for (const ef of effects) {
          if (ef.k === 1) {
            activeEffects.set(ef.id, ef);
          } else if (ef.k === 2) {
            if (!activeEffects.delete(ef.id)) {
              otherDeferred.push(ef);
            }
          } else {
            otherDeferred.push(ef);
          }
        }
      };
      if (typeof actorEx.actor_hydrate_prepare === 'function') {
        const prepRes = callWasm(actorEx, 'actor', 'actor_hydrate_prepare', null);
        if (prepRes.rc !== 0) {
          throw new HydrationMismatchError(`actor_hydrate_prepare rc=${prepRes.rc}`);
        }
        ingestEffects(decodeHydrateEffects(prepRes.out));
      }
      let replaySteps = 0;
      for (const entry of replayEntries) {
        if (++replaySteps > 1024) {
          throw new HydrationMismatchError('hydration replay exceeded step limit');
        }
        const entryBody = String(entry.body ?? '');
        let ef = null;
        if (typeof entry.effect_id === 'number') {
          const cand = activeEffects.get(entry.effect_id);
          if (
            cand &&
            cand.actor === entry.actor &&
            cand.op === entry.op &&
            cand.body === entryBody
          ) {
            ef = cand;
          } else {
            throw new HydrationMismatchError(
              `hydration replay effect_id ${entry.effect_id} mismatch for ${entry.op}`
            );
          }
        } else {
          for (const cand of activeEffects.values()) {
            if (cand.actor === entry.actor && cand.op === entry.op && cand.body === entryBody) {
              ef = cand;
              break;
            }
          }
          if (!ef) {
            throw new HydrationMismatchError(`hydration replay unmatched entry for ${entry.op}`);
          }
        }
        activeEffects.delete(ef.id);
"#;

pub(super) const MOUNT_HYDRATE_REPLAY_HISTORY_HOOK: &str = r#"        const replayHostOp = config.host_ops && Object.prototype.hasOwnProperty.call(config.host_ops, ef.op)
          ? config.host_ops[ef.op]
          : null;
        const replayHostOpAllowed = actorAllowedHostOps(ef.actor).includes(ef.op);
        if (entry.kind === 'ok' && replayHostOp && replayHostOp.adapter === 'history_watch' && replayHostOpAllowed) {
          historyWatchers.set(ef.id, { op: ef.op, cfg: replayHostOp.configuration || {} });
        }
"#;

pub(super) const MOUNT_HYDRATE_MID: &str = r#"        const res = deliverReplayEntry(ef.id, entry);
        if (!res || res.rc !== 0) {
          throw new HydrationMismatchError(`hydration replay delivery failed for ${ef.op} (rc=${res ? res.rc : 'invalid'})`);
        }
        ingestEffects(decodeHydrateEffects(res.out));
      }
      const deferredEffects = [...activeEffects.values(), ...otherDeferred];
      const hydrateRes = callWasm(actorEx, 'actor', 'actor_hydrate', null);
      if (hydrateRes.rc !== 0) {
        throw new HydrationMismatchError(`actor_hydrate rc=${hydrateRes.rc}`);
      }
      const hydrateEffects = applyFrame(hydrateRes.out, null, true);
      stats.hydrated = true;
      dispatchEffects(deferredEffects, null);
      dispatchEffects(hydrateEffects, null);
      preHydrateJournal.replayEdits(rootEl, listeners, savedFocus);
    } catch (err) {
      if (!(err instanceof HydrationMismatchError)) throw err;
      stats.patchTotal = prevPatchTotal;
      recordError('hydration_fallback', String(err && err.message || err));
      for (const hv of hostViews.values()) { try { hv.inst.dispose(); } catch {} }
      hostViews.clear();
      nodes.clear();
      actorRoots.clear();
      listeners.clear();
"#;

pub(super) const MOUNT_HYDRATE_FALLBACK_HISTORY_CLEANUP: &str = r#"      historyWatchers.clear();
      navGuards.clear();
"#;

pub(super) const MOUNT_HYDRATE_CLOSE: &str = r#"      rootEl.replaceChildren();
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
    if (hasPendingEdits) {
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
      if (typeof actorEx.actor_set_ssr_context === 'function') {
        const ctxRc = callWasm(actorEx, 'actor', 'actor_set_ssr_context', new Uint8Array(20)).rc;
        if (ctxRc < 0) throw new Error(`actor_set_ssr_context rc=${ctxRc}`);
      }
    }
    const mountRes = callWasm(actorEx, 'actor', 'actor_mount', null);
    if (mountRes.rc !== 0) {
      endFallbackRecovery();
      throw new Error(`actor_mount rc=${mountRes.rc}`);
    }
    applyFrame(mountRes.out);
    if (!hasPendingEdits) {
      preHydrateJournal.clearRoot(rootEl);
    }
  }

  async function runPreHydrationContextCheck(domPrefix) {
    if (typeof hostEnv.validateContext !== 'function') return true;
    const htmlDataset = (typeof document !== 'undefined' && document.documentElement && document.documentElement.dataset)
      ? Object.assign(Object.create(null), document.documentElement.dataset)
      : Object.create(null);
    const contextInfo = Object.freeze({
      root: rootEl,
      manifest: config,
      applicationBase,
      assetBase: assetBase.href,
      htmlDataset: Object.freeze(htmlDataset),
    });
    let valid = false;
    let reason = 'pre-hydration context validation rejected stale SSR context';
    try {
      const verdict = await hostEnv.validateContext(contextInfo);
      valid = verdict === true;
    } catch (err) {
      valid = false;
      reason = String(err && err.message || err);
    }
    if (valid) return true;
    stats.staleContext = true;
    recordError('stale_context', reason);
    clearReplayScripts(domPrefix);
    clearSwapTemplates(domPrefix);
    if (rootEl.dataset) rootEl.dataset.wodgetHydrated = 'true';
    if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_STOP_STREAM_SWAP__ === 'function') {
      globalThis.__WODGET_STOP_STREAM_SWAP__(rootEl);
    }
    preHydrateJournal.clearRoot(rootEl);
    if (hostEnv.onStaleContext === 'csr_fallback') {
      rootEl.replaceChildren();
      clearHostSurfaceElements(false);
      layoutSlots.clear();
      stats.hydrationFallback = true;
      mountCsrFresh();
      return false;
    }
    rootEl.replaceChildren();
    clearHostSurfaceElements(true);
    layoutSlots.clear();
    const staleErr = new Error(`STALE_CONTEXT: ${reason}`);
    staleErr.code = 'STALE_CONTEXT';
    throw staleErr;
  }

  if (rootEl.dataset.wodgetSsr === 'true') {
    const ssrDomPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
    const contextOk = await runPreHydrationContextCheck(ssrDomPrefix);
    if (contextOk) {
      if ((capFlags & 4) !== 0 && typeof actorEx.actor_hydrate === 'function') {
        await hydrateSsr();
      } else {
        flushSwaps();
        const savedFocus = preHydrateJournal.captureFocus(rootEl);
        const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
        rootEl.replaceChildren();
        clearHostSurfaceElements(false);
        layoutSlots.clear();
        stats.hydrationFallback = true;
        mountCsrFallback(domPrefix, savedFocus);
      }
    }
  } else {
    mountCsrFresh();
  }
"#;
