
  let nextShellEffectId = 0;
  const shellEffectMeta = new Map();
  function clearAllEffects(){shellEffectMeta.clear();}

  function effectStats(isDisposedSnapshot){
        let localToShellTotal = 0;
        let persistentEffectMappings = 0;
        let terminalEffectMappings = 0;
        let orphanedLocalMappings = 0;
        if (!isDisposedSnapshot) {
          for (const [sid, meta] of shellEffectMeta.entries()) {
            const isPersistentOrLive = Boolean(
              (meta && (meta.persistent || meta.stream))
              || liveBrokerCalls.has(sid)
              || inFlightCtrl.has(sid)
              || timers.has(sid)
              || (typeof historyWatchers !== 'undefined' && historyWatchers.has(sid))
            );
            if (isPersistentOrLive) persistentEffectMappings += 1;
            else terminalEffectMappings += 1;
          }
          for (const s of actorSlots) {
            localToShellTotal += s.localToShellEffect.size;
            for (const sid of s.localToShellEffect.values()) {
              if (!shellEffectMeta.has(sid)) {
                orphanedLocalMappings += 1;
                terminalEffectMappings += 1;
              }
            }
          }
        }
        return {
          activeEffectMappings: isDisposedSnapshot ? 0 : shellEffectMeta.size,
          localToShellMappings: localToShellTotal,
          persistentEffectMappings,
          terminalEffectMappings,
          orphanedLocalMappings,
        };
  }

  function allocShellEffectId(actorIdx, localId, isStream = false) {
    const slot = actorSlots[actorIdx];
    const shellId = ++nextShellEffectId;
    if (slot) slot.localToShellEffect.set(localId, shellId);
    shellEffectMeta.set(shellId, { actorIdx, localId, stream: Boolean(isStream), persistent: false });
    return shellId;
  }

  function lookupShellEffectForCancel(actorIdx, localId) {
    const slot = actorSlots[actorIdx];
    if (!slot) return -1;
    const shellId = slot.localToShellEffect.get(localId);
    return shellId !== undefined ? shellId : -1;
  }

  function markShellEffectPersistent(id) {
    const m = shellEffectMeta.get(id);
    if (m) m.persistent = true;
  }

  function releaseShellEffect(id) {
    const m = shellEffectMeta.get(id);
    if (!m) return;
    shellEffectMeta.delete(id);
    const slot = actorSlots[m.actorIdx];
    if (slot && slot.localToShellEffect.get(m.localId) === id) {
      slot.localToShellEffect.delete(m.localId);
    }
  }

  function resolveEffectTarget(id) {
    const meta = shellEffectMeta.get(id);
    if (!meta) return null;
    const slot = actorSlots[meta.actorIdx];
    if (!slot || slot.faulted) return null;
    return { actorIdx: meta.actorIdx, localId: meta.localId, ex: slot.ex, faulted: slot.faulted, meta };
  }

  function clearActorEffects(actorIdx) {
    if (typeof clearActorHistoryWatchers === 'function') {
      try { clearActorHistoryWatchers(actorIdx); } catch {}
    }
    const slot = actorSlots[actorIdx];
    for (const [shellId, meta] of Array.from(shellEffectMeta.entries())) {
      if (meta.actorIdx !== actorIdx) continue;
      cancelBrokerEffect(shellId);
      const c = inFlightCtrl.get(shellId);
      if (c) { try { c.abort(); } catch {} inFlightCtrl.delete(shellId); }
      const t = timers.get(shellId);
      if (t) { try { clearTimeout(t); } catch {} timers.delete(shellId); }
      shellEffectMeta.delete(shellId);
    }
    if (slot) slot.localToShellEffect.clear();
  }

