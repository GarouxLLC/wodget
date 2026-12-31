
  function validateIsolation() {
    if (
      declaredIsolation !== undefined
      && declaredIsolation !== null
      && declaredIsolation !== 'per_actor'
      && declaredIsolation !== 'shared'
      && declaredIsolation !== 'not_applicable'
    ) {
      rejectIsolation(`invalid manifest.actor_isolation "${String(declaredIsolation)}"`);
    }
    if (declaredIsolation === 'shared' || declaredIsolation === 'not_applicable') {
      rejectIsolation(`default per-actor dom-shell rejects "${declaredIsolation}" isolation; compile with --no-per-actor-isolation for shared/legacy bundles`);
    }
    if (explicitPerActor) {
      const declaredActorCount = Number(config.actor_count);
      if (!Number.isInteger(declaredActorCount) || declaredActorCount <= 0) {
        rejectIsolation('per_actor mode requires positive integer manifest.actor_count');
      }
      if (!Array.isArray(runtimeRefs.actor_modules) || runtimeRefs.actor_modules.length === 0) {
        rejectIsolation('per_actor mode requires non-empty manifest.runtime.actor_modules');
      }
      if (runtimeRefs.actor_modules.length !== declaredActorCount) {
        rejectIsolation(`actor_modules length (${runtimeRefs.actor_modules.length}) must match manifest.actor_count (${declaredActorCount})`);
      }
      if (runtimeRefs.wir !== undefined && runtimeRefs.wir !== null) {
        rejectIsolation('per_actor mode forbids aggregate manifest.runtime.wir');
      }
      if (!config.relays || typeof config.relays !== 'object' || Array.isArray(config.relays)) {
        rejectIsolation('per_actor mode requires manifest.relays');
      }
      if (hostEnv.wir !== undefined && hostEnv.wir !== null) {
        rejectIsolation('hostEnv.wir cannot replace per-actor WIR slices in per_actor mode; use hostEnv.actorWir');
      }
    } else if (!Array.isArray(runtimeRefs.actor_modules) || runtimeRefs.actor_modules.length === 0) {
      rejectIsolation('default per-actor dom-shell requires non-empty manifest.runtime.actor_modules');
    }

  }

