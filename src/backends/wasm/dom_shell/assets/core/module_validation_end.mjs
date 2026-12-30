  for (const fn of requiredBase) {
    if (typeof ex[fn] !== 'function') {
      incompatibleRuntime(`broker module missing required export ${fn}`);
    }
  }
  if ((ex.broker_abi_version() >>> 0) !== 1) {
    const err = new Error('WASM actor/broker ABI version mismatch');
    err.code = 'RUNTIME_INCOMPATIBLE';
    throw err;
  }
  checkBrokerAbi('DOM_VOCAB_ABI_MISMATCH', 'dom_vocab_abi_version', DOM_VOCAB_ABI_VERSION,
    ex.broker_dom_vocab_abi_version(), cfg && cfg.dom_vocab_abi_version);
  checkBrokerAbi('WFRM_ABI_MISMATCH', 'wfrm_abi_version', WFRM_ABI_VERSION,
    ex.broker_wfrm_abi_version(), cfg && cfg.wfrm_abi_version);
  checkBrokerAbi('TRANSPORT_ABI_MISMATCH', 'transport_abi_version', TRANSPORT_ABI_VERSION,
    ex.broker_transport_abi_version(), cfg && cfg.transport_abi_version);
}

function checkBrokerAbi(code, name, expected, actual, declared) {
  const broker = actual >>> 0;
  if (broker === expected && (declared === undefined || declared === null ||
      (Number.isInteger(declared) && (declared >>> 0) === expected))) return;
  const source = broker !== expected ? 'broker' : 'manifest';
  const value = broker !== expected ? broker : declared;
  const err = new Error(`${code}: ${source} ${name} ${String(value)} !== ${expected}`);
  err.code = 'RUNTIME_INCOMPATIBLE';
  throw err;
}

function parseRequiredCapabilities(raw, label) {
  if (raw === undefined || raw === null) return null;
  if (typeof raw !== 'number' || !Number.isSafeInteger(raw) || raw < 0 || raw > 0xffffffff) {
    incompatibleRuntime(`invalid required_capabilities (${String(raw)}) for ${label}`);
  }
  return raw >>> 0;
}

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
  if (requiredCaps !== null && ((flags & requiredCaps) >>> 0) !== requiredCaps) {
    incompatibleRuntime(`actor module (${label}) capabilities 0x${flags.toString(16)} do not satisfy required_capabilities 0x${requiredCaps.toString(16)}`);
  }
  return flags;
}

async function loadConfig(src, fetcher, baseHref = undefined) {
  if (src && typeof src === 'object') return src;
  if (typeof src === 'string') {
    if (fetcher === snapshottedFetch && typeof document !== 'undefined' && typeof location !== 'undefined') {
      const resolveBase = baseHref || location.href;
      let resolvedSrc = null;
      try {
        resolvedSrc = new URL(src, resolveBase).href;
      } catch {}
      if (resolvedSrc) {
        const docManifest = document.documentElement && document.documentElement.dataset
          ? document.documentElement.dataset.wodgetManifest
          : null;
        let resolvedDocManifest = null;
        if (docManifest) {
          try {
            resolvedDocManifest = new URL(docManifest, resolveBase).href;
          } catch {}
        }
        for (const inlineEl of document.querySelectorAll('script[type="application/json"][data-wodget-manifest]')) {
          if (!inlineEl.textContent) continue;
          const tag = inlineEl.getAttribute('data-wodget-manifest');
          let matches = false;
          if (tag && tag !== 'true') {
            try {
              matches = new URL(tag, resolveBase).href === resolvedSrc;
            } catch {}
          } else if (resolvedDocManifest && resolvedDocManifest === resolvedSrc) {
            matches = true;
          }
          if (matches) {
            return JSON.parse(inlineEl.textContent);
          }
        }
      }
    }
    const resp = await fetcher(src, { cache: 'no-store', redirect: 'error' });
    if (!resp.ok) throw new Error(`failed to fetch config ${src}: HTTP ${resp.status}`);
    return resp.json();
  }
  throw new Error('missing manifest/config for mount()');
}
