
  function actorNodesMap(actorIdx) {
    return (actorIdx !== null && actorIdx !== undefined && actorSlots[actorIdx])
      ? actorSlots[actorIdx].nodes
      : nodes;
  }

  function actorListenersMap(actorIdx) {
    return (actorIdx !== null && actorIdx !== undefined && actorSlots[actorIdx])
      ? actorSlots[actorIdx].listeners
      : listeners;
  }

  function actorNodeListenersMap(actorIdx) {
    return (actorIdx !== null && actorIdx !== undefined && actorSlots[actorIdx])
      ? actorSlots[actorIdx].nodeListeners
      : nodeListeners;
  }

  function actorHostViewsMap(actorIdx) {
    return (actorIdx !== null && actorIdx !== undefined && actorSlots[actorIdx])
      ? actorSlots[actorIdx].hostViews
      : hostViews;
  }

  function getActorExports(actorIdx) {
    const slot = (actorIdx !== null && actorIdx !== undefined) ? actorSlots[actorIdx] : null;
    return (slot && !slot.faulted) ? slot.ex : null;
  }

  function isActorFaulted(actorIdx) {
    const slot = (actorIdx !== null && actorIdx !== undefined) ? actorSlots[actorIdx] : null;
    return !slot || slot.faulted;
  }

