  const requiredCaps = opts && opts.requiredCapabilities !== undefined && opts.requiredCapabilities !== null
    ? parseRequiredCapabilities(opts.requiredCapabilities, label)
    : null;
  if (opts && (opts.requireCapsExport || requiredCaps !== null) && typeof ex.actor_capabilities_flags !== 'function') {
    incompatibleRuntime(`actor module (${label}) missing required export actor_capabilities_flags`);
  }
  const flags = typeof ex.actor_capabilities_flags === 'function'
    ? (ex.actor_capabilities_flags() >>> 0)
    : CAP_NEEDS_WIR;
  const needsWir = requiredCaps !== null
    ? ((requiredCaps & CAP_NEEDS_WIR) !== 0 || Boolean(opts && opts.needsWir))
    : Boolean(opts && opts.needsWir);
  if (needsWir) {
    if ((flags & CAP_NEEDS_WIR) === 0 || typeof ex.actor_load_program !== 'function') {
      incompatibleRuntime(`actor module (${label}) lacks CAP_NEEDS_WIR or actor_load_program`);
    }
  }
  const requireHydration = requiredCaps !== null
    ? ((requiredCaps & CAP_HYDRATE) !== 0 || Boolean(opts && opts.requireHydration))
    : Boolean(opts && opts.requireHydration);
  if (requireHydration) {
    if (
      (flags & CAP_HYDRATE) === 0
      || typeof ex.actor_hydrate !== 'function'
      || typeof ex.actor_hydrate_prepare !== 'function'
    ) {
      incompatibleRuntime(`actor module (${label}) lacks required SSR hydration capability (CAP_HYDRATE) or exports`);
    }
  }
  const requireIsolated = requiredCaps !== null
    ? ((requiredCaps & CAP_ISOLATED_BIND) !== 0 || Boolean(opts && opts.requireIsolated))
    : Boolean(opts && opts.requireIsolated);
  if (requireIsolated) {
    if (opts && typeof opts.validateIsolated === 'function') {
      opts.validateIsolated(ex, label, flags);
    } else {
      incompatibleRuntime(`actor module (${label}) requires per-actor isolation capability (CAP_ISOLATED_BIND) but dom-shell lacks isolated runtime support`);
    }
  }
