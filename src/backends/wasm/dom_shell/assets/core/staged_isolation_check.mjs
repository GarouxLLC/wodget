
function validateActorInstanceExports(ex, opts) {
  const label = (opts && opts.label) || 'actor';
  if (!ex || !(ex.memory instanceof WebAssembly.Memory)) {
    incompatibleRuntime(`actor module (${label}) missing WebAssembly.Memory export`);
  }
  const requiredBase = [
    'actor_abi_version', 'actor_input_ptr', 'actor_output_ptr', 'actor_output_len',
    'actor_mount', 'actor_dispatch_event', 'actor_deliver_response', 'actor_deliver_error',
  ];
  for (const fn of requiredBase) {
    if (typeof ex[fn] !== 'function') {
      incompatibleRuntime(`actor module (${label}) missing required export ${fn}`);
    }
  }
  if ((ex.actor_abi_version() >>> 0) !== 1) {
    const err = new Error('WASM actor/broker ABI version mismatch');
    err.code = 'RUNTIME_INCOMPATIBLE';
    throw err;
  }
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
  if (requiredCaps !== null && ((flags & requiredCaps) >>> 0) !== requiredCaps) {
    incompatibleRuntime(`actor module (${label}) capabilities 0x${flags.toString(16)} do not satisfy required_capabilities 0x${requiredCaps.toString(16)}`);
  }
  return flags;
}
