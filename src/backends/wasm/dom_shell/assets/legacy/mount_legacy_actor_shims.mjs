
  function actorNodesMap() { return nodes; }
  function actorNodeChildrenMap() { return nodeChildren; }
  function actorNodeParentMap() { return nodeParent; }
  function actorListenersMap() { return listeners; }
  function actorNodeListenersMap() { return nodeListeners; }
  function actorHostViewsMap() { return hostViews; }
  function getActorExports() { return actorEx; }
  function isActorFaulted() { return false; }
  function markShellEffectPersistent() {}
  function releaseShellEffect() {}
  function resolveEffectTarget(id) {
    return { actorIdx: null, localId: id, ex: actorEx, faulted: false, meta: null };
  }
  function isolateActorFault() {}
  function getAllListeners() { return listeners; }
