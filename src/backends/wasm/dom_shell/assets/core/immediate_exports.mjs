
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
  const requiredBase = [
    'broker_abi_version', 'broker_dom_vocab_abi_version', 'broker_wfrm_abi_version', 'broker_transport_abi_version',
    'broker_input_ptr', 'broker_wfrm_input_ptr', 'broker_replay_input_ptr',
    'broker_transport_input_ptr', 'broker_output_ptr', 'broker_output_len',
    'broker_init', 'broker_check_plan', 'broker_step', 'broker_check_data',
    'broker_validate_credentials',
    'broker_init_host_grants', 'broker_admit_host_op_cached',
    'broker_init_replay_ops', 'broker_validate_slot_table', 'broker_admit_capability_pin',
    'broker_init_dom_slots', 'broker_reset_actor_dom', 'broker_adopt_subtree',
    'broker_hydration_begin', 'broker_hydration_mark_actor_bound', 'broker_hydration_confirm',
    'broker_hydration_is_live', 'broker_hydration_state', 'broker_admit_replay_entry',
    'broker_lower_transport_request', 'broker_check_request_budget',
    'broker_measure_response_headers',
  ];
  if (requiredHostAbi === undefined) requiredBase.push(
    'broker_neutral_input_ptr', 'broker_evaluate_neutral_response',
    'broker_admit_host_op', 'broker_validate_frame', 'broker_match_stream_start',
  );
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
