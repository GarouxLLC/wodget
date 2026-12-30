
  function loadActorSlotProgram(slot) {
    if (!(slot.capFlags & CAP_NEEDS_WIR)) return;
    if (!slot.wirBytes) throw Error('missing actor slice');
    if (callWasm(slot.ex, 'actor', 'actor_load_program', slot.wirBytes).rc < 0)
      throw Error('actor_load_program failed');
    const name = enc.encode(slot.name);
    const p = slot.ex.actor_input_ptr(name.length) >>> 0;
    if (!p) throw Object.assign(Error('CAP_INPUT_BUDGET_EXCEEDED: actor name'), {code:'budget'});
    new Uint8Array(slot.ex.memory.buffer, p, name.length).set(name);
    const rc = slot.ex.actor_bind_isolated_actor(slot.idx, name.length);
    if (rc !== 0)
      shellFailure('ACTOR_SLICE_BINDING_MISMATCH', 'actor_bind_isolated_actor failed for actor ' + slot.idx + ' with rc=' + rc);
  }
