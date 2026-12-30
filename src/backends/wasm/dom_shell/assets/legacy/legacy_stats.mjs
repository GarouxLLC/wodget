  function actorStats(isDisposedSnapshot) {
    return {
      actorMemoryBytes: isDisposedSnapshot ? 0 : (aMem ? aMem.buffer.byteLength : 0),
      vdomNodesLive: isDisposedSnapshot ? 0 : stats.telemetry[0],
      actionsTotal: stats.telemetry[4],
      rendersTotal: stats.telemetry[5],
      stateCommitsTotal: stats.telemetry[6],
      trackedNodes: isDisposedSnapshot ? 0 : nodes.size,
      trackedListeners: isDisposedSnapshot ? 0 : listeners.size,
      trackedHostViews: isDisposedSnapshot ? 0 : hostViews.size,
      activeEffectMappings: isDisposedSnapshot ? 0 : (liveBrokerCalls.size + inFlightCtrl.size + timers.size),
      localToShellMappings: 0,
      persistentEffectMappings: isDisposedSnapshot ? 0 : (liveBrokerCalls.size + inFlightCtrl.size + timers.size),
      terminalEffectMappings: 0,
      orphanedLocalMappings: 0,
    };
  }
