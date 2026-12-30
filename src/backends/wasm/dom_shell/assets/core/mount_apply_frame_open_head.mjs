
  function applyFrame(bytes, triggerEvent = null, deferEffects = false, expectedActorIdx = null, isHydrateFrame = false) {
    const frameActorIdx = resolveDomBrokerNamespace(expectedActorIdx);
    if (!domSlotsInitialized || !brokerEx || typeof brokerEx.broker_validate_frame !== 'function') {
      stats.blockedAttacks += 1;
      stats.wfrmRejectedFrames += 1;
      const err = new Error('WFRM_BROKER_REJECTED: broker_validate_frame unavailable');
      err.code = 'WFRM_BROKER_REJECTED';
      recordError('wfrm_rejected', err.message);
      throw err;
    }
    const vfRes = callBrokerWfrm('broker_validate_frame', frameActorIdx, bytes);
    if (vfRes.rc !== 1) {
      let failIdx = 0;
      if (vfRes.out && vfRes.out.length >= 9) {
        const dv = new DataView(vfRes.out.buffer, vfRes.out.byteOffset, vfRes.out.byteLength);
        failIdx = dv.getUint32(5, true);
      }
