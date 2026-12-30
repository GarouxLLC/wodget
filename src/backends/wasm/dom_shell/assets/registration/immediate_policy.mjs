  const hostOpNameToId = new Map();
  const hostOpDeclaredGrants = [];
  const hostOpApprovedGrants = [];
  const hostOpMetaList = [];
  const hostOpGrantSlotMap = new Map();
  if (config.host_ops && typeof config.host_ops === 'object') {
    const sortedOpNames = Object.keys(config.host_ops).sort();
    for (let i = 0; i < sortedOpNames.length; i++) {
      const opName = sortedOpNames[i];
      const opId = i + 1;
      hostOpNameToId.set(opName, opId);
      const spec = config.host_ops[opName];
      const adapter = spec && typeof spec === 'object' ? spec.adapter : '';
      const replayClass = typeof classifyReplayHostAdapter === 'function' ? classifyReplayHostAdapter(adapter) : 0;
      hostOpMetaList.push({ opKind: opId, replayClass, opName });
    }
  }
  if (Array.isArray(config.actor_host_ops)) {
    for (let aIdx = 0; aIdx < config.actor_host_ops.length; aIdx++) {
      const ops = config.actor_host_ops[aIdx];
      if (!Array.isArray(ops)) continue;
      for (const opName of ops) {
        const opId = hostOpNameToId.get(opName);
        if (opId === undefined) continue;
        const key = `${aIdx}:${opName}`;
        if (hostOpGrantSlotMap.has(key)) continue;
        const slot = hostOpDeclaredGrants.length;
        const g = { actorId: aIdx, opKind: opId, targetId: 0 };
        hostOpDeclaredGrants.push(g);
        hostOpApprovedGrants.push(g);
        hostOpGrantSlotMap.set(key, { slot, grant: g });
      }
    }
  }

