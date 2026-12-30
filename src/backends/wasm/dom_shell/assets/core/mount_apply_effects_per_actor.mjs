    for (let i = 0; i < eCount; i++) {
      const ek = r.u8v();
      if (ek === 1) {
        const rawId = r.u32(), rawActor = r.u32(), opKind = r.u8v(), op = r.str(), body = r.str();
        const ownerActor = expectedActorIdx !== null ? expectedActorIdx : rawActor;
        const id = allocShellEffectId(ownerActor, rawId, opKind === 2);
        effects.push({ k: 1, id, localId: rawId, actor: ownerActor, opKind, op, body });
      } else if (ek === 2) {
        const rawId = r.u32();
        const id = expectedActorIdx !== null ? lookupShellEffectForCancel(expectedActorIdx, rawId) : rawId;
        effects.push({ k: 2, id, localId: rawId, actor: expectedActorIdx });
      } else if (ek === 3) {
        const rawId = r.u32(), ms = r.u32();
        const id = expectedActorIdx !== null ? allocShellEffectId(expectedActorIdx, rawId, false) : rawId;
        effects.push({ k: 3, id, localId: rawId, actor: expectedActorIdx, ms });
      } else if (ek === 4) {
        const rawActor = r.u32(), capability = r.str(), store = r.str(), field = r.str(), valueJson = r.str();
        const ownerActor = expectedActorIdx !== null ? expectedActorIdx : rawActor;
        if (suppressOutboundRelaysDepth === 0) {
          effects.push({ k: 4, actor: ownerActor, txId: 0, capability, store, field, valueJson });
        }
      } else if (ek === 5) {
        const rawActor = r.u32(), op = r.str(), hasWhen = r.u8v(), whenTag = hasWhen ? r.str() : null;
        const ownerActor = expectedActorIdx !== null ? expectedActorIdx : rawActor;
        if (suppressOutboundRelaysDepth === 0) {
          effects.push({ k: 5, actor: ownerActor, op, hasWhen: Boolean(hasWhen), whenTag, isLate: false });
        }
      } else if (ek === 6) {
        const rawActor = r.u32(), txId = r.u32(), capability = r.str(), store = r.str(), field = r.str(), valueJson = r.str();
        const ownerActor = expectedActorIdx !== null ? expectedActorIdx : rawActor;
        if (suppressOutboundRelaysDepth === 0) {
          effects.push({ k: 4, actor: ownerActor, txId, capability, store, field, valueJson });
        }
      }
    }
