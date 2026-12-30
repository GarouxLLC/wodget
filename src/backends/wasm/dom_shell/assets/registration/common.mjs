
  function admitPlan(iw,planEffects){
    if (callWasm(brokerEx, 'broker', 'broker_init', iw.out()).rc !== 0) {
      throw new Error('broker_init failed');
    }
    const pw = new BW(planEffects.length ? 256 : 8);
    pw.u32(planEffects.length + 16);
    pw.u32(planEffects.length);
    for (const pe of planEffects) {
      pw.u8(1);
      pw.grant(pe.grant);
      pw.u32(pe.d);
      pw.u32(pe.a);
    }
    if (callWasm(brokerEx, 'broker', 'broker_check_plan', pw.out()).rc !== 0) {
      throw new Error('broker_check_plan rejected');
    }
  }
  function admitReplayOperations(row){
    if (callWasm(brokerEx, 'broker', 'broker_init_replay_ops', row.out()).rc !== 1) {
      shellFailure('REPLAY_OPS_INIT_FAILED', 'broker_init_replay_ops rejected');
    }
  }
