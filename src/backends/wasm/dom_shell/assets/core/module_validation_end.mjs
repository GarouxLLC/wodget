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
