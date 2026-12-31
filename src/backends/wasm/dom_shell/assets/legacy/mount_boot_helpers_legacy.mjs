
  function loadActorProgramIfNeeded() {
    if ((capFlags & 1) !== 0) {
      if (!wirBytes) throw new Error('actor runtime requires app.wir (CAP_NEEDS_WIR) but wir was omitted');
      if (callWasm(actorEx, 'actor', 'actor_load_program', wirBytes).rc < 0) {
        throw new Error('actor_load_program failed');
      }
    }
  }

  function resolveDomPrefix(preferredPrefix) {
    return (typeof preferredPrefix === 'string' && /^[A-Za-z_][A-Za-z0-9_-]{0,63}$/.test(preferredPrefix))
      ? preferredPrefix
      : (typeof hostEnv.domPrefix === 'string' && /^[A-Za-z_][A-Za-z0-9_-]{0,63}$/.test(hostEnv.domPrefix))
        ? hostEnv.domPrefix
        : (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
          ? `wm-${crypto.randomUUID()}`
          : `wm-${(globalThis.__WODGET_WASM_MOUNT_SEQ__ = (Number(globalThis.__WODGET_WASM_MOUNT_SEQ__) || 0) + 1)}`);
  }

  function setActorDomPrefix(preferredPrefix) {
    const domPrefix = resolveDomPrefix(preferredPrefix);
    const prefixBytes = enc.encode(domPrefix);
    if (typeof actorEx.actor_set_dom_prefix === 'function') {
      if (callWasm(actorEx, 'actor', 'actor_set_dom_prefix', prefixBytes).rc < 0) {
        throw new Error('actor_set_dom_prefix failed');
      }
    }
    return domPrefix;
  }

  function mountLayoutSkeletonIfNeeded() {
    if (!hostSurfaceSlots.size && Array.isArray(config.layout_tree) && config.layout_tree.length > 0) {
      rootEl.replaceChildren(buildLayoutSkeleton(config.layout_tree));
    }
  }

  function mountCsrFresh() {
    mountLayoutSkeletonIfNeeded();
    if (declaredIsolation === 'not_applicable') {
      wirBytes = null;
      return;
    }
    loadActorProgramIfNeeded();
    setActorDomPrefix(null);
    const mountRes = callWasm(actorEx, 'actor', 'actor_mount', null);
    if (mountRes.rc !== 0) throw new Error(`actor_mount rc=${mountRes.rc}`);
    applyFrame(mountRes.out, null, false, (actorModuleRefs && actorModuleRefs.length === 1) ? primaryActorModRef.actor_idx : null);
    wirBytes = null;
  }

  initDeclaredSurfaces();
