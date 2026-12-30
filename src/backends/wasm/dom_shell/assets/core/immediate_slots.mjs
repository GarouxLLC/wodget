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

