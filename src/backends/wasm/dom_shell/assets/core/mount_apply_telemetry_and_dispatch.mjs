    const telKey = expectedActorIdx !== null ? expectedActorIdx : 0;
    const prevTel = actorTelemetryByIdx.get(telKey) || [0, 0, 0, 0, 0, 0, 0];
    const nextTel = [0, 0, 0, 0, 0, 0, 0];
    for (let i = 0; i < 7; i++) {
      nextTel[i] = r.u32();
      stats.telemetry[i] = nextTel[i];
    }
    actorTelemetryByIdx.set(telKey, nextTel);
    const renderDelta = nextTel[5] >= prevTel[5] ? (nextTel[5] - prevTel[5]) : nextTel[5];
    const commitDelta = nextTel[6] >= prevTel[6] ? (nextTel[6] - prevTel[6]) : nextTel[6];
    stats.frameApplyCount += 1;
    if (pCount > 0) stats.domCommitCount += 1;
    if (pCount > 0 || eCount > 0 || renderDelta > 0 || commitDelta > 0) stats.reconcileCount += 1;
    if (onFrameCommitHook) {
      try {
        onFrameCommitHook({
          actorIdx: expectedActorIdx,
          patchCount: pCount,
          effectCount: eCount,
          renderDelta,
          commitDelta,
          frameApplyCount: stats.frameApplyCount,
          domCommitCount: stats.domCommitCount,
          reconcileCount: stats.reconcileCount,
        });
      } catch {}
    }
    if (!deferEffects) {
      dispatchEffects(effects, triggerEvent);
    }
