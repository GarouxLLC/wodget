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

function classifyReplayHostAdapter(adapter) {
  return adapter === 'history_watch' ? 1 : (adapter === 'session_info' ? 2 : 0);
}

function registerEarlyBrokerSwapAdmitter(rootEl, earlyEx, config, declaredIsolation, actorCountHint) {
  if (
    !rootEl
    || !rootEl.dataset
    || rootEl.dataset.wodgetSsr !== 'true'
    || declaredIsolation === 'not_applicable'
    || !earlyEx
    || typeof globalThis === 'undefined'
    || typeof globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ !== 'function'
  ) {
    return false;
  }
  validateBrokerInstanceExports(earlyEx, declaredIsolation != null, config);
  const declaredActorCount = Math.max(1, Number(actorCountHint) || Number(config && config.actor_count) || 1);
  const declaredSurfaces = Array.isArray(config && config.surfaces) ? config.surfaces : [];
  const earlySlotOwners = new Map();
  const brokerSlots = [];
  const seenNames = new Set();
  let nextSlotNum = 1;
  for (const s of declaredSurfaces) {
    if (!s || typeof s.slot_id !== 'string' || !SLOT_ID_RE.test(s.slot_id)) continue;
    if (!Number.isInteger(s.actor_idx) || s.actor_idx < 0 || s.actor_idx >= declaredActorCount) continue;
    if (seenNames.has(s.slot_id)) continue;
    earlySlotOwners.set(s.slot_id, s.actor_idx);
    brokerSlots.push({ slotIdNum: nextSlotNum++, actorIdx: s.actor_idx, slotName: s.slot_id });
    seenNames.add(s.slot_id);
  }
  for (let a = 0; a < declaredActorCount; a++) {
    const defName = `a${a}`;
    if (!seenNames.has(defName) && brokerSlots.length < MAX_TOTAL_SURFACES) {
      earlySlotOwners.set(defName, a);
      brokerSlots.push({ slotIdNum: nextSlotNum++, actorIdx: a, slotName: defName });
      seenNames.add(defName);
    }
  }
  const stw = new BW(16 + brokerSlots.length * 16);
  stw.u32(declaredActorCount);
  stw.u32(brokerSlots.length);
  for (const s of brokerSlots) {
    stw.u32(s.slotIdNum); stw.u32(s.actorIdx); stw.u8(0);
  }
  stw.u32(0);
  if (callWasm(earlyEx, 'broker', 'broker_validate_slot_table', stw.out()).rc !== 1) {
    return false;
  }
  const idw = new BW(64 + brokerSlots.length * 32);
  idw.u32(declaredActorCount);
  idw.u32(brokerSlots.length);
  for (const s of brokerSlots) {
    idw.u32(s.slotIdNum); idw.u32(s.actorIdx); idw.u8(0); idw.str(s.slotName);
  }
  idw.u32(0);
  if (callWasm(earlyEx, 'broker', 'broker_init_dom_slots', idw.out()).rc !== 1) {
    return false;
  }
  const earlyAdmitter = (slotId, fragment) => {
    let slotActorIdx = earlySlotOwners.has(slotId) ? earlySlotOwners.get(slotId) : -1;
    if (slotActorIdx < 0) {
      const m = /^a(0|[1-9]\d*)$/.exec(slotId);
      if (m) slotActorIdx = Number(m[1]);
    }
    if (!Number.isInteger(slotActorIdx) || slotActorIdx < 0) {
      throw new HydrationMismatchError(`SSR_SWAP_REJECTED: unknown swap slot ${slotId}`);
    }
    const outNodes = [];
    let nextSynthId = 0x80000000;
    const walk = (parentEl, parentId) => {
      const list = parentEl && parentEl.childNodes ? parentEl.childNodes : [];
      for (let i = 0; i < list.length; i++) {
        const ch = list[i];
        if (!Number.isSafeInteger(nextSynthId) || nextSynthId < 0x80000000 || nextSynthId > 0xffffffff) {
          throw new HydrationMismatchError('SSR_ADOPT_REJECTED: synthetic adopt node ID space exhausted');
        }
        const nodeId = nextSynthId;
        nextSynthId = nodeId + 1;
        if (ch.nodeType === 1) {
          const isSvg = ch.namespaceURI === SVG_NS;
          const tag = isSvg ? ch.tagName : ch.tagName.toLowerCase();
          const attrs = [];
          const attrList = ch.attributes || [];
          for (let ai = 0; ai < attrList.length; ai++) {
            attrs.push([attrList[ai].name, attrList[ai].value]);
          }
          outNodes.push({ nodeId, parentId, kind: isSvg ? 1 : 0, tag, attrs });
          walk(ch, nodeId);
        } else if (ch.nodeType === 3) {
          outNodes.push({ nodeId, parentId, kind: 2, tag: '', attrs: [] });
        } else if (ch.nodeType === 8) {
          if (ch.nodeValue === 'wte' || ch.nodeValue === 'wt') {
            outNodes.push({ nodeId, parentId, kind: 3, tag: '', attrs: [] });
          } else {
            throw new HydrationMismatchError('SSR_ADOPT_REJECTED: unexpected comment node in SSR slot subtree');
          }
        } else {
          throw new HydrationMismatchError(`SSR_ADOPT_REJECTED: unsupported DOM nodeType ${ch.nodeType} in SSR slot subtree`);
        }
      }
    };
    walk(fragment, 0x7fffffff);
    const bw = new BW(128 + outNodes.length * 48);
    bw.str(slotId);
    bw.u32(0x7fffffff);
    bw.u32(outNodes.length);
    for (const n of outNodes) {
      bw.u32(n.nodeId >>> 0); bw.u32(n.parentId >>> 0); bw.u8(n.kind); bw.u8(0);
      bw.str(n.tag); bw.u32(n.attrs.length);
      for (const [ak, av] of n.attrs) { bw.str(ak); bw.str(av); }
    }
    const payload = bw.out();
    const ptr = earlyEx.broker_wfrm_input_ptr(payload.length >>> 0) >>> 0;
    if (ptr === 0) {
      throw new HydrationMismatchError(`SSR_SWAP_REJECTED: broker_wfrm_input_ptr(${payload.length}) failed for slot ${slotId}`);
    }
    new Uint8Array(earlyEx.memory.buffer, ptr, payload.length).set(payload);
    const rc = earlyEx.broker_adopt_subtree(slotActorIdx >>> 0, payload.length >>> 0) | 0;
    try { earlyEx.broker_reset_actor_dom(slotActorIdx >>> 0); } catch {}
    if (rc !== 1) {
      throw new HydrationMismatchError(`SSR_SWAP_REJECTED: tampered template[data-wodget-swap="${slotId}"] rejected (rc=${rc})`);
    }
  };
  globalThis.__WODGET_REGISTER_SWAP_ADMITTER__(rootEl, earlyAdmitter);
  return true;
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
          if (strictHydrationHold) strictHydrateCommentSwaps.push({ parent, tn, comment: child });
          nodes.set(id, tn);
          nodeParent.set(id, parentId);
          { let cs = nodeChildren.get(parentId); if (!cs) { cs = new Set(); nodeChildren.set(parentId, cs); } cs.add(id); }
        } else if (kind === 2) {
          if (child.nodeType !== 3 || child.nodeValue !== tagOrText) {
            throw new HydrationMismatchError(`expected text node at child[${childIndex}] under parent ${parentId}`);
          }
          child._actorIdx = parentActor;
          nodes.set(id, child);
          nodeParent.set(id, parentId);
          { let cs = nodeChildren.get(parentId); if (!cs) { cs = new Set(); nodeChildren.set(parentId, cs); } cs.add(id); }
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
              stageOrAttachComposition(expectedActorIdx, id, child);
            }
            if (ltag === 'form' && config.profile === 'web-uix-1') child.noValidate = true;
            if (ltag === 'button' && !child.hasAttribute('type')) child.type = 'button';
            if (ltag === 'option' && child.hasAttribute('value')) child._optKey = child.getAttribute('value');
          }
          nodes.set(id, child);
          nodeParent.set(id, parentId);
          { let cs = nodeChildren.get(parentId); if (!cs) { cs = new Set(); nodeChildren.set(parentId, cs); } cs.add(id); }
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

  async function resetActorInstance() {
    if (actorEx && typeof actorEx.actor_dispose === 'function') {
      try { actorEx.actor_dispose(); } catch {}
    }
    actorEx = null;
    aMem = null;
    if (stats.disposed || mountAborted || !actorLoaded) return;
    let freshInst;
    try {
      freshInst = await WebAssembly.instantiate(actorLoaded.mod, makeWasiImports(() => aMem, null));
    } catch (err) {
      if (isWasmMemoryAllocationError(err)) {
        throw makeWasmAllocationError(err, 'actor', 1, 0);
      }
      throw err;
    }
    const freshEx = freshInst && freshInst.exports ? freshInst.exports : null;
    if (stats.disposed || mountAborted) {
      if (freshEx && typeof freshEx.actor_dispose === 'function') {
        try { freshEx.actor_dispose(); } catch {}
      }
      return;
    }
    actorEx = freshEx;
    aMem = actorEx ? actorEx.memory : null;
  }

  function finalizeHydratedRoot() {
    if (rootEl.dataset) rootEl.dataset.wodgetHydrated = 'true';
    if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_STOP_STREAM_SWAP__ === 'function') {
      globalThis.__WODGET_STOP_STREAM_SWAP__(rootEl);
    }
    preHydrateJournal.cleanupIfDone();
  }

  function callBrokerReplay(actorIdx, payload) {
    if (!brokerEx || typeof brokerEx.broker_replay_input_ptr !== 'function' || typeof brokerEx.broker_admit_replay_entry !== 'function') {
      const err = new Error('BROKER_MISSING: broker_admit_replay_entry / broker_replay_input_ptr unavailable');
      err.code = 'BROKER_MISSING';
      throw err;
    }
    const len = payload ? payload.length : 0;
    if (len > 0) {
      const p = brokerEx.broker_replay_input_ptr(len) >>> 0;
      if (p === 0) {
        const err = new Error(`SSR_REPLAY_DENIED: broker_replay_input_ptr(${len}) rejected oversized replay input`);
        err.code = 'budget';
        throw new HydrationMismatchError(err.message);
      }
      new Uint8Array(brokerEx.memory.buffer, p, len).set(payload);
    } else {
      brokerEx.broker_replay_input_ptr(0);
    }
    const rc = brokerEx.broker_admit_replay_entry(actorIdx >>> 0, len >>> 0);
    const op = brokerEx.broker_output_ptr() >>> 0;
    const ol = brokerEx.broker_output_len() >>> 0;
    const out = new Uint8Array(ol);
    if (ol) out.set(new Uint8Array(brokerEx.memory.buffer, op, ol));
    return { rc, out };
  }

  function brokerAdmitReplayEffect(actorIdx, ef, entry) {
    if (!brokerEx || typeof brokerEx.broker_hydration_state !== 'function') {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError('SSR_REPLAY_DENIED: broker missing for replay admission');
    }
    if (brokerHydrationState() !== 1) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_REPLAY_DENIED: HydrationGate not in Hydrating state (${brokerHydrationState()})`);
    }
    const effectId = Number.isInteger(ef && ef.localId)
      ? ef.localId
      : (Number.isInteger(entry && entry.effect_id) ? entry.effect_id : 0);
    const hostOp = config.host_ops && Object.prototype.hasOwnProperty.call(config.host_ops, ef.op)
      ? config.host_ops[ef.op]
      : null;
    if (hostOp) {
      const replayKind = hostOp.adapter === 'history_watch'
        ? 4
        : (hostOp.adapter === 'session_info' ? 5 : 255);
      if (replayKind === 255) {
        stats.blockedAttacks += 1;
        throw new HydrationMismatchError(`SSR_REPLAY_DENIED: host op ${ef.op} (${hostOp.adapter}) not permitted in SSR replay`);
      }
      const opKindId = hostOpNameToId.get(ef.op);
      if (opKindId === undefined) {
        stats.blockedAttacks += 1;
        throw new HydrationMismatchError(`SSR_REPLAY_DENIED: unregistered host op ${ef.op} for SSR replay`);
      }
      const outcomeCode = entry.kind === 'ok' ? 0 : (entry.kind === 'error' ? 1 : 255);
      if (outcomeCode === 255) {
        stats.blockedAttacks += 1;
        throw new HydrationMismatchError(`SSR_REPLAY_DENIED: unsupported host-op replay kind ${String(entry.kind)}`);
      }
      const errCode = outcomeCode === 1 ? String(entry.code ?? '') : '';
      const payloadOrMsg = outcomeCode === 1
        ? String(entry.message ?? '')
        : (typeof entry.payload === 'string' ? entry.payload : JSON.stringify(entry.payload ?? null));
      const hw = new BW(64 + ef.op.length + errCode.length + payloadOrMsg.length);
      hw.u8(replayKind);
      hw.u8(outcomeCode);
      hw.u32(effectId >>> 0);
      hw.u32(opKindId >>> 0);
      hw.u32(0);
      hw.str(ef.op);
      hw.str(errCode);
      hw.str(payloadOrMsg);
      const hRes = callBrokerReplay(actorIdx, hw.out());
      if (hRes.rc !== 1) {
        stats.blockedAttacks += 1;
        throw new HydrationMismatchError(`SSR_REPLAY_DENIED: broker_admit_replay_entry rejected host op ${ef.op} (rc=${hRes.rc})`);
      }
      stats.brokerAdmittedReplayEntries += 1;
      return;
    }
    const routeSlot = config.op_to_slot && Object.prototype.hasOwnProperty.call(config.op_to_slot, ef.op)
      ? config.op_to_slot[ef.op]
      : undefined;
    const route = routeSlot !== undefined ? routes[routeSlot] : null;
    const grantEntry = findActorGrant(actorIdx + 1, ef.op, route);
    if (!grantEntry || !grantEntry.grant) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_REPLAY_DENIED: unauthorized replay op ${ef.op} for actor ${actorIdx}`);
    }
    const kindCode = entry.kind === 'ok' ? 0 : (entry.kind === 'tagged' ? 1 : (entry.kind === 'error' ? 2 : 255));
    if (kindCode === 255) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_REPLAY_DENIED: unsupported replay kind ${String(entry.kind)}`);
    }
    const variantOrCode = kindCode === 1
      ? String(entry.variant ?? '')
      : (kindCode === 2 ? String(entry.code ?? '') : '');
    const payloadOrMsg = kindCode === 2
      ? String(entry.message ?? '')
      : (typeof entry.payload === 'string' ? entry.payload : JSON.stringify(entry.payload ?? null));
    const rw = new BW(96 + ef.op.length + variantOrCode.length + payloadOrMsg.length);
    rw.u8(kindCode);
    rw.u32(effectId >>> 0);
    rw.grant(grantEntry.grant);
    rw.u32(grantEntry.declared_slot >>> 0);
    rw.u32(grantEntry.approved_slot >>> 0);
    rw.str(ef.op);
    rw.str(variantOrCode);
    rw.str(payloadOrMsg);
    const res = callBrokerReplay(actorIdx, rw.out());
    if (res.rc !== 1) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_REPLAY_DENIED: broker_admit_replay_entry rejected ${ef.op} (rc=${res.rc})`);
    }
    stats.brokerAdmittedReplayEntries += 1;
  }

  function brokerAdmitReplayStoreUpdate(actorIdx, su) {
    if (!brokerEx || typeof brokerEx.broker_hydration_state !== 'function') {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError('SSR_REPLAY_DENIED: broker missing for store_update replay');
    }
    const storeId = (typeof relayCfg !== 'undefined' && relayCfg && relayCfg.store_ids && Object.prototype.hasOwnProperty.call(relayCfg.store_ids, su.store))
      ? relayCfg.store_ids[su.store]
      : undefined;
    if (storeId === undefined) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_REPLAY_DENIED: unapproved store ${String(su.store)} for actor ${actorIdx}`);
    }
    const storeName = String(su.store ?? '');
    const fieldName = String(su.field ?? '');
    const valueJson = String(su.value_json ?? '');
    const relaySeq = Number(su.relay_seq) >>> 0;
    const sw = new BW(64 + storeName.length + fieldName.length + valueJson.length);
    sw.u8(3);
    sw.u32(storeId >>> 0);
    sw.u32(relaySeq);
    sw.str(storeName);
    sw.str(fieldName);
    sw.str(valueJson);
    const res = callBrokerReplay(actorIdx, sw.out());
    if (res.rc !== 1) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_REPLAY_DENIED: broker_admit_replay_entry rejected store_update ${storeName}.${fieldName} (rc=${res.rc})`);
    }
    stats.brokerAdmittedReplayEntries += 1;
  }

  function allocAdoptSynthId(nsKey) {
    const ns = nsKey >>> 0;
    const id = adoptSynthIdCounters.has(ns) ? adoptSynthIdCounters.get(ns) : SYNTH_ADOPT_ID_MIN;
    if (!Number.isSafeInteger(id) || id < SYNTH_ADOPT_ID_MIN || id > SYNTH_ADOPT_ID_MAX) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError('SSR_ADOPT_REJECTED: synthetic adopt node ID space exhausted');
    }
    adoptSynthIdCounters.set(ns, id + 1);
    return id >>> 0;
  }

  function makeTransientSynthIdAllocator() {
    let next = SYNTH_ADOPT_ID_MIN;
    return () => {
      if (!Number.isSafeInteger(next) || next < SYNTH_ADOPT_ID_MIN || next > SYNTH_ADOPT_ID_MAX) {
        stats.blockedAttacks += 1;
        throw new HydrationMismatchError('SSR_ADOPT_REJECTED: synthetic adopt node ID space exhausted');
      }
      const id = next;
      next = id + 1;
      return id >>> 0;
    };
  }

  function serializeAdoptSubtree(slotName, rootNodeId, containerEl, bindByParentAndIndex, allocSynthId = makeTransientSynthIdAllocator()) {
    const outNodes = [];
    const walk = (parentEl, parentId) => {
      const boundMap = bindByParentAndIndex ? (bindByParentAndIndex.get(parentId) || null) : null;
      const flatChildren = [];
      const rawChildren = parentEl.childNodes || [];
      for (let i = 0; i < rawChildren.length; i++) {
        const ch = rawChildren[i];
        const nextIdx = flatChildren.length;
        const bound = boundMap ? boundMap.get(nextIdx) : null;
        if (
          parentEl.nodeType === 1
          && parentEl.tagName === 'TABLE'
          && ch.nodeType === 1
          && ch.tagName === 'TBODY'
          && ch.attributes.length === 0
          && bound
          && bound.kind === 0
          && bound.ltag === 'tr'
        ) {
          for (const tr of ch.childNodes) flatChildren.push(tr);
        } else {
          flatChildren.push(ch);
        }
      }
      for (let idx = 0; idx < flatChildren.length; idx++) {
        const ch = flatChildren[idx];
        const bound = boundMap ? boundMap.get(idx) : null;
        const nodeId = bound ? bound.nodeId : allocSynthId();
        if (ch.nodeType === 1) {
          const isSvg = ch.namespaceURI === SVG_NS;
          const kind = isSvg ? 1 : 0;
          const tag = isSvg ? ch.tagName : ch.tagName.toLowerCase();
          const attrs = [];
          const attrList = ch.attributes || [];
          for (let ai = 0; ai < attrList.length; ai++) {
            const a = attrList[ai];
            attrs.push([a.name, a.value]);
          }
          outNodes.push({ nodeId, parentId, kind, isOpaque: false, tag, attrs });
          walk(ch, nodeId);
        } else if (ch.nodeType === 3) {
          outNodes.push({ nodeId, parentId, kind: 2, isOpaque: false, tag: '', attrs: [] });
        } else if (ch.nodeType === 8) {
          if (ch.nodeValue === 'wte' || ch.nodeValue === 'wt') {
            outNodes.push({ nodeId, parentId, kind: 3, isOpaque: false, tag: '', attrs: [] });
          } else {
            throw new HydrationMismatchError('SSR_ADOPT_REJECTED: unexpected comment node in SSR slot subtree');
          }
        } else {
          throw new HydrationMismatchError(`SSR_ADOPT_REJECTED: unsupported DOM nodeType ${ch.nodeType} in SSR slot subtree`);
        }
      }
      if (boundMap) {
        for (const expectedIdx of boundMap.keys()) {
          if (expectedIdx >= flatChildren.length) {
            throw new HydrationMismatchError(`SSR_HYDRATION_MISMATCH: missing child[${expectedIdx}] under parent ${parentId} in observed SSR DOM`);
          }
        }
      }
    };
    walk(containerEl, rootNodeId);
    const bw = new BW(128 + outNodes.length * 48);
    bw.str(slotName);
    bw.u32(rootNodeId >>> 0);
    bw.u32(outNodes.length);
    for (const n of outNodes) {
      bw.u32(n.nodeId >>> 0);
      bw.u32(n.parentId >>> 0);
      bw.u8(n.kind);
      bw.u8(n.isOpaque ? 1 : 0);
      bw.str(n.tag);
      bw.u32(n.attrs.length);
      for (const [ak, av] of n.attrs) {
        bw.str(ak);
        bw.str(av);
      }
    }
    return bw.out();
  }

  function validateSwapFragmentWithBroker(slotId, fragment) {
    if (!domSlotsInitialized || !brokerEx || typeof brokerEx.broker_adopt_subtree !== 'function') {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_SWAP_REJECTED: broker_adopt_subtree unavailable for swap slot ${slotId}`);
    }
    let slotActorIdx = slotOwners.has(slotId) ? slotOwners.get(slotId) : -1;
    if (slotActorIdx < 0) {
      const m = /^a(0|[1-9]\d*)$/.exec(slotId);
      if (m) slotActorIdx = Number(m[1]);
    }
    if (!Number.isInteger(slotActorIdx) || slotActorIdx < 0) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_SWAP_REJECTED: unknown swap slot ${slotId}`);
    }
    const payload = serializeAdoptSubtree(slotId, 0x7fffffff, fragment, null, makeTransientSynthIdAllocator());
    const res = callBrokerWfrm('broker_adopt_subtree', slotActorIdx, payload);
    try { brokerResetActorDom(slotActorIdx); } catch {}
    if (res.rc !== 1) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_SWAP_REJECTED: tampered template[data-wodget-swap="${slotId}"] rejected (rc=${res.rc})`);
    }
  }

  function adoptSubtreeBeforeHydrateFrame(expectedActorIdx, hydrateBytes) {
    if (!domSlotsInitialized || !brokerEx || typeof brokerEx.broker_adopt_subtree !== 'function') {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError('SSR_ADOPT_REJECTED: broker_adopt_subtree unavailable');
    }
    const r = new BR(hydrateBytes);
    if (r.u32() !== WFRM) throw new HydrationMismatchError('bad actor hydrate frame magic');
    const pCount = r.u32();
    const roots = [];
    const bindByParentAndIndex = new Map();
    const seenRootEls = new Set();
    for (let i = 0; i < pCount; i++) {
      const op = r.u8v();
      if (op === 14) {
        const rid = r.u32(), actorIdx = r.u32(), name = r.str(), expectedChildren = r.u32();
        if (expectedActorIdx !== null && actorIdx !== expectedActorIdx) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindRoot denied for actor ${actorIdx}`);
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
        if (el._isActorRoot || typeof el._actorIdx === 'number' || seenRootEls.has(el)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindRoot collision on actor root a${actorIdx} (${name})`);
        }
        if (el.childNodes.length !== expectedChildren) {
          throw new HydrationMismatchError(`actor root a${actorIdx} (${name}) child count mismatch: expected ${expectedChildren}, got ${el.childNodes.length}`);
        }
        seenRootEls.add(el);
        roots.push({ rid, actorIdx, slotName, el });
      } else if (op === 17) {
        const rid = r.u32(), actorIdx = r.u32(), slotId = r.str(), name = r.str(), expectedChildren = r.u32();
        if (expectedActorIdx !== null && actorIdx !== expectedActorIdx) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindSlotRoot denied for actor ${actorIdx}`);
        }
        if (!SLOT_ID_RE.test(slotId) || slotOwners.get(slotId) !== actorIdx || !actorNameMatchesManifest(actorIdx, name)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindSlotRoot denied for slot ${slotId} (${name})`);
        }
        let el = null;
        if (hostSurfaceSlots.size > 0) {
          el = hostSurfaceSlots.get(slotId) || null;
        } else if (rootEl && typeof rootEl.querySelectorAll === 'function') {
          for (const cand of rootEl.querySelectorAll(`[data-wodget-slot="${slotId}"]`)) {
            if (hasSlotAncestorWithin(cand, rootEl)) continue;
            if (cand._isActorRoot || typeof cand._actorIdx === 'number' || nodeActorIdx(cand) >= 0) continue;
            if (nestsWithAnyActorRoot(cand) || seenRootEls.has(cand)) continue;
            el = cand;
            break;
          }
        }
        if (!el) throw new HydrationMismatchError(`missing pre-rendered slot root ${slotId} (${name})`);
        if (el.dataset && el.dataset.actorRoot && el.dataset.actorRoot !== name) {
          throw new HydrationMismatchError(`mismatched slot root ${slotId} (${name}): found ${el.dataset.actorRoot}`);
        }
        if (el.dataset && el.dataset.compartment && el.dataset.compartment !== name) {
          throw new HydrationMismatchError(`mismatched slot compartment ${slotId} (${name}): found ${el.dataset.compartment}`);
        }
        if (el.childNodes.length !== expectedChildren) {
          throw new HydrationMismatchError(`slot root ${slotId} (${name}) child count mismatch: expected ${expectedChildren}, got ${el.childNodes.length}`);
        }
        seenRootEls.add(el);
        roots.push({ rid, actorIdx, slotName: slotId, el });
      } else if (op === 15) {
        const id = r.u32(), parentId = r.u32(), childIndex = r.u32(), kind = r.u8v(), tagOrText = r.str();
        r.u32(); // expectedChildren
        let m = bindByParentAndIndex.get(parentId);
        if (!m) { m = new Map(); bindByParentAndIndex.set(parentId, m); }
        m.set(childIndex, { nodeId: id, kind, ltag: (kind === 0 || kind === 1) ? tagOrText.toLowerCase() : '' });
      } else if (op === 0) { r.u32(); r.u32(); r.str(); }
      else if (op === 1) { r.u32(); r.str(); r.u8v(); }
      else if (op === 2 || op === 3 || op === 5) { r.u32(); r.str(); }
      else if (op === 4) { r.u32(); r.str(); r.str(); }
      else if (op === 6) { r.u32(); const pk = r.u8v(); if (pk === 0) r.str(); else r.u8v(); }
      else if (op === 7) { r.u32(); r.str(); r.u32(); r.u8v(); }
      else if (op === 8) { r.u32(); r.u32(); r.u32(); }
      else if (op === 9) { r.u32(); }
      else if (op === 10) { r.u32(); r.u8v(); r.u8v(); }
      else if (op === 11 || op === 12) { r.u32(); r.u8v(); }
      else if (op === 13) { r.u32(); r.str(); r.u32(); r.str(); }
      else if (op === 16) { r.u32(); r.u32(); r.str(); r.str(); }
      else { throw new HydrationMismatchError(`unsupported opcode ${op} in hydrate frame`); }
    }
    const adoptNs = resolveDomBrokerNamespace(expectedActorIdx);
    const allocSynthId = () => allocAdoptSynthId(adoptNs);
    for (const root of roots) {
      const payload = serializeAdoptSubtree(root.slotName, root.rid, root.el, bindByParentAndIndex, allocSynthId);
      const adoptRes = callBrokerWfrm('broker_adopt_subtree', adoptNs, payload);
      if (adoptRes.rc !== 1) {
        stats.blockedAttacks += 1;
        throw new HydrationMismatchError(`SSR_ADOPT_REJECTED: broker_adopt_subtree denied slot ${root.slotName} for actor ${root.actorIdx} (rc=${adoptRes.rc})`);
      }
      stats.adoptedSubtrees += 1;
    }
  }

  let brokerSwapAdmitter = null;
  function recordStrictSwapRollback(slot, tpl, meta) {
    if (!confirmReplay || !slot) return;
    strictSwapRollbacks.push({
      slot,
      prevNodes: Array.from(slot.childNodes),
      tplParent: tpl ? tpl.parentNode : null,
      tplNext: tpl ? tpl.nextSibling : null,
      tplClone: tpl ? tpl.cloneNode(true) : null,
      metaParent: meta ? meta.parentNode : null,
      metaNext: meta ? meta.nextSibling : null,
      meta: meta || null,
    });
  }
  function registerBrokerSwapAdmitter() {
    if (!domSlotsInitialized || !brokerEx || typeof brokerEx.broker_adopt_subtree !== 'function') return;
    if (!brokerSwapAdmitter) {
      brokerSwapAdmitter = (slotId, fragment) => {
        validateSwapFragmentWithBroker(slotId, fragment);
      };
      brokerSwapAdmitter.resolveSlot = (slotId) => hostSurfaceSlots.get(slotId) || null;
      if (confirmReplay) {
        brokerSwapAdmitter.onBeforeSwap = (slot, tpl, meta) => {
          recordStrictSwapRollback(slot, tpl, meta);
        };
      }
    }
    if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ === 'function') {
      globalThis.__WODGET_REGISTER_SWAP_ADMITTER__(rootEl, brokerSwapAdmitter);
    }
  }

  function flushSwaps(markHydrated = true) {
    const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
    if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_FLUSH_SWAPS__ === 'function') {
      registerBrokerSwapAdmitter();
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
          try {
            validateSwapFragmentWithBroker(slotId, tpl.content);
          } catch (swapErr) {
            tpl.remove();
            if (sentinel) sentinel.remove();
            throw swapErr;
          }
          recordStrictSwapRollback(slot, tpl, sentinel);
          preHydrateJournal.swapSlot(rootEl, slot, tpl.content);
          tpl.remove();
          if (sentinel) sentinel.remove();
        }
      }
      for (const meta of document.querySelectorAll('meta[data-wodget-swap-end]')) {
        if (matchesPrefix(meta)) meta.remove();
      }
    }
    if (markHydrated) {
      finalizeHydratedRoot();
    }
  }

  function replayPrefixMatches(el, domPrefix) {
    const p = el.getAttribute('data-wodget-prefix') || '';
    if (confirmReplay) {
      return domPrefix ? (p === domPrefix) : !p;
    }
    if (p) return Boolean(domPrefix) && p === domPrefix;
    return !domPrefix || (typeof document !== 'undefined' && rootEl === document.getElementById('app'));
  }

  const STRICT_EFFECT_KEYS = new Set(['effect_id', 'actor', 'op', 'body', 'kind', 'variant', 'payload', 'code', 'message']);
  const STRICT_STORE_UPDATE_KEYS = new Set(['kind', 'store', 'field', 'relay_seq', 'value_json', 'tx_id', 'relay_batch']);
  const STRICT_ENVELOPE_KEYS = new Set(['schema_version', 'actor_idx', 'actor_name', 'entries', 'store_updates', 'store_revisions']);
  const CANONICAL_ACTOR_TAG_RE = /^a(0|[1-9]\d*)$/;

  function hasOtherMountedSsrRootWithPrefix(prefix) {
    if (!prefix || typeof document === 'undefined' || typeof document.querySelectorAll !== 'function') return false;
    for (const el of document.querySelectorAll('[data-wodget-ssr="true"][data-wodget-dom-prefix]')) {
      if (el !== rootEl && (el.getAttribute('data-wodget-dom-prefix') || '') === prefix) {
        return true;
      }
    }
    return false;
  }

  // Classify every replay <script> element in the document ONCE per mount
  // (Finding 4 + Recovery Plan §3: O(1) DOM scan, canonical actor tags, exact
  // prefix ownership, rejection of unknown/duplicate/non-canonical selected tags).
  function indexReplayScripts(domPrefix, isPerActorMode, actorCount = 0) {
    const strict = Boolean(confirmReplay);
    const sharedScripts = [];
    const perActorScripts = new Map();
    if (typeof document === 'undefined') return { sharedScripts, perActorScripts };

    const allScripts = document.querySelectorAll(
      'script[type="application/json"][data-wodget-replay], script[type="application/wodget-replay+json"]'
    );
    for (const scriptEl of allScripts) {
      const hasAttrPrefix = scriptEl.hasAttribute('data-wodget-prefix');
      const attrPrefix = scriptEl.getAttribute('data-wodget-prefix') || '';
      const tag = scriptEl.getAttribute('data-wodget-replay') || '';

      if (hasAttrPrefix && attrPrefix !== domPrefix) {
        continue;
      }
      if (!hasAttrPrefix && domPrefix) {
        if (tag !== domPrefix) {
          continue;
        }
      }

      if (isPerActorMode) {
        if (CANONICAL_ACTOR_TAG_RE.test(tag)) {
          if (!replayPrefixMatches(scriptEl, domPrefix)) continue;
          const idx = Number(tag.slice(1));
          if (!Number.isInteger(idx) || idx < 0 || idx >= actorCount) {
            if (strict) {
              throw new HydrationMismatchError(`out-of-range per-actor replay script ${tag} for domPrefix "${domPrefix}"`);
            }
            continue;
          }
          let bucket = perActorScripts.get(idx);
          if (!bucket) {
            bucket = [];
            perActorScripts.set(idx, bucket);
          }
          if (strict && bucket.length >= 1) {
            throw new HydrationMismatchError(`duplicate per-actor replay envelope for a${idx}`);
          }
          bucket.push(scriptEl);
          continue;
        }

        if (strict) {
          if (hasAttrPrefix && attrPrefix === domPrefix) {
            if (/^a\d+$/.test(tag)) {
              throw new HydrationMismatchError(`non-canonical per-actor replay tag "${tag}" for domPrefix "${domPrefix}"`);
            }
            if (domPrefix ? (tag === domPrefix) : (!tag || tag === 'true')) {
              throw new HydrationMismatchError(`unexpected non-per-actor replay script "${tag}" in per-actor hydration mode`);
            }
            throw new HydrationMismatchError(`unknown replay tag "${tag}" for domPrefix "${domPrefix}"`);
          }
          if (domPrefix && tag === domPrefix) {
            throw new HydrationMismatchError(`unexpected non-per-actor replay script "${tag}" in per-actor hydration mode`);
          }
          if (!domPrefix) {
            if (!tag || tag === 'true') {
              throw new HydrationMismatchError(`unexpected non-per-actor replay script "${tag}" in per-actor hydration mode`);
            }
            if (/^a\d+$/.test(tag)) {
              throw new HydrationMismatchError(`non-canonical per-actor replay tag "${tag}" for domPrefix "${domPrefix}"`);
            }
            if (!hasOtherMountedSsrRootWithPrefix(tag)) {
              throw new HydrationMismatchError(`unknown replay tag "${tag}" for domPrefix "${domPrefix}"`);
            }
          }
        }
        continue;
      }

      // Shared (Option A) hydration mode.
      // Option A scopes prefixed roots via `data-wodget-replay="<domPrefix>"`
      // (with optional matching `data-wodget-prefix`), and unprefixed roots via
      // `data-wodget-replay=""` / `"true"` without a mismatched prefix.
      const isSharedMatch = domPrefix
        ? (tag === domPrefix && (!hasAttrPrefix || attrPrefix === domPrefix))
        : ((!tag || tag === 'true') && !attrPrefix);
      if (isSharedMatch) {
        sharedScripts.push(scriptEl);
        continue;
      }
      if (strict) {
        if (hasAttrPrefix && attrPrefix === domPrefix) {
          if (/^a\d+$/.test(tag)) {
            throw new HydrationMismatchError(`unexpected per-actor replay envelope "${tag}" in shared hydration mode`);
          }
          throw new HydrationMismatchError(`unknown replay tag "${tag}" in shared hydration mode for domPrefix "${domPrefix}"`);
        }
        if (!domPrefix) {
          if (/^a\d+$/.test(tag)) {
            throw new HydrationMismatchError(`unexpected per-actor replay envelope "${tag}" in shared hydration mode`);
          }
          if (!hasOtherMountedSsrRootWithPrefix(tag)) {
            throw new HydrationMismatchError(`unknown replay tag "${tag}" in shared hydration mode for domPrefix "${domPrefix}"`);
          }
        }
      }
    }
    return { sharedScripts, perActorScripts };
  }

  function isPlainReplayObject(v) {
    if (!v || typeof v !== 'object' || Array.isArray(v)) return false;
    const proto = Object.getPrototypeOf(v);
    return proto === Object.prototype || proto === null;
  }

  function isValidU32(v) {
    return typeof v === 'number' && Number.isInteger(v) && v >= 0 && v <= 0xffffffff;
  }

  function isValidPosU32(v) {
    return typeof v === 'number' && Number.isInteger(v) && v > 0 && v <= 0xffffffff;
  }

  function validateStrictReplayEffectEntry(entry, expectedActorIdx = null) {
    if (!isPlainReplayObject(entry)) {
      throw new HydrationMismatchError('strict replay entry must be a plain JSON object');
    }
    for (const k of Object.keys(entry)) {
      if (!STRICT_EFFECT_KEYS.has(k)) {
        throw new HydrationMismatchError(`strict replay entry contains unsupported field "${k}"`);
      }
    }
    if (!isValidU32(entry.effect_id)) {
      throw new HydrationMismatchError(`strict replay entry has invalid effect_id: ${String(entry.effect_id)}`);
    }
    if (!isValidU32(entry.actor)) {
      throw new HydrationMismatchError(`strict replay entry has invalid actor: ${String(entry.actor)}`);
    }
    if (expectedActorIdx !== null && entry.actor !== expectedActorIdx) {
      throw new HydrationMismatchError(`strict replay entry actor mismatch: expected ${expectedActorIdx}, got ${entry.actor}`);
    }
    const declaredActorCount = Number(config.actor_count);
    if (Number.isInteger(declaredActorCount) && declaredActorCount > 0 && entry.actor >= declaredActorCount) {
      throw new HydrationMismatchError(`strict replay entry actor ${entry.actor} out of range (actor_count=${declaredActorCount})`);
    }
    if (typeof entry.op !== 'string' || !entry.op) {
      throw new HydrationMismatchError('strict replay entry missing non-empty string op');
    }
    if (typeof entry.body !== 'string') {
      throw new HydrationMismatchError(`strict replay entry for ${entry.op} missing string body`);
    }
    if (entry.kind === 'ok') {
      if (!Object.prototype.hasOwnProperty.call(entry, 'payload') || typeof entry.payload !== 'string') {
        throw new HydrationMismatchError(`strict replay ok entry for ${entry.op} missing string payload`);
      }
      if (entry.variant !== undefined || entry.code !== undefined || entry.message !== undefined) {
        throw new HydrationMismatchError(`strict replay ok entry for ${entry.op} contains unexpected error/tagged fields`);
      }
    } else if (entry.kind === 'tagged') {
      if (typeof entry.variant !== 'string' || !entry.variant) {
        throw new HydrationMismatchError(`strict replay tagged entry for ${entry.op} missing non-empty variant`);
      }
      if (!Object.prototype.hasOwnProperty.call(entry, 'payload') || typeof entry.payload !== 'string') {
        throw new HydrationMismatchError(`strict replay tagged entry for ${entry.op} missing string payload`);
      }
      if (entry.code !== undefined || entry.message !== undefined) {
        throw new HydrationMismatchError(`strict replay tagged entry for ${entry.op} contains unexpected error fields`);
      }
    } else if (entry.kind === 'error') {
      if (typeof entry.code !== 'string' || !entry.code) {
        throw new HydrationMismatchError(`strict replay error entry for ${entry.op} missing non-empty code`);
      }
      if (typeof entry.message !== 'string') {
        throw new HydrationMismatchError(`strict replay error entry for ${entry.op} missing string message`);
      }
      if (entry.variant !== undefined || entry.payload !== undefined) {
        throw new HydrationMismatchError(`strict replay error entry for ${entry.op} contains unexpected ok/tagged fields`);
      }
    } else {
      throw new HydrationMismatchError(`strict replay entry has unsupported kind "${String(entry.kind)}"`);
    }
  }

  function validateStrictReplayStoreUpdate(su, actorIdx) {
    if (!isPlainReplayObject(su)) {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} must be a plain JSON object`);
    }
    for (const k of Object.keys(su)) {
      if (!STRICT_STORE_UPDATE_KEYS.has(k)) {
        throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} contains unsupported field "${k}"`);
      }
    }
    if (su.kind !== 'store_update') {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} has invalid kind "${String(su.kind)}"`);
    }
    if (typeof su.store !== 'string' || !su.store) {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} missing non-empty store`);
    }
    if (typeof su.field !== 'string' || !su.field) {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} missing non-empty field`);
    }
    if (!isValidPosU32(su.relay_seq)) {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} has invalid relay_seq: ${String(su.relay_seq)}`);
    }
    if (typeof su.value_json !== 'string') {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} missing string value_json`);
    }
    try {
      JSON.parse(su.value_json);
    } catch {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} has malformed value_json`);
    }
    if (su.tx_id !== undefined && !isValidPosU32(su.tx_id)) {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} has invalid tx_id: ${String(su.tx_id)}`);
    }
    if (su.relay_batch !== undefined && !isValidPosU32(su.relay_batch)) {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} has invalid relay_batch: ${String(su.relay_batch)}`);
    }
  }

  function clearReplayScripts(domPrefix) {
    if (typeof document === 'undefined') return;
    for (const scriptEl of document.querySelectorAll('script[type="application/json"][data-wodget-replay], script[type="application/wodget-replay+json"]')) {
      const tag = scriptEl.getAttribute('data-wodget-replay') || '';
      const isPerActorTag = /^a\d+$/.test(tag);
      const matches = isPerActorTag
        ? replayPrefixMatches(scriptEl, domPrefix)
        : (domPrefix ? (tag === domPrefix) : (!tag || tag === 'true'));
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

  function collectReplayEntries(domPrefix, preIndexedScripts = null) {
    const strict = Boolean(confirmReplay);
    const entries = [];
    if (typeof document === 'undefined') return entries;
    const pushEntry = (entry) => {
      if (!entry || typeof entry !== 'object') return;
      entries.push(entry);
    };
    const scripts = preIndexedScripts
      ? preIndexedScripts
      : indexReplayScripts(domPrefix, false, 0).sharedScripts;
    for (const scriptEl of scripts) {
      const raw = scriptEl.textContent || '';
      if (!raw.trim()) {
        if (strict) throw new HydrationMismatchError(`empty replay script block for prefix "${domPrefix}"`);
        continue;
      }
      let parsed;
      try {
        parsed = JSON.parse(raw);
      } catch (err) {
        recordError('hydrate_replay_parse', String(err && err.message || err));
        if (strict) {
          throw new HydrationMismatchError(`malformed replay JSON: ${String(err && err.message || err)}`);
        }
        continue;
      }
      if (strict) {
        if (!Array.isArray(parsed)) {
          throw new HydrationMismatchError('strict replay batch must be a JSON array');
        }
        for (const item of parsed) {
          validateStrictReplayEffectEntry(item, null);
          entries.push(item);
        }
      } else if (Array.isArray(parsed)) {
        for (const item of parsed) pushEntry(item);
      } else {
        pushEntry(parsed);
      }
    }
    return entries;
  }

  function deliverReplayEntryForActor(ex, effectId, entry) {
    if (entry.kind === 'ok') {
      const text = typeof entry.payload === 'string' ? entry.payload : JSON.stringify(entry.payload ?? null);
      const dw = new BW(text.length + 16);
      dw.u32(effectId);
      dw.str(text);
      return callWasm(ex, 'actor', 'actor_deliver_response', dw.out());
    }
    if (entry.kind === 'tagged') {
      const tagStr = String(entry.variant ?? '');
      const text = typeof entry.payload === 'string' ? entry.payload : JSON.stringify(entry.payload ?? null);
      const dw = new BW(tagStr.length + text.length + 24);
      dw.u32(effectId);
      dw.str(tagStr);
      dw.str(text);
      return callWasm(ex, 'actor', 'actor_deliver_tagged_response', dw.out());
    }
    if (entry.kind === 'error') {
      const code = String(entry.code ?? 'unavailable');
      const msg = String(entry.message ?? '');
      const dw = new BW(code.length + msg.length + 24);
      dw.u32(effectId);
      dw.str(code);
      dw.str(msg);
      return callWasm(ex, 'actor', 'actor_deliver_error', dw.out());
    }
    return null;
  }

  function deliverReplayEntry(effectId, entry) {
    return deliverReplayEntryForActor(actorEx, effectId, entry);
  }
"#;

pub(super) const MOUNT_HYDRATE_LEGACY_DECODE_AND_OPEN: &str = r#"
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
      if (ek === 1) {
        const rawId = r.u32(), rawActor = r.u32(), opKind = r.u8v(), op = r.str(), body = r.str();
        effects.push({ k: 1, id: rawId, localId: rawId, actor: rawActor, opKind, op, body });
      } else if (ek === 2) {
        const rawId = r.u32();
        effects.push({ k: 2, id: rawId, localId: rawId, actor: null });
      } else if (ek === 3) {
        const rawId = r.u32(), ms = r.u32();
        effects.push({ k: 3, id: rawId, localId: rawId, actor: null, ms });
      }
    }
    for (let i = 0; i < 7; i++) stats.telemetry[i] = r.u32();
    return effects;
  }

  async function hydrateSsr() {
    hydrationGateActive = true;
    hydrationGateHold = true;
    if (confirmReplay) strictHydrationHold = true;
    const sharedActorCount = Math.max(1, Number(config.actor_count) || 1);
    if (!brokerEx || typeof brokerEx.broker_hydration_begin !== 'function' || brokerEx.broker_hydration_begin(sharedActorCount >>> 0) !== 1) {
      throw new HydrationMismatchError('HYDRATION_GATE_FAILED: broker_hydration_begin rejected');
    }
    try {
      flushSwaps(!confirmReplay);
    } catch (swapErr) {
      if (confirmReplay || !(swapErr instanceof HydrationMismatchError)) {
        try { if (brokerEx && typeof brokerEx.broker_hydration_confirm === 'function') brokerEx.broker_hydration_confirm(0); } catch {}
        discardStrictHydrationHold();
        if (confirmReplay) preHydrateJournal.clearRoot(rootEl);
        throw swapErr;
      }
      recordError('hydration_swap_rejected', String(swapErr && swapErr.message || swapErr));
      try { brokerEx.broker_hydration_confirm(0); } catch {}
      hydrationGateActive = false;
      hydrationGateHold = false;
      brokerResetActorDom(SHARED_MULTI_ACTOR_SENTINEL);
      const savedFocus = preHydrateJournal.captureFocus(rootEl);
      const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
      rootEl.replaceChildren();
      clearHostSurfaceElements(false);
      layoutSlots.clear();
      await resetActorInstance();
      stats.hydrationFallback = true;
      mountCsrFallback(domPrefix, savedFocus);
      return;
    }
"#;

pub(super) const MOUNT_HYDRATE_PER_ACTOR: &str = r#"
  async function resetActorSlot(slot) {
    if (slot.ex && typeof slot.ex.actor_dispose === 'function') {
      try { slot.ex.actor_dispose(); } catch {}
    }
    if (slot.idx === 0 || actorEx === slot.ex) {
      actorEx = null;
      aMem = null;
    }
    slot.ex = null;
    slot.mem = null;
    if (stats.disposed || mountAborted || !slot.mod) return;
    let freshInst;
    try {
      freshInst = await WebAssembly.instantiate(slot.mod, makeWasiImports(() => slot.mem, null));
    } catch (err) {
      if (isWasmMemoryAllocationError(err)) {
        const liveCount = actorSlots.reduce((n, s) => n + (s && s.ex ? 1 : 0), 0);
        throw makeWasmAllocationError(err, 'actor', actorSlots.length, liveCount);
      }
      throw err;
    }
    const freshEx = freshInst && freshInst.exports ? freshInst.exports : null;
    if (stats.disposed || mountAborted) {
      if (freshEx && typeof freshEx.actor_dispose === 'function') {
        try { freshEx.actor_dispose(); } catch {}
      }
      return;
    }
    slot.ex = freshEx;
    slot.mem = slot.ex ? slot.ex.memory : null;
    slot.faulted = false;
    slot.hydrating = false;
    slot.storeRelaySeqOffset = 0;
    slot.capFlags = slot.ex && typeof slot.ex.actor_capabilities_flags === 'function'
      ? (slot.ex.actor_capabilities_flags() >>> 0)
      : 1;
    if (slot.idx === 0) {
      actorEx = slot.ex;
      aMem = slot.mem;
    }
  }

  function seedLiveStoreSnapshot(store, field, relaySeq, valueJson) {
    if (typeof store !== 'string' || typeof field !== 'string' || typeof valueJson !== 'string') return;
    const key = `${store}.${field}`;
    const seq = Number.isInteger(Number(relaySeq)) ? Number(relaySeq) : 0;
    const prev = liveStoreSnapshots.get(key);
    if (!prev || seq >= prev.relaySeq) {
      liveStoreSnapshots.set(key, { store, field, relaySeq: seq, valueJson });
    }
  }

  function collectActorReplayBlock(actorIdx, domPrefix, preIndexedScripts = null) {
    const strict = Boolean(confirmReplay);
    const block = { entries: [], storeUpdates: [], storeRevisions: {} };
    if (typeof document === 'undefined') return block;
    const scripts = preIndexedScripts
      ? preIndexedScripts
      : (indexReplayScripts(domPrefix, true, actorSlots.length).perActorScripts.get(actorIdx) || []);
    let matchedBlocks = 0;
    for (const scriptEl of scripts) {
      matchedBlocks += 1;
      if (strict && matchedBlocks > 1) {
        throw new HydrationMismatchError(`duplicate per-actor replay envelope for a${actorIdx}`);
      }
      const raw = scriptEl.textContent || '';
      if (!raw.trim()) {
        if (strict) {
          throw new HydrationMismatchError(`empty per-actor replay script for a${actorIdx}`);
        }
        continue;
      }
      let parsed;
      try {
        parsed = JSON.parse(raw);
      } catch (err) {
        recordError('hydrate_replay_parse', String(err && err.message || err));
        throw new HydrationMismatchError(`invalid per-actor replay JSON for a${actorIdx}`);
      }
      if (strict) {
        if (!isPlainReplayObject(parsed)) {
          throw new HydrationMismatchError(`strict per-actor replay envelope for a${actorIdx} must be a plain JSON object`);
        }
        for (const k of Object.keys(parsed)) {
          if (!STRICT_ENVELOPE_KEYS.has(k)) {
            throw new HydrationMismatchError(`strict per-actor replay envelope for a${actorIdx} contains unsupported field "${k}"`);
          }
        }
        if (parsed.schema_version !== 1) {
          throw new HydrationMismatchError(`unsupported per-actor replay schema_version for a${actorIdx}: ${String(parsed.schema_version)}`);
        }
        if (parsed.actor_idx !== actorIdx) {
          throw new HydrationMismatchError(`per-actor replay actor_idx mismatch: expected ${actorIdx}, got ${String(parsed.actor_idx)}`);
        }
        if (parsed.actor_name !== undefined) {
          const slot = actorSlots[actorIdx];
          if (
            typeof parsed.actor_name !== 'string'
            || !actorNameMatchesManifest(actorIdx, parsed.actor_name)
            || (slot && parsed.actor_name !== slot.name)
          ) {
            throw new HydrationMismatchError(`per-actor replay actor_name mismatch for a${actorIdx}: ${String(parsed.actor_name)}`);
          }
        }
        if (!Array.isArray(parsed.store_updates)) {
          throw new HydrationMismatchError(`strict per-actor replay envelope for a${actorIdx} missing store_updates array`);
        }
        if (!isPlainReplayObject(parsed.store_revisions)) {
          throw new HydrationMismatchError(`strict per-actor replay envelope for a${actorIdx} missing store_revisions object`);
        }
        if (!Array.isArray(parsed.entries)) {
          throw new HydrationMismatchError(`strict per-actor replay envelope for a${actorIdx} missing entries array`);
        }
        const seenBatches = new Set();
        let activeBatch = null;
        let activeBatchTxId = undefined;
        let activeBatchHasTxId = false;
        const closeActiveBatch = () => {
          if (activeBatch !== null) {
            seenBatches.add(activeBatch);
            activeBatch = null;
            activeBatchTxId = undefined;
            activeBatchHasTxId = false;
          }
        };
        const checkContiguousBatch = (su) => {
          const batchId = su.relay_batch !== undefined ? su.relay_batch : null;
          const hasTx = su.tx_id !== undefined;
          if (batchId !== activeBatch) {
            closeActiveBatch();
            if (batchId !== null && seenBatches.has(batchId)) {
              throw new HydrationMismatchError(`non-contiguous relay_batch ${batchId} in per-actor replay for a${actorIdx}`);
            }
            activeBatch = batchId;
            activeBatchHasTxId = hasTx;
            activeBatchTxId = su.tx_id;
          } else if (batchId !== null) {
            if (hasTx !== activeBatchHasTxId || su.tx_id !== activeBatchTxId) {
              throw new HydrationMismatchError(`inconsistent tx_id within relay_batch ${batchId} in per-actor replay for a${actorIdx}`);
            }
          }
        };
        for (const su of parsed.store_updates) {
          validateStrictReplayStoreUpdate(su, actorIdx);
          checkContiguousBatch(su);
          block.storeUpdates.push(su);
          if (isStoreApprovedForActor(actorIdx, su.store)) {
            seedLiveStoreSnapshot(su.store, su.field, su.relay_seq, su.value_json);
          }
        }
        closeActiveBatch();
        for (const [k, rev] of Object.entries(parsed.store_revisions)) {
          if (typeof k !== 'string' || !k.includes('.') || k.length < 3 || !isValidPosU32(rev)) {
            throw new HydrationMismatchError(`invalid store_revisions entry "${k}" on a${actorIdx}`);
          }
          block.storeRevisions[k] = rev;
          const existing = liveStoreSnapshots.get(k);
          if (existing && rev > existing.relaySeq) existing.relaySeq = rev;
        }
        for (const item of parsed.entries) {
          if (isPlainReplayObject(item) && item.kind === 'store_update') {
            validateStrictReplayStoreUpdate(item, actorIdx);
            checkContiguousBatch(item);
            block.entries.push(item);
            if (isStoreApprovedForActor(actorIdx, item.store)) {
              seedLiveStoreSnapshot(item.store, item.field, item.relay_seq, item.value_json);
            }
          } else {
            closeActiveBatch();
            validateStrictReplayEffectEntry(item, actorIdx);
            block.entries.push(item);
          }
        }
        continue;
      }
      if (Array.isArray(parsed)) {
        for (const item of parsed) {
          if (!item || typeof item !== 'object') continue;
          if (item.kind === 'store_update') {
            block.storeUpdates.push(item);
            if (isStoreApprovedForActor(actorIdx, item.store)) {
              seedLiveStoreSnapshot(item.store, item.field, item.relay_seq, item.value_json);
            }
          } else {
            block.entries.push(item);
          }
        }
      } else if (parsed && typeof parsed === 'object') {
        if (parsed.actor_idx !== undefined && parsed.actor_idx !== actorIdx) {
          throw new HydrationMismatchError(`per-actor replay actor_idx mismatch: expected ${actorIdx}, got ${parsed.actor_idx}`);
        }
        if (Array.isArray(parsed.store_updates)) {
          for (const su of parsed.store_updates) {
            if (!su || typeof su !== 'object') continue;
            block.storeUpdates.push(su);
            if (isStoreApprovedForActor(actorIdx, su.store)) {
              seedLiveStoreSnapshot(su.store, su.field, su.relay_seq, su.value_json);
            }
          }
        }
        if (parsed.store_revisions && typeof parsed.store_revisions === 'object') {
          for (const [k, rev] of Object.entries(parsed.store_revisions)) {
            const rNum = Number(rev);
            if (Number.isInteger(rNum)) {
              block.storeRevisions[k] = rNum;
              const existing = liveStoreSnapshots.get(k);
              if (existing && rNum > existing.relaySeq) existing.relaySeq = rNum;
            }
          }
        }
        if (Array.isArray(parsed.entries)) {
          for (const item of parsed.entries) {
            if (!item || typeof item !== 'object') continue;
            if (item.kind === 'store_update') {
              block.entries.push(item);
              if (isStoreApprovedForActor(actorIdx, item.store)) {
                seedLiveStoreSnapshot(item.store, item.field, item.relay_seq, item.value_json);
              }
            } else {
              block.entries.push(item);
            }
          }
        }
      }
    }
    return block;
  }

  function decodeHydrateEffects(bytes, ownerIdx = null) {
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
      if (ek === 1) {
        const rawId = r.u32(), rawActor = r.u32(), opKind = r.u8v(), op = r.str(), body = r.str();
        const actor = (isPerActor && ownerIdx !== null) ? ownerIdx : rawActor;
        const id = (isPerActor && ownerIdx !== null) ? allocShellEffectId(ownerIdx, rawId, opKind === 2) : rawId;
        effects.push({ k: 1, id, localId: rawId, actor, opKind, op, body });
      } else if (ek === 2) {
        const rawId = r.u32();
        const id = (isPerActor && ownerIdx !== null) ? lookupShellEffectForCancel(ownerIdx, rawId) : rawId;
        effects.push({ k: 2, id, localId: rawId, actor: ownerIdx });
      } else if (ek === 3) {
        const rawId = r.u32(), ms = r.u32();
        const id = (isPerActor && ownerIdx !== null) ? allocShellEffectId(ownerIdx, rawId, false) : rawId;
        effects.push({ k: 3, id, localId: rawId, actor: ownerIdx, ms });
      } else if (ek === 4) {
        // P9: Suppress/discard outbound EFFECT_RELAY_STORE during hydration prepare/replay.
        r.u32(); r.str(); r.str(); r.str(); r.str();
      } else if (ek === 5) {
        // P9: Suppress/discard outbound EFFECT_RELAY_INVALIDATE during hydration prepare/replay.
        r.u32(); r.str(); const hasWhen = r.u8v(); if (hasWhen) r.str();
      } else if (ek === 6) {
        // P9: Suppress/discard outbound EFFECT_RELAY_STORE_TX during hydration prepare/replay.
        r.u32(); r.u32(); r.str(); r.str(); r.str(); r.str();
      }
    }
    for (let i = 0; i < 7; i++) stats.telemetry[i] = r.u32();
    return effects;
  }

  function deliverStoreUpdateToSlot(slot, store, field, relaySeq, valueJson) {
    if (!slot || !slot.ex || typeof slot.ex.actor_deliver_store_update !== 'function') return null;
    const uw = new BW(store.length + field.length + valueJson.length + 24);
    uw.str(store);
    uw.str(field);
    uw.u32(relaySeq >>> 0);
    uw.str(valueJson);
    return callWasm(slot.ex, 'actor', 'actor_deliver_store_update', uw.out());
  }

  function deliverStoreUpdateBatchToSlot(slot, updates) {
    if (!slot || !slot.ex || !Array.isArray(updates) || updates.length === 0) return null;
    if (typeof slot.ex.actor_deliver_store_update_batch !== 'function') return null;
    let estBytes = 4;
    for (const u of updates) {
      estBytes += u.store.length + u.field.length + u.valueJson.length + 24;
    }
    const bw = new BW(estBytes);
    bw.u32(updates.length);
    for (const u of updates) {
      bw.str(u.store);
      bw.str(u.field);
      bw.u32(u.relaySeq >>> 0);
      bw.str(u.valueJson);
    }
    return callWasm(slot.ex, 'actor', 'actor_deliver_store_update_batch', bw.out());
  }

  function resetActorDomSlots(actorIdx) {
    const slot = actorSlots[actorIdx];
    clearPendingListenersForActor(actorIdx);
    for (let i = deferredHostViewSyncs.length - 1; i >= 0; i--) {
      if (deferredHostViewSyncs[i][4] === actorIdx) deferredHostViewSyncs.splice(i, 1);
    }
    for (let i = deferredImgNotifies.length - 1; i >= 0; i--) {
      const entry = deferredImgNotifies[i];
      if (entry && typeof entry === 'object' && entry.actorIdx === actorIdx) {
        deferredImgNotifies.splice(i, 1);
      }
    }
    for (let i = pendingDomActivations.length - 1; i >= 0; i--) {
      const entry = pendingDomActivations[i];
      if (entry && typeof entry === 'object' && entry.actorIdx === actorIdx) {
        pendingDomActivations.splice(i, 1);
      }
    }
    clearPendingDeferredForActor(actorIdx);
    if (slot) {
      try { removeAllDomListeners(slot.nodes, slot.listeners); } catch {}
      for (const hv of slot.hostViews.values()) { try { hv.inst.dispose(); } catch {} }
      slot.hostViews.clear();
      slot.listeners.clear();
      slot.nodeListeners.clear();
      slot.nodeChildren.clear();
      slot.nodeParent.clear();
      slot.nodes.clear();
    }
    clearActorEffects(actorIdx);
    const ownedDeclaredSlots = [];
    for (const [sId, owner] of slotOwners.entries()) {
      if (owner === actorIdx) ownedDeclaredSlots.push(sId);
    }
    const handled = new Set();
    for (const sId of ownedDeclaredSlots) {
      let sEl = hostSurfaceSlots.get(sId) || layoutSlots.get(sId) || null;
      if (!sEl && rootEl && typeof rootEl.querySelectorAll === 'function') {
        for (const cand of rootEl.querySelectorAll(`[data-wodget-slot="${sId}"]`)) {
          if (hasSlotAncestorWithin(cand, rootEl)) continue;
          sEl = cand;
          break;
        }
      }
      if (sEl) {
        handled.add(sEl);
        try { sEl.replaceChildren(); } catch {}
        delete sEl._actorIdx;
        delete sEl._isActorRoot;
        delete sEl._slotId;
        if (!hostSurfaceSlots.has(sId)) layoutSlots.set(sId, sEl);
      }
    }
    const prevRoots = actorRoots.get(actorIdx);
    if (prevRoots) {
      for (const rEl of prevRoots) {
        if (handled.has(rEl)) continue;
        handled.add(rEl);
        try { rEl.replaceChildren(); } catch {}
        delete rEl._actorIdx;
        delete rEl._isActorRoot;
        delete rEl._slotId;
        if (rEl.parentNode === rootEl && !hostSurfaceElements.has(rEl)) {
          try { rootEl.removeChild(rEl); } catch {}
        }
      }
    }
    if (rootEl && rootEl.children) {
      const defaultSlotName = `a${actorIdx}`;
      for (const cand of Array.from(rootEl.children)) {
        if (handled.has(cand)) continue;
        if (cand.getAttribute && cand.getAttribute('data-wodget-slot') === defaultSlotName) {
          handled.add(cand);
          try { rootEl.removeChild(cand); } catch {}
        }
      }
    }
    actorRoots.delete(actorIdx);
    brokerResetActorDom(actorIdx);
  }

  const MAX_ACTOR_REPLAY_STEPS = 1024;

  function storeUpdateBatchKey(item) {
    if (!item || typeof item !== 'object') return null;
    if (typeof item.relay_batch === 'number' && Number.isInteger(item.relay_batch) && item.relay_batch > 0) {
      return `b:${item.relay_batch}`;
    }
    return null;
  }

  async function hydrateSsrPerActor() {
    hydrationGateActive = true;
    hydrationGateHold = true;
    if (confirmReplay) strictHydrationHold = true;
    if (actorSlots.length > 0) {
      if (!brokerEx || typeof brokerEx.broker_hydration_begin !== 'function' || brokerEx.broker_hydration_begin(actorSlots.length >>> 0) !== 1) {
        throw new HydrationMismatchError('HYDRATION_GATE_FAILED: broker_hydration_begin rejected');
      }
    }
    const consumed = confirmReplay ? [] : null;
    try {
      flushSwaps(!confirmReplay);
    } catch (swapErr) {
      if (confirmReplay || !(swapErr instanceof HydrationMismatchError)) {
        try { if (brokerEx && typeof brokerEx.broker_hydration_confirm === 'function') brokerEx.broker_hydration_confirm(0); } catch {}
        discardStrictHydrationHold();
        preHydrateJournal.clearRoot(rootEl);
        throw swapErr;
      }
      recordError('hydration_swap_rejected', String(swapErr && swapErr.message || swapErr));
      try { if (brokerEx && typeof brokerEx.broker_hydration_confirm === 'function') brokerEx.broker_hydration_confirm(0); } catch {}
      hydrationGateActive = false;
      hydrationGateHold = false;
      discardAllPendingListeners();
      for (let r = 0; r < actorSlots.length; r++) {
        brokerResetActorDom(r);
      }
      const savedFocus = preHydrateJournal.captureFocus(rootEl);
      const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
      clearReplayScripts(domPrefix);
      clearSwapTemplates(domPrefix);
      finalizeHydratedRoot();
      rootEl.replaceChildren();
      clearHostSurfaceElements(false);
      layoutSlots.clear();
      stats.hydrationFallback = true;
      mountCsrFallback(domPrefix, savedFocus);
      return;
    }
    const savedFocus = preHydrateJournal.captureFocus(rootEl);
    const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
    const replayBlocks = new Array(actorSlots.length);
    const parseErrors = new Array(actorSlots.length);
    const hydratedDeferredBatches = [];
    let anyHydrated = false;
    let hydratedCount = 0;
    const releasePendingEffects = (activeMap, otherList, timerMap = null) => {
      for (const ef of activeMap.values()) {
        if (ef && ef.id != null && ef.id >= 0) releaseShellEffect(ef.id);
      }
      activeMap.clear();
      if (timerMap) {
        for (const ef of timerMap.values()) {
          if (ef && ef.id != null && ef.id >= 0) releaseShellEffect(ef.id);
        }
        timerMap.clear();
      }
      for (const ef of otherList) {
        if (ef && ef.id != null && ef.id >= 0) releaseShellEffect(ef.id);
      }
      otherList.length = 0;
    };
    const releaseAllHydratedBatches = () => {
      for (const batch of hydratedDeferredBatches) {
        for (const ef of batch) {
          if (ef && ef.id != null && ef.id >= 0) releaseShellEffect(ef.id);
        }
      }
      hydratedDeferredBatches.length = 0;
    };
    try {
    const replayIndex = indexReplayScripts(domPrefix, true, actorSlots.length);
    for (let r = 0; r < actorSlots.length; r++) {
      try {
        replayBlocks[r] = collectActorReplayBlock(r, domPrefix, replayIndex.perActorScripts.get(r) || []);
        parseErrors[r] = null;
      } catch (err) {
        if (!(err instanceof HydrationMismatchError)) throw err;
        replayBlocks[r] = null;
        parseErrors[r] = err;
      }
    }
    if (confirmReplay) {
      for (let r = 0; r < actorSlots.length; r++) {
        if (parseErrors[r]) throw parseErrors[r];
      }
    }
    // Load and bind every actor WIR slice BEFORE any actor hydrates, mounts, or dispatches work.
    for (let r = 0; r < actorSlots.length; r++) {
      const slot = actorSlots[r];
      if (confirmReplay && (!slot || slot.faulted)) {
        throw new Error(`SSR hydration unavailable: actor ${r} unavailable`);
      }
      if (!slot || slot.faulted) continue;
      loadActorSlotProgram(slot);
    }
    for (let r = 0; r < actorSlots.length; r++) {
      const slot = actorSlots[r];
      if (confirmReplay && (!slot || slot.faulted)) {
        throw new Error(`SSR hydration unavailable: actor ${r} unavailable`);
      }
      if (!slot || slot.faulted) continue;
      slot.hydrating = true;
      const activeEffects = new Map();
      const deferredTimers = new Map();
      const otherDeferred = [];
      try {
        if (parseErrors[r]) throw parseErrors[r];
        const block = replayBlocks[r] || { entries: [], storeUpdates: [], storeRevisions: {} };
        setActorSlotDomPrefix(slot, domPrefix || resolveDomPrefix(null));
        const ingestActorEffects = (effects) => {
          for (const ef of effects) {
            if (ef.k === 1) {
              activeEffects.set(ef.localId, ef);
            } else if (ef.k === 2) {
              if (activeEffects.delete(ef.localId) || deferredTimers.delete(ef.localId)) {
                if (ef.id != null && ef.id >= 0 && !(typeof historyWatchers !== 'undefined' && historyWatchers.has(ef.id))) {
                  releaseShellEffect(ef.id);
                }
              } else {
                otherDeferred.push(ef);
              }
            } else if (ef.k === 3) {
              deferredTimers.set(ef.localId, ef);
            }
          }
        };
        if (typeof slot.ex.actor_hydrate_prepare === 'function') {
          const prepRes = callWasm(slot.ex, 'actor', 'actor_hydrate_prepare', null);
          if (prepRes.rc !== 0) {
            throw new HydrationMismatchError(`actor_hydrate_prepare rc=${prepRes.rc} for actor ${slot.name}`);
          }
          ingestActorEffects(decodeHydrateEffects(prepRes.out, r));
        }
        let replaySteps = 0;
        const chargeReplayStep = () => {
          if (++replaySteps > MAX_ACTOR_REPLAY_STEPS) {
            throw new HydrationMismatchError(`hydration replay exceeded step limit (${MAX_ACTOR_REPLAY_STEPS}) for actor ${slot.name}`);
          }
        };
        const deliverReplayStoreBatch = (batch) => {
          for (const su of batch) {
            if (typeof su.store !== 'string' || typeof su.field !== 'string' || typeof su.value_json !== 'string') {
              throw new HydrationMismatchError(`malformed hydration store_update entry on actor ${slot.name}`);
            }
            brokerAdmitReplayStoreUpdate(r, su);
          }
          if (batch.length > 1) {
            if (typeof slot.ex.actor_deliver_store_update_batch !== 'function') {
              throw new HydrationMismatchError(`actor_deliver_store_update_batch unavailable for hydration batch on actor ${slot.name}`);
            }
            const suRes = deliverStoreUpdateBatchToSlot(
              slot,
              batch.map((su) => ({ store: su.store, field: su.field, relaySeq: su.relay_seq, valueJson: su.value_json })),
            );
            if (!suRes || suRes.rc !== 0 || !suRes.out || suRes.out.length < 8) {
              throw new HydrationMismatchError(`hydration store_update batch failed on actor ${slot.name}`);
            }
            ingestActorEffects(decodeHydrateEffects(suRes.out, r));
          } else {
            const su = batch[0];
            const suRes = deliverStoreUpdateToSlot(slot, su.store, su.field, su.relay_seq, su.value_json);
            if (!suRes || suRes.rc !== 0 || !suRes.out || suRes.out.length < 8) {
              throw new HydrationMismatchError(`hydration store_update failed for ${su.store}.${su.field} on actor ${slot.name}`);
            }
            ingestActorEffects(decodeHydrateEffects(suRes.out, r));
          }
          if (consumed) {
            for (const su of batch) {
              consumed.push(Object.freeze({
                ...su, kind: 'store_update', actor: r
              }));
            }
          }
        };
        for (let si = 0; si < block.storeUpdates.length; ) {
          chargeReplayStep();
          const first = block.storeUpdates[si];
          const bKey = storeUpdateBatchKey(first);
          const batch = [first];
          si += 1;
          if (bKey !== null) {
            while (
              si < block.storeUpdates.length
              && storeUpdateBatchKey(block.storeUpdates[si]) === bKey
            ) {
              chargeReplayStep();
              batch.push(block.storeUpdates[si]);
              si += 1;
            }
          }
          deliverReplayStoreBatch(batch);
        }
        for (let ei = 0; ei < block.entries.length; ) {
          chargeReplayStep();
          const entry = block.entries[ei];
          if (entry.kind === 'store_update') {
            const bKey = storeUpdateBatchKey(entry);
            const batch = [entry];
            ei += 1;
            if (bKey !== null) {
              while (
                ei < block.entries.length
                && block.entries[ei].kind === 'store_update'
                && storeUpdateBatchKey(block.entries[ei]) === bKey
              ) {
                chargeReplayStep();
                batch.push(block.entries[ei]);
                ei += 1;
              }
            }
            deliverReplayStoreBatch(batch);
            continue;
          }
          ei += 1;
          const entryBody = String(entry.body ?? '');
          let ef = null;
          if (typeof entry.effect_id === 'number') {
            const cand = activeEffects.get(entry.effect_id);
            if (
              cand &&
              (entry.actor === undefined || entry.actor === r) &&
              cand.op === entry.op &&
              cand.body === entryBody
            ) {
              ef = cand;
            } else {
              brokerAdmitReplayEffect(r, { localId: entry.effect_id, op: entry.op, opKind: 0 }, entry);
              throw new HydrationMismatchError(
                `hydration replay effect_id ${entry.effect_id} mismatch for ${entry.op} on actor ${slot.name}`
              );
            }
          } else {
            for (const cand of activeEffects.values()) {
              if ((entry.actor === undefined || entry.actor === r) && cand.op === entry.op && cand.body === entryBody) {
                ef = cand;
                break;
              }
            }
            if (!ef) {
              brokerAdmitReplayEffect(r, { localId: Number.isInteger(entry.effect_id) ? entry.effect_id : 1, op: entry.op, opKind: 0 }, entry);
              throw new HydrationMismatchError(`hydration replay unmatched entry for ${entry.op} on actor ${slot.name}`);
            }
          }
          activeEffects.delete(ef.localId);
          brokerAdmitReplayEffect(r, ef, entry);
          const registeredHistory = typeof registerReplayHistoryWatcher === 'function'
            ? Boolean(registerReplayHistoryWatcher(ef, entry))
            : false;
          const res = deliverReplayEntryForActor(slot.ex, ef.localId, entry);
          if (!res || res.rc !== 0) {
            throw new HydrationMismatchError(`hydration replay delivery failed for ${ef.op} (rc=${res ? res.rc : 'invalid'})`);
          }
          if (ef.opKind !== 2 && !registeredHistory && !(typeof historyWatchers !== 'undefined' && historyWatchers.has(ef.id))) {
            releaseShellEffect(ef.id);
          }
          ingestActorEffects(decodeHydrateEffects(res.out, r));
          if (consumed) {
            // Use the effect selected by the actor, after successful delivery.
            consumed.push(Object.freeze({
              ...entry, effect_id: ef.localId, actor: r, op: ef.op, body: ef.body
            }));
          }
        }
        const hydrateRes = callWasm(slot.ex, 'actor', 'actor_hydrate', null);
        if (hydrateRes.rc !== 0) {
          throw new HydrationMismatchError(`actor_hydrate rc=${hydrateRes.rc} for actor ${slot.name}`);
        }
        adoptSubtreeBeforeHydrateFrame(r, hydrateRes.out);
        const hydrateEffects = applyFrameForActor(r, hydrateRes.out, null, true, true, true);
        if (brokerEx.broker_hydration_mark_actor_bound(r >>> 0) !== 1) {
          throw new HydrationMismatchError(`HYDRATION_GATE_FAILED: broker_hydration_mark_actor_bound rejected actor ${r}`);
        }
        slot.hydrating = false;
        slot.wirBytes = null;
        anyHydrated = true;
        hydratedCount += 1;
        hydratedDeferredBatches.push([...activeEffects.values(), ...deferredTimers.values(), ...otherDeferred]);
        hydratedDeferredBatches.push(hydrateEffects);
      } catch (err) {
        slot.hydrating = false;
        releasePendingEffects(activeEffects, otherDeferred);
        releasePendingEffects(deferredTimers, []);
        if (confirmReplay || !(err instanceof HydrationMismatchError)) {
          releaseAllHydratedBatches();
          clearActorEffects(r);
          throw err;
        }
        recordError('hydration_fallback', String(err && err.message || err));
        stats.hydrationFallback = true;
        resetActorDomSlots(r);
        await resetActorSlot(slot);
        loadActorSlotProgram(slot);
        slot.wirBytes = null;
        setActorSlotDomPrefix(slot, domPrefix || resolveDomPrefix(null));
        if (
          (preHydrateJournal.hasEdits(rootEl) || Boolean(savedFocus && savedFocus.cid))
          && typeof slot.ex.actor_set_ssr_context === 'function'
        ) {
          const ctxRc = callWasm(slot.ex, 'actor', 'actor_set_ssr_context', new Uint8Array(20)).rc;
          if (ctxRc < 0) {
            throw new Error(`actor_set_ssr_context rc=${ctxRc} during isolated fallback for actor ${slot.name}`);
          }
        }
        const mountRes = callWasm(slot.ex, 'actor', 'actor_mount', null);
        if (mountRes.rc !== 0) {
          throw new Error(`actor_mount rc=${mountRes.rc} during isolated fallback for actor ${slot.name}`);
        }
        const fbActive = new Map();
        const fbOther = [];
        const ingestFallbackEffects = (effects) => {
          for (const ef of effects) {
            if (ef.k === 1) {
              fbActive.set(ef.localId, ef);
            } else if (ef.k === 2) {
              if (fbActive.delete(ef.localId)) {
                if (ef.id != null && ef.id >= 0 && !(typeof historyWatchers !== 'undefined' && historyWatchers.has(ef.id))) {
                  releaseShellEffect(ef.id);
                }
              } else {
                fbOther.push(ef);
              }
            } else if (ef.k === 3) {
              fbOther.push(ef);
            }
          }
        };
        ingestFallbackEffects(applyFrameForActor(r, mountRes.out, null, true, true));
        const orderedSnaps = [...liveStoreSnapshots.values()].sort((a, b) => a.relaySeq - b.relaySeq);
        const approvedSnaps = [];
        let seedSeq = 0;
        for (const snap of orderedSnaps) {
          if (!isStoreApprovedForActor(r, snap.store)) continue;
          seedSeq += 1;
          approvedSnaps.push({ store: snap.store, field: snap.field, relaySeq: seedSeq, valueJson: snap.valueJson });
        }
        let snapSyncErr = null;
        if (approvedSnaps.length > 0) {
          try {
            if (approvedSnaps.length > 1 && typeof slot.ex.actor_deliver_store_update_batch === 'function') {
              const snapRes = deliverStoreUpdateBatchToSlot(slot, approvedSnaps);
              if (!snapRes || snapRes.rc !== 0 || !snapRes.out || snapRes.out.length < 8) {
                snapSyncErr = `hydration snapshot batch sync failed for actor ${slot.name} (rc=${snapRes ? snapRes.rc : 'null'}, len=${snapRes && snapRes.out ? snapRes.out.length : 0})`;
              } else {
                ingestFallbackEffects(applyFrameForActor(r, snapRes.out, null, true, true));
              }
            } else {
              for (const snap of approvedSnaps) {
                const snapRes = deliverStoreUpdateToSlot(slot, snap.store, snap.field, snap.relaySeq, snap.valueJson);
                if (!snapRes || snapRes.rc !== 0 || !snapRes.out || snapRes.out.length < 8) {
                  snapSyncErr = `hydration snapshot sync failed for ${snap.store}.${snap.field} on actor ${slot.name} (rc=${snapRes ? snapRes.rc : 'null'}, len=${snapRes && snapRes.out ? snapRes.out.length : 0})`;
                  break;
                }
                ingestFallbackEffects(applyFrameForActor(r, snapRes.out, null, true, true));
              }
            }
          } catch (syncEx) {
            snapSyncErr = `hydration snapshot sync error for actor ${slot.name}: ${String(syncEx && syncEx.message || syncEx)}`;
          }
        }
        if (snapSyncErr !== null) {
          releasePendingEffects(fbActive, fbOther);
          resetActorDomSlots(r);
          isolateActorFault(r, 'hydration_snapshot_sync', snapSyncErr);
          try { brokerEx.broker_hydration_mark_actor_bound(r >>> 0); } catch {}
          continue;
        }
        slot.storeRelaySeqOffset = seedSeq;
        if (brokerEx.broker_hydration_mark_actor_bound(r >>> 0) !== 1) {
          throw new HydrationMismatchError(`HYDRATION_GATE_FAILED: broker_hydration_mark_actor_bound rejected fallback actor ${r}`);
        }
        if (!slot.faulted) {
          hydratedDeferredBatches.push([...fbActive.values(), ...fbOther]);
        } else {
          releasePendingEffects(fbActive, fbOther);
        }
      }
    }
    } catch (outerErr) {
      try { if (brokerEx && typeof brokerEx.broker_hydration_confirm === 'function') brokerEx.broker_hydration_confirm(0); } catch {}
      if (confirmReplay) {
        discardStrictHydrationHold();
        releaseAllHydratedBatches();
        preHydrateJournal.clearRoot(rootEl);
      } else {
        hydrationGateHold = false;
      }
      throw outerErr;
    } finally {
      for (const slot of actorSlots) {
        slot.wirBytes = null;
      }
      wirBytes = null;
    }
    let strictSavedFocus = savedFocus;
    if (confirmReplay) {
      if (!anyHydrated || actorSlots.length === 0 || hydratedCount !== actorSlots.length) {
        try { brokerEx.broker_hydration_confirm(0); } catch {}
        discardStrictHydrationHold();
        releaseAllHydratedBatches();
        preHydrateJournal.clearRoot(rootEl);
        throw new Error('SSR hydration unavailable');
      }
      // Fail closed before confirmation if pre-mount edits + deferred DOM
      // activations already exceed bounds, while keeping preHydrateJournal
      // actively capturing form edits across confirmReplay and async
      // capability preloading until immediately before flushPendingListeners().
      try {
        assertStrictQueueWithinBounds();
      } catch (boundErr) {
        try { brokerEx.broker_hydration_confirm(0); } catch {}
        discardStrictHydrationHold();
        releaseAllHydratedBatches();
        preHydrateJournal.clearRoot(rootEl);
        throw boundErr;
      }
      // `receipt.pending` counts all actor effects across every hydrated actor
      // awaiting dispatch upon confirmation (`deferredEffects + hydrateEffects`).
      let pending = 0;
      for (const batch of hydratedDeferredBatches) pending += batch.length;
      const receipt = Object.freeze({
        version: 1, prefix: domPrefix, consumed: Object.freeze(consumed), pending
      });
      let approved = false;
      try {
        approved = confirmReplay(receipt) === true;
      } catch (confirmErr) {
        try { brokerEx.broker_hydration_confirm(0); } catch {}
        discardStrictHydrationHold();
        releaseAllHydratedBatches();
        preHydrateJournal.clearRoot(rootEl);
        throw confirmErr;
      }
      if (!approved) {
        try { brokerEx.broker_hydration_confirm(0); } catch {}
        discardStrictHydrationHold();
        releaseAllHydratedBatches();
        preHydrateJournal.clearRoot(rootEl);
        throw new Error('SSR replay not confirmed');
      }
      try {
        assertStrictQueueWithinBounds();
        if (typeof preloadWasmCapabilities === 'function') {
          await preloadWasmCapabilities();
        }
        if (stats.disposed) return;
        strictSavedFocus = preHydrateJournal.captureFocus(rootEl) || savedFocus;
        ingestPreHydrateJournalIntoStrictQueue();
        assertStrictQueueWithinBounds();
      } catch (postConfirmErr) {
        try { brokerEx.broker_hydration_confirm(0); } catch {}
        discardStrictHydrationHold();
        releaseAllHydratedBatches();
        preHydrateJournal.clearRoot(rootEl);
        throw postConfirmErr;
      }
      if (brokerEx.broker_hydration_confirm(1) !== 1 || !brokerHydrationIsLive()) {
        discardStrictHydrationHold();
        releaseAllHydratedBatches();
        preHydrateJournal.clearRoot(rootEl);
        throw new Error('HYDRATION_GATE_FAILED: broker_hydration_confirm(1) rejected');
      }
      strictHydrateCommentSwaps.length = 0;
      strictSwapRollbacks.length = 0;
      finalizeHydratedRoot();
      strictHydrationHold = false;
      hydrationGateHold = false;
      if (rootEl) {
        try { delete rootEl._wodgetStrictBound; } catch {}
      }
    } else {
      if (actorSlots.length > 0 && (brokerEx.broker_hydration_confirm(1) !== 1 || !brokerHydrationIsLive())) {
        discardStrictHydrationHold();
        releaseAllHydratedBatches();
        throw new Error('HYDRATION_GATE_FAILED: broker_hydration_confirm(1) rejected');
      }
      hydrationGateHold = false;
    }
    if (anyHydrated) {
      stats.hydrated = true;
    }
    flushPendingDeferredDomOps();
    flushPendingListeners();
    flushDeferredHostViews();
    flushDeferredImgNotifies();
    flushPendingDomActivations();
    for (const batch of hydratedDeferredBatches) {
      dispatchEffects(batch, null);
    }
    if (confirmReplay) {
      flushPendingStrictEvents(strictSavedFocus);
    } else {
      preHydrateJournal.replayEdits(rootEl, getAllListeners(), savedFocus);
      flushPendingStrictEvents();
    }
  }

  async function hydrateSsr() {
    if (isPerActor) {
      await hydrateSsrPerActor();
      return;
    }
    hydrationGateActive = true;
    hydrationGateHold = true;
    if (confirmReplay) strictHydrationHold = true;
    const sharedActorCount = Math.max(1, Number(config.actor_count) || 1);
    if (!brokerEx || typeof brokerEx.broker_hydration_begin !== 'function' || brokerEx.broker_hydration_begin(sharedActorCount >>> 0) !== 1) {
      throw new HydrationMismatchError('HYDRATION_GATE_FAILED: broker_hydration_begin rejected');
    }
    try {
      flushSwaps(!confirmReplay);
    } catch (swapErr) {
      if (confirmReplay || !(swapErr instanceof HydrationMismatchError)) {
        try { if (brokerEx && typeof brokerEx.broker_hydration_confirm === 'function') brokerEx.broker_hydration_confirm(0); } catch {}
        discardStrictHydrationHold();
        if (confirmReplay) preHydrateJournal.clearRoot(rootEl);
        throw swapErr;
      }
      recordError('hydration_swap_rejected', String(swapErr && swapErr.message || swapErr));
      try { brokerEx.broker_hydration_confirm(0); } catch {}
      hydrationGateActive = false;
      hydrationGateHold = false;
      brokerResetActorDom(SHARED_MULTI_ACTOR_SENTINEL);
      const savedFocus = preHydrateJournal.captureFocus(rootEl);
      const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
      rootEl.replaceChildren();
      clearHostSurfaceElements(false);
      layoutSlots.clear();
      await resetActorInstance();
      stats.hydrationFallback = true;
      mountCsrFallback(domPrefix, savedFocus);
      return;
    }
"#;

pub(super) const MOUNT_HYDRATE_SSR_BODY: &str = r#"    const consumed = confirmReplay ? [] : null;
    const savedFocus = preHydrateJournal.captureFocus(rootEl);
    const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
    const prevPatchTotal = stats.patchTotal;
    try {
      const sharedReplayIdx = indexReplayScripts(domPrefix, false, 0);
      const replayEntries = collectReplayEntries(domPrefix, sharedReplayIdx.sharedScripts);
      loadActorProgramIfNeeded();
      setActorDomPrefix(domPrefix || null);
      const activeEffects = new Map();
      const deferredTimers = new Map();
      const otherDeferred = [];
      const ingestEffects = (effects) => {
        for (const ef of effects) {
          if (ef.k === 1) {
            activeEffects.set(ef.id, ef);
          } else if (ef.k === 2) {
            if (!activeEffects.delete(ef.id) && !deferredTimers.delete(ef.id)) {
              otherDeferred.push(ef);
            }
          } else if (ef.k === 3) {
            deferredTimers.set(ef.id, ef);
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
            brokerAdmitReplayEffect(Number.isInteger(entry.actor) ? entry.actor : 0, { localId: entry.effect_id, op: entry.op, opKind: 0 }, entry);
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
            brokerAdmitReplayEffect(Number.isInteger(entry.actor) ? entry.actor : 0, { localId: Number.isInteger(entry.effect_id) ? entry.effect_id : 1, op: entry.op, opKind: 0 }, entry);
            throw new HydrationMismatchError(`hydration replay unmatched entry for ${entry.op}`);
          }
        }
        activeEffects.delete(ef.id);
        brokerAdmitReplayEffect(ef.actor, ef, entry);
"#;

pub(super) const MOUNT_HYDRATE_REPLAY_HISTORY_HOOK: &str = r#"        const replayHostOp = config.host_ops && Object.prototype.hasOwnProperty.call(config.host_ops, ef.op)
          ? config.host_ops[ef.op]
          : null;
        const replayHostOpAllowed = brokerAdmitHostOp(ef.actor, ef.op);
        if (entry.kind === 'ok' && replayHostOp && replayHostOp.adapter === 'history_watch' && replayHostOpAllowed) {
          historyWatchers.set(ef.id, { op: ef.op, cfg: replayHostOp.configuration || {} });
        }
"#;

#[cfg(test)]
#[path = "receipt_tests.rs"]
mod receipt_tests;

pub(super) const MOUNT_HYDRATE_MID: &str = r#"        const res = deliverReplayEntry(ef.id, entry);
        if (!res || res.rc !== 0) {
          throw new HydrationMismatchError(`hydration replay delivery failed for ${ef.op} (rc=${res ? res.rc : 'invalid'})`);
        }
        ingestEffects(decodeHydrateEffects(res.out));
        if (consumed) {
          // Use the effect selected by the actor, after successful delivery.
          consumed.push(Object.freeze({
            ...entry, effect_id: ef.id, actor: ef.actor, op: ef.op, body: ef.body
          }));
        }
      }
      const deferredEffects = [...activeEffects.values(), ...deferredTimers.values(), ...otherDeferred];
      const hydrateRes = callWasm(actorEx, 'actor', 'actor_hydrate', null);
      if (hydrateRes.rc !== 0) {
        throw new HydrationMismatchError(`actor_hydrate rc=${hydrateRes.rc}`);
      }
      adoptSubtreeBeforeHydrateFrame(null, hydrateRes.out);
      const hydrateEffects = applyFrame(hydrateRes.out, null, true, null, true);
      for (let a = 0; a < sharedActorCount; a++) {
        if (brokerEx.broker_hydration_mark_actor_bound(a >>> 0) !== 1) {
          throw new HydrationMismatchError(`HYDRATION_GATE_FAILED: broker_hydration_mark_actor_bound rejected actor ${a}`);
        }
      }
      wirBytes = null;
      let strictSavedFocus = savedFocus;
      if (confirmReplay) {
        // Check pre-hydration queue bounds before confirmation without blinding
        // preHydrateJournal, so form edits typed during confirmReplay and
        // preloadWasmCapabilities() continue to be captured until immediately
        // before flushPendingListeners().
        assertStrictQueueWithinBounds();
        // `receipt.pending` counts actor effects deferred from prepare/replay
        // plus effects emitted by `actor_hydrate` awaiting dispatch upon
        // confirmation (`deferredEffects.length + hydrateEffects.length`).
        const pending = deferredEffects.length + hydrateEffects.length;
        const receipt = Object.freeze({
          version: 1, prefix: domPrefix, consumed: Object.freeze(consumed), pending
        });
        if (confirmReplay(receipt) !== true) throw new Error('SSR replay not confirmed');
        assertStrictQueueWithinBounds();
        if (typeof preloadWasmCapabilities === 'function') {
          await preloadWasmCapabilities();
        }
        if (stats.disposed) return;
        strictSavedFocus = preHydrateJournal.captureFocus(rootEl) || savedFocus;
        ingestPreHydrateJournalIntoStrictQueue();
        assertStrictQueueWithinBounds();
        if (brokerEx.broker_hydration_confirm(1) !== 1 || !brokerHydrationIsLive()) {
          throw new Error('HYDRATION_GATE_FAILED: broker_hydration_confirm(1) rejected');
        }
        strictHydrateCommentSwaps.length = 0;
        strictSwapRollbacks.length = 0;
        finalizeHydratedRoot();
        strictHydrationHold = false;
        hydrationGateHold = false;
        if (rootEl) {
          try { delete rootEl._wodgetStrictBound; } catch {}
        }
      } else {
        if (brokerEx.broker_hydration_confirm(1) !== 1 || !brokerHydrationIsLive()) {
          throw new Error('HYDRATION_GATE_FAILED: broker_hydration_confirm(1) rejected');
        }
        hydrationGateHold = false;
      }
      stats.hydrated = true;
      flushPendingDeferredDomOps();
      flushPendingListeners();
      flushDeferredHostViews();
      flushDeferredImgNotifies();
      flushPendingDomActivations();
      dispatchEffects(deferredEffects, null);
      dispatchEffects(hydrateEffects, null);
      if (confirmReplay) {
        flushPendingStrictEvents(strictSavedFocus);
      } else {
        preHydrateJournal.replayEdits(rootEl, listeners, savedFocus);
        flushPendingStrictEvents();
      }
    } catch (err) {
      try { if (brokerEx && typeof brokerEx.broker_hydration_confirm === 'function') brokerEx.broker_hydration_confirm(0); } catch {}
      if (confirmReplay || !(err instanceof HydrationMismatchError)) {
        discardStrictHydrationHold();
        if (confirmReplay) preHydrateJournal.clearRoot(rootEl);
        wirBytes = null;
        throw err;
      }
      hydrationGateActive = false;
      hydrationGateHold = false;
      discardAllPendingListeners();
      deferredHostViewSyncs.length = 0;
      deferredImgNotifies.length = 0;
      pendingDomActivations.length = 0;
      clearAllPendingDeferredState();
      brokerResetActorDom(SHARED_MULTI_ACTOR_SENTINEL);
      stats.patchTotal = prevPatchTotal;
      recordError('hydration_fallback', String(err && err.message || err));
      for (const hv of hostViews.values()) { try { hv.inst.dispose(); } catch {} }
      hostViews.clear();
      try { removeAllDomListeners(nodes, listeners); } catch {}
      nodes.clear();
      nodeChildren.clear();
      nodeParent.clear();
      actorRoots.clear();
      listeners.clear();
      nodeListeners.clear();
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
"#;

pub(super) const MOUNT_HYDRATE_FALLBACK_MOUNT_PER_ACTOR: &str = r#"      if (isPerActor) {
        for (const slot of actorSlots) {
          if (typeof slot.ex.actor_set_ssr_context === 'function') {
            const ctxRc = callWasm(slot.ex, 'actor', 'actor_set_ssr_context', new Uint8Array(20)).rc;
            if (ctxRc < 0) throw new Error(`actor_set_ssr_context rc=${ctxRc}`);
          }
        }
      } else if (typeof actorEx.actor_set_ssr_context === 'function') {
        const ctxRc = callWasm(actorEx, 'actor', 'actor_set_ssr_context', new Uint8Array(20)).rc;
        if (ctxRc < 0) throw new Error(`actor_set_ssr_context rc=${ctxRc}`);
      }
    }
    if (isPerActor) {
      for (const slot of actorSlots) {
        const mountRes = callWasm(slot.ex, 'actor', 'actor_mount', null);
        if (mountRes.rc !== 0) {
          endFallbackRecovery();
          throw new Error(`actor_mount rc=${mountRes.rc} for actor ${slot.name}`);
        }
        applyFrameForActor(slot.idx, mountRes.out, null, false, false);
        slot.wirBytes = null;
      }
      wirBytes = null;
    } else {
      const mountRes = callWasm(actorEx, 'actor', 'actor_mount', null);
      if (mountRes.rc !== 0) {
        endFallbackRecovery();
        throw new Error(`actor_mount rc=${mountRes.rc}`);
      }
      applyFrame(mountRes.out);
      wirBytes = null;
    }
"#;

pub(super) const MOUNT_HYDRATE_FALLBACK_MOUNT_LEGACY: &str = r#"      if (typeof actorEx.actor_set_ssr_context === 'function') {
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
    wirBytes = null;
"#;

pub(super) const MOUNT_HYDRATE_TAIL: &str = r#"    if (!hasPendingCidRestore) {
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
      if (stats.disposed || mountAborted) return false;
      valid = verdict === true;
    } catch (err) {
      valid = false;
      reason = String(err && err.message || err);
    }
    if (valid) return true;
    stats.staleContext = true;
    recordError('stale_context', reason);
    if (confirmReplay) throw new Error('SSR context rejected');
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

  if (confirmReplay && !(rootEl.dataset && rootEl.dataset.wodgetSsr === 'true')) {
    throw new Error('SSR document required');
  }
  if (rootEl.dataset.wodgetSsr === 'true') {
    const ssrDomPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
    const contextOk = await runPreHydrationContextCheck(ssrDomPrefix);
    if (contextOk) {
      if (declaredIsolation === 'not_applicable') {
        if (confirmReplay) throw new Error('SSR hydration unavailable');
        mountCsrFresh();
      } else if ((capFlags & 4) !== 0 && typeof actorEx.actor_hydrate === 'function') {
        registerBrokerSwapAdmitter();
        await hydrateSsr();
      } else {
        if (confirmReplay) throw new Error('SSR hydration unavailable');
        registerBrokerSwapAdmitter();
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
