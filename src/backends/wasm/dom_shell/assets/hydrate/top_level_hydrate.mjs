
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
  validateBrokerInstanceExports(earlyEx, config);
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
