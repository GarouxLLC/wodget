    for (let i = 0; i < eCount; i++) {
      const ek = r.u8v();
      if (ek === 1) {
        const rawId = r.u32(), rawActor = r.u32(), opKind = r.u8v(), op = r.str(), body = r.str();
        effects.push({ k: 1, id: rawId, localId: rawId, actor: rawActor, opKind, op, body });
      } else if (ek === 2) {
        const rawId = r.u32();
        effects.push({ k: 2, id: rawId, localId: rawId, actor: expectedActorIdx });
      } else if (ek === 3) {
        const rawId = r.u32(), ms = r.u32();
        effects.push({ k: 3, id: rawId, localId: rawId, actor: expectedActorIdx, ms });
      }
    }
