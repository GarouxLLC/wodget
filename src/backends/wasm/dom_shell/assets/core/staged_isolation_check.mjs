  // planActors has normalized the optional manifest mask before loading.
  const requiredCaps = opts.requiredCapabilities ?? 0;
  if (typeof ex.actor_capabilities_flags !== 'function') {
    incompatibleRuntime(`actor module (${label}) missing required export actor_capabilities_flags`);
  }
  const flags = ex.actor_capabilities_flags() >>> 0;
  if ((opts.needsWir || (requiredCaps & CAP_NEEDS_WIR)) &&
      (!(flags & CAP_NEEDS_WIR) || typeof ex.actor_load_program !== 'function')) {
    incompatibleRuntime(`actor module (${label}) lacks CAP_NEEDS_WIR or actor_load_program`);
  }
  if ((opts.requireHydration || (requiredCaps & CAP_HYDRATE)) &&
      (!(flags & CAP_HYDRATE) || typeof ex.actor_hydrate !== 'function' ||
       typeof ex.actor_hydrate_prepare !== 'function')) {
    incompatibleRuntime(`actor module (${label}) lacks required SSR hydration capability (CAP_HYDRATE) or exports`);
  }
  validateIsolatedActorExports(ex, label, flags);
