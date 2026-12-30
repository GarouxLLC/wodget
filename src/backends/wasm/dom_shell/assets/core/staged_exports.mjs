
function validateBrokerInstanceExports(ex, cfg = null) {
  if (!ex || !(ex.memory instanceof WebAssembly.Memory)) {
    incompatibleRuntime('broker module missing WebAssembly.Memory export');
  }
  if (requiredHostAbi !== undefined &&
      (typeof ex.broker_host_abi_version !== 'function' ||
       typeof ex.broker_host_input_ptr !== 'function' ||
       typeof ex.broker_host_step !== 'function' ||
       ex.broker_host_abi_version() !== requiredHostAbi)) {
    throw Error('HOST_ABI_MISMATCH');
  }
  // The selected protocol fixes the required surface before instantiation.
  const requiredBase = __BROKER_FUNCTIONS__;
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
