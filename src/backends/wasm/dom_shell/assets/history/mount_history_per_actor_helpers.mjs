
  function registerReplayHistoryWatcher(ef, entry) {
    const replayHostOp = config.host_ops && Object.prototype.hasOwnProperty.call(config.host_ops, ef.op)
      ? config.host_ops[ef.op]
      : null;
    const replayHostOpAllowed = brokerAdmitHostOp(ef.actor, ef.op);
    if (entry.kind === 'ok' && replayHostOp && replayHostOp.adapter === 'history_watch' && replayHostOpAllowed) {
      historyWatchers.set(ef.id, { op: ef.op, cfg: replayHostOp.configuration || {} });
      markShellEffectPersistent(ef.id);
      return true;
    }
    return false;
  }

  function clearActorHistoryWatchers(actorIdx) {
    for (const id of Array.from(historyWatchers.keys())) {
      const meta = shellEffectMeta.get(id);
      if (meta && meta.actorIdx === actorIdx) {
        historyWatchers.delete(id);
      }
    }
  }
