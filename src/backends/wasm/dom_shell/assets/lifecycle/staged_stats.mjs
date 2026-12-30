  function actorStats(disposed) {
    const {pending,totals}=hostStep?hostStep.counts():{pending:0,totals:closedTotals};
    // Replay may supply raw telemetry before the first published frame.
    const t=stats.telemetry;
    const [nodes,actions,renders,commits]=stats.frameApplyCount && totals ? totals : [t[0],t[4],t[5],t[6]];
    return {
      actorMemoryBytes: disposed?0:actorSlots.reduce((n,s)=>n+(s.mem?s.mem.buffer.byteLength:0),0),
      vdomNodesLive: disposed?0:nodes,
      actionsTotal: actions,
      rendersTotal: renders,
      stateCommitsTotal: commits,
      trackedNodes: disposed?0:actorSlots.reduce((n,s)=>n+s.nodes.size,0),
      trackedListeners: disposed?0:actorSlots.reduce((n,s)=>n+s.listeners.size,0),
      trackedHostViews: disposed?0:actorSlots.reduce((n,s)=>n+s.hostViews.size,0),
      ...effectStats(disposed,disposed?0:pending),
    };
  }
