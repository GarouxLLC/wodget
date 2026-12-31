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

