
  function loadActorSlotProgram(slot) {
    if ((slot.capFlags & CAP_NEEDS_WIR) !== 0) {
      if (!slot.wirBytes) throw new Error('actor runtime requires app.wir (CAP_NEEDS_WIR) but wir was omitted');
      if (slot.usesSharedWir) {
        if (typeof slot.ex.actor_load_program_for_actor !== 'function') {
          shellFailure('MULTI_ACTOR_WASM_UNSUPPORTED', 'actor_load_program_for_actor export unavailable');
        }
        if (callWasmWithArg(slot.ex, 'actor', 'actor_load_program_for_actor', slot.wirBytes, slot.idx).rc < 0) {
          throw new Error('actor_load_program_for_actor failed');
        }
      } else {
        if (callWasm(slot.ex, 'actor', 'actor_load_program', slot.wirBytes).rc < 0) {
          throw new Error('actor_load_program failed');
        }
        if (typeof slot.ex.actor_bind_isolated_actor === 'function') {
          const nameBytes = enc.encode(String(slot.name ?? ''));
          const p = slot.ex.actor_input_ptr(nameBytes.length) >>> 0;
          if (nameBytes.length > 0 && p === 0) {
            const err = new Error(`CAP_INPUT_BUDGET_EXCEEDED: actor_input_ptr(${nameBytes.length}) failed`);
            err.code = 'budget';
            throw err;
          }
          if (nameBytes.length > 0) {
            new Uint8Array(slot.ex.memory.buffer, p, nameBytes.length).set(nameBytes);
          }
          const bindRc = slot.ex.actor_bind_isolated_actor(slot.idx >>> 0, nameBytes.length >>> 0);
          if (bindRc !== 0) {
            shellFailure('ACTOR_SLICE_BINDING_MISMATCH', `actor_bind_isolated_actor failed for actor ${slot.idx} (${slot.name}) with rc=${bindRc}`);
          }
        } else if (explicitPerActor) {
          incompatibleRuntime(`actor_bind_isolated_actor export required in per_actor isolation for actor ${slot.name}`);
        } else if (typeof slot.ex.actor_set_isolated_actor === 'function') {
          if (slot.ex.actor_set_isolated_actor(slot.idx >>> 0) < 0) {
            throw new Error('actor_set_isolated_actor failed');
          }
        } else if (actorSlots.length > 1) {
          shellFailure('MULTI_ACTOR_WASM_UNSUPPORTED', 'actor_set_isolated_actor export unavailable');
        }
      }
    }
  }

