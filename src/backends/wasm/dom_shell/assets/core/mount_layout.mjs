  function setActorSlotDomPrefix(slot, domPrefix) {
    const prefixBytes = enc.encode(domPrefix);
    if (typeof slot.ex.actor_set_dom_prefix === 'function') {
      if (callWasm(slot.ex, 'actor', 'actor_set_dom_prefix', prefixBytes).rc < 0) {
        throw new Error('actor_set_dom_prefix failed');
      }
    }
  }

  function setActorDomPrefix(preferredPrefix) {
    const domPrefix = resolveDomPrefix(preferredPrefix);
    for (const slot of actorSlots) setActorSlotDomPrefix(slot, domPrefix);
    return domPrefix;
  }

  function mountLayoutSkeletonIfNeeded() {
    if (!hostSurfaceSlots.size && Array.isArray(config.layout_tree) && config.layout_tree.length > 0) {
      rootEl.replaceChildren(buildLayoutSkeleton(config.layout_tree));
    }
  }

  function mountCsrFresh() {
    mountLayoutSkeletonIfNeeded();
    loadActorProgramIfNeeded();
    setActorDomPrefix(null);
    for (const slot of actorSlots) {
      const mountRes = callWasm(slot.ex, 'actor', 'actor_mount', null);
      if (mountRes.rc !== 0) throw new Error(`actor_mount rc=${mountRes.rc} for actor ${slot.name}`);
      applyFrameForActor(slot.idx, mountRes.out, null, false, false);
      slot.wirBytes = null;
    }
    wirBytes = null;
  }

  initDeclaredSurfaces();
