    function initBrokerRelays() {
      if (typeof brokerEx.broker_init_relays === 'function') {
        const declaredWrites = Array.isArray(relayCfg.declared_writes) ? relayCfg.declared_writes : [];
        const approvedWrites = Array.isArray(relayCfg.approved_writes) ? relayCfg.approved_writes : [];
        const approvedReads = Array.isArray(relayCfg.approved_reads) ? relayCfg.approved_reads : [];
        const declaredInvs = Array.isArray(relayCfg.declared_invalidations) ? relayCfg.declared_invalidations : [];
        const approvedInvs = Array.isArray(relayCfg.approved_invalidations) ? relayCfg.approved_invalidations : [];
        const flowRelays = Array.isArray(relayCfg.flow_graph_relays) ? relayCfg.flow_graph_relays : [];
        const maxPasses = (Number.isInteger(relayCfg.max_relay_passes) && relayCfg.max_relay_passes >= 0)
          ? relayCfg.max_relay_passes
          : 32;
        const rw = new BW(256);
        rw.u32(actorSlots.length);
        rw.u32(maxPasses);
        rw.u32(declaredWrites.length);
        for (const g of declaredWrites) {
          rw.u32(g.writer_actor); rw.u32(g.cap_id); rw.u32(g.store_id); rw.u32(g.field_id);
        }
        rw.u32(approvedWrites.length);
        for (const g of approvedWrites) {
          rw.u32(g.writer_actor); rw.u32(g.cap_id); rw.u32(g.store_id); rw.u32(g.field_id);
        }
        rw.u32(approvedReads.length);
        for (const g of approvedReads) {
          rw.u32(g.reader_actor); rw.u32(g.store_id);
        }
        rw.u32(declaredInvs.length);
        for (const e of declaredInvs) {
          rw.u32(e.writer_actor); rw.u32(e.op_id); rw.u32(e.when_tag);
          rw.u32(e.reader_actor); rw.u32(e.query_id); rw.u8(e.late_allowed ? 1 : 0);
        }
        rw.u32(approvedInvs.length);
        for (const e of approvedInvs) {
          rw.u32(e.writer_actor); rw.u32(e.op_id); rw.u32(e.when_tag);
          rw.u32(e.reader_actor); rw.u32(e.query_id); rw.u8(e.late_allowed ? 1 : 0);
        }
        rw.u32(flowRelays.length);
        for (const e of flowRelays) {
          rw.u8(e.kind); rw.u32(e.writer_actor); rw.u32(e.reader_actor);
          rw.u32(e.channel_id); rw.u32(e.sub_id);
        }
        const relayInitRes = callWasm(brokerEx, 'broker', 'broker_init_relays', rw.out());
        if (relayInitRes.rc !== 1) {
          const err = new Error(`AI-06: broker_init_relays failed closed (rc=${relayInitRes.rc})`);
          err.code = 'AI_06_RELAY_INIT_FAILED';
          throw err;
        }
        relaySessionReady = true;
      } else {
        const hasRelays = (Array.isArray(relayCfg.declared_writes) && relayCfg.declared_writes.length > 0)
          || (Array.isArray(relayCfg.declared_invalidations) && relayCfg.declared_invalidations.length > 0);
        if (hasRelays) {
          const err = new Error('AI-06: broker_init_relays export required for per-actor relay tables');
          err.code = 'AI_06_RELAY_INIT_FAILED';
          throw err;
        }
      }
    }
    if (isPerActor && relayCfg) {
      initBrokerRelays();
    }
