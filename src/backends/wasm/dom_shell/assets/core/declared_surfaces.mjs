  function initDeclaredSurfaces() {
    slotOwners.clear();
    hostSurfaceSlots.clear();
    hostSurfaceElements.clear();
    if (config.surfaces !== undefined && config.surfaces !== null && !Array.isArray(config.surfaces)) {
      invalidSurface('manifest.surfaces must be an array');
    }
    const declaredSurfaces = Array.isArray(config.surfaces) ? config.surfaces : [];
    if (declaredSurfaces.length > MAX_TOTAL_SURFACES) {
      invalidSurface(`manifest.surfaces exceeds maximum total surface count (${MAX_TOTAL_SURFACES})`);
    }
    const declaredActorCount = Number.isInteger(Number(config.actor_count)) && Number(config.actor_count) > 0
      ? Number(config.actor_count)
      : null;
    const actorSurfaceCounts = new Map();
    for (const s of declaredSurfaces) {
      if (!s || typeof s !== 'object' || Array.isArray(s)) {
        invalidSurface('manifest.surfaces entry must be an object');
      }
      if (typeof s.slot_id !== 'string' || !SLOT_ID_RE.test(s.slot_id)) {
        invalidSurface(`invalid declared surface slot_id "${String(s.slot_id ?? '')}"`);
      }
      if (!Number.isInteger(s.actor_idx) || s.actor_idx < 0 || (declaredActorCount !== null && s.actor_idx >= declaredActorCount)) {
        invalidSurface(`invalid actor_idx for declared surface "${s.slot_id}"`);
      }
      if (Array.isArray(config.actor_names) && s.actor_name !== undefined && !actorNameMatchesManifest(s.actor_idx, s.actor_name)) {
        invalidSurface(`actor_name mismatch for declared surface "${s.slot_id}"`);
      }
      if (slotOwners.has(s.slot_id)) {
        conflictingSurface(`duplicate declared surface slot "${s.slot_id}"`);
      }
      const nextActorCount = (actorSurfaceCounts.get(s.actor_idx) || 0) + 1;
      if (nextActorCount > MAX_SURFACES_PER_ACTOR) {
        invalidSurface(`actor_idx ${s.actor_idx} exceeds maximum surface count (${MAX_SURFACES_PER_ACTOR})`);
      }
      actorSurfaceCounts.set(s.actor_idx, nextActorCount);
      slotOwners.set(s.slot_id, s.actor_idx);
    }
    if (hostEnv.surfaces === undefined || hostEnv.surfaces === null) {
      registerBrokerDomSlots(declaredSurfaces, declaredActorCount);
      return;
    }
