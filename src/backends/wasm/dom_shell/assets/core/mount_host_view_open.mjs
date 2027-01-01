
  // ---- Closed Host View Adapters (`OP_SYNC_HOST`) ----
  const viewFactories=[];
  function mountHostView(el, nodeId, adapter, cfg, getLid, hostActorIdx = null) {
    const dispatchJsonEvent = (lid, obj) => dispatchJsonEventForActor(hostActorIdx, lid, obj);
    if (adapter === 'document_editor' || adapter === 'canvas_points' || adapter === 'canvas_board' || adapter === 'force_graph' || adapter === 'tile_map') {
      return mountLazyHostView(el, adapter, cfg, getLid, dispatchJsonEvent);
    }
    for(const factory of viewFactories){
      const view=factory(el,adapter,cfg,getLid,dispatchJsonEvent,hostActorIdx);
      if(view)return view;
    }
    if (adapter === 'document_preview') throw Error('MISSING_PREVIEW_FACTORY');
    return { update() {}, dispose() {} };
  }

  function syncHostView(nodeId, op, lid, argJson, expectedActorIdx = null) {
    const activeNodes = actorNodesMap(expectedActorIdx);
    const activeHostViews = actorHostViewsMap(expectedActorIdx);
    const el = activeNodes.get(nodeId);
    if (!el) return;
    if (el._isActorRoot) {
      stats.blockedAttacks += 1;
      recordError('denied', 'cross-actor SyncHost denied');
      return;
    }
    const actorIdx = nodeActorIdx(el);
    if (actorIdx < 0) {
      if (expectedActorIdx !== null) {
        stats.blockedAttacks += 1;
        recordError('denied', 'cross-actor SyncHost denied');
        return;
      }
      if (activePendingDomSync) {
        activePendingDomSync.set(el, () => syncHostView(nodeId, op, lid, argJson, expectedActorIdx));
      } else {
        stats.blockedAttacks += 1;
        recordError('denied', 'cross-actor SyncHost denied');
      }
      return;
    }
    if (!canMutateActorNode(el, expectedActorIdx)) {
      if (!isWithinAnyMountedRoot(el) && !el.isConnected && activePendingDomSync && (expectedActorIdx === null || actorIdx === expectedActorIdx)) {
        activePendingDomSync.set(el, () => syncHostView(nodeId, op, lid, argJson, expectedActorIdx));
        return;
      }
      stats.blockedAttacks += 1;
      recordError('denied', 'cross-actor SyncHost denied');
      return;
    }
    const authActorIdx = expectedActorIdx !== null ? expectedActorIdx : actorIdx;
    const opAllowed = brokerAdmitHostOp(authActorIdx, op);
    const hostOp = opAllowed && config.host_ops && Object.prototype.hasOwnProperty.call(config.host_ops, op)
      ? config.host_ops[op]
      : null;
    if (!hostOp) {
      const existing = activeHostViews.get(nodeId);
      if (existing) {
        existing.inst.dispose();
        activeHostViews.delete(nodeId);
      }
      stats.blockedAttacks += 1;
      recordError('denied', 'host view operation denied for actor');
      return;
    }
    const adapter = hostOp.adapter;
    const cfg = hostOp.configuration ?? null;
    let entry = activeHostViews.get(nodeId);
    if (!entry || entry.op !== op) {
      if (entry) entry.inst.dispose();
      entry = { op, lid, inst: null };
      entry.inst = mountHostView(el, nodeId, adapter, cfg, () => entry.lid, authActorIdx);
      activeHostViews.set(nodeId, entry);
    }
    entry.lid = lid;
    try { entry.inst.update(JSON.parse(argJson || '{}')); } catch {}
  }
