  function brokerAdmitReplayEffect(actorIdx, ef, entry) {
    if (!brokerEx || typeof brokerEx.broker_hydration_state !== 'function') {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError('SSR_REPLAY_DENIED: broker missing for replay admission');
    }
    if (brokerHydrationState() !== 1) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_REPLAY_DENIED: HydrationGate not in Hydrating state (${brokerHydrationState()})`);
    }
    const effectId = Number.isInteger(ef && ef.localId)
      ? ef.localId
      : (Number.isInteger(entry && entry.effect_id) ? entry.effect_id : 0);
    const hostOp = config.host_ops && Object.prototype.hasOwnProperty.call(config.host_ops, ef.op)
      ? config.host_ops[ef.op]
      : null;
    if (hostOp) {
      const replayKind = hostOp.adapter === 'history_watch'
        ? 4
        : (hostOp.adapter === 'session_info' ? 5 : 255);
      if (replayKind === 255) {
        stats.blockedAttacks += 1;
        throw new HydrationMismatchError(`SSR_REPLAY_DENIED: host op ${ef.op} (${hostOp.adapter}) not permitted in SSR replay`);
      }
      const opKindId = hostOpNameToId.get(ef.op);
      if (opKindId === undefined) {
        stats.blockedAttacks += 1;
        throw new HydrationMismatchError(`SSR_REPLAY_DENIED: unregistered host op ${ef.op} for SSR replay`);
      }
      const outcomeCode = entry.kind === 'ok' ? 0 : (entry.kind === 'error' ? 1 : 255);
      if (outcomeCode === 255) {
        stats.blockedAttacks += 1;
        throw new HydrationMismatchError(`SSR_REPLAY_DENIED: unsupported host-op replay kind ${String(entry.kind)}`);
      }
      const errCode = outcomeCode === 1 ? String(entry.code ?? '') : '';
      const payloadOrMsg = outcomeCode === 1
        ? String(entry.message ?? '')
        : (typeof entry.payload === 'string' ? entry.payload : JSON.stringify(entry.payload ?? null));
      const hw = new BW(64 + ef.op.length + errCode.length + payloadOrMsg.length);
      hw.u8(replayKind);
      hw.u8(outcomeCode);
      hw.u32(effectId >>> 0);
      hw.u32(opKindId >>> 0);
      hw.u32(0);
      hw.str(ef.op);
      hw.str(errCode);
      hw.str(payloadOrMsg);
      const hRes = callBrokerReplay(actorIdx, hw.out());
      if (hRes.rc !== 1) {
        stats.blockedAttacks += 1;
        throw new HydrationMismatchError(`SSR_REPLAY_DENIED: broker_admit_replay_entry rejected host op ${ef.op} (rc=${hRes.rc})`);
      }
      stats.brokerAdmittedReplayEntries += 1;
      return;
    }
    const routeSlot = config.op_to_slot && Object.prototype.hasOwnProperty.call(config.op_to_slot, ef.op)
      ? config.op_to_slot[ef.op]
      : undefined;
    const route = routeSlot !== undefined ? routes[routeSlot] : null;
    const grantEntry = findActorGrant(actorIdx + 1, ef.op, route);
    if (!grantEntry || !grantEntry.grant) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_REPLAY_DENIED: unauthorized replay op ${ef.op} for actor ${actorIdx}`);
    }
    const kindCode = entry.kind === 'ok' ? 0 : (entry.kind === 'tagged' ? 1 : (entry.kind === 'error' ? 2 : 255));
    if (kindCode === 255) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_REPLAY_DENIED: unsupported replay kind ${String(entry.kind)}`);
    }
    const variantOrCode = kindCode === 1
      ? String(entry.variant ?? '')
      : (kindCode === 2 ? String(entry.code ?? '') : '');
    const payloadOrMsg = kindCode === 2
      ? String(entry.message ?? '')
      : (typeof entry.payload === 'string' ? entry.payload : JSON.stringify(entry.payload ?? null));
    const rw = new BW(96 + ef.op.length + variantOrCode.length + payloadOrMsg.length);
    rw.u8(kindCode);
    rw.u32(effectId >>> 0);
    rw.grant(grantEntry.grant);
    rw.u32(grantEntry.declared_slot >>> 0);
    rw.u32(grantEntry.approved_slot >>> 0);
    rw.str(ef.op);
    rw.str(variantOrCode);
    rw.str(payloadOrMsg);
    const res = callBrokerReplay(actorIdx, rw.out());
    if (res.rc !== 1) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_REPLAY_DENIED: broker_admit_replay_entry rejected ${ef.op} (rc=${res.rc})`);
    }
    stats.brokerAdmittedReplayEntries += 1;
  }

