
  function newFrameState() {
    return { nodeChildren: new Map(), nodeParent: new Map(), localToShellEffect: new Map(), storeRelaySeqOffset: 0 };
  }
  function clearFrameState(slot) {
    slot.nodeChildren.clear();
    slot.nodeParent.clear();
    slot.localToShellEffect.clear();
  }
  function actorNodeChildrenMap(actorIdx) {
    return (actorIdx !== null && actorIdx !== undefined && actorSlots[actorIdx])
      ? actorSlots[actorIdx].nodeChildren
      : nodeChildren;
  }

  function actorNodeParentMap(actorIdx) {
    return (actorIdx !== null && actorIdx !== undefined && actorSlots[actorIdx])
      ? actorSlots[actorIdx].nodeParent
      : nodeParent;
  }
