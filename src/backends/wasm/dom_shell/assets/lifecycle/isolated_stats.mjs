  function actorStats(isDisposedSnapshot) {
    return {
      actorMemoryBytes: isDisposedSnapshot
        ? 0
        : actorSlots.reduce((sum, s) => sum + (s.mem ? s.mem.buffer.byteLength : 0), 0),
      ...(() => {
        let vdomLive = 0, actSum = 0, renSum = 0, comSum = 0;
        if (actorTelemetryByIdx.size > 0) {
          for (const t of actorTelemetryByIdx.values()) {
            vdomLive += t[0];
            actSum += t[4];
            renSum += t[5];
            comSum += t[6];
          }
        } else {
          vdomLive = stats.telemetry[0];
          actSum = stats.telemetry[4];
          renSum = stats.telemetry[5];
          comSum = stats.telemetry[6];
        }
        return {
          vdomNodesLive: isDisposedSnapshot ? 0 : vdomLive,
          actionsTotal: actSum,
          rendersTotal: renSum,
          stateCommitsTotal: comSum,
          trackedNodes: isDisposedSnapshot ? 0 : actorSlots.reduce((sum, s) => sum + s.nodes.size, 0),
          trackedListeners: isDisposedSnapshot ? 0 : actorSlots.reduce((sum, s) => sum + s.listeners.size, 0),
          trackedHostViews: isDisposedSnapshot ? 0 : actorSlots.reduce((sum, s) => sum + s.hostViews.size, 0),
          ...effectStats(isDisposedSnapshot),
        };
      })(),
    };
  }
