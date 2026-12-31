  function finishDragDrop(srcId,tgtId,actorIdx){
    const source=dragSession?.sourceEl;
    const target=actorNodesMap(actorIdx).get(tgtId);
    const action=ctx.decide('drag.drop',{srcId,tgtId,actorIdx,
      sourceActor:source&&nodeActorIdx(source),targetActor:target&&nodeActorIdx(target),
      enabled:Boolean(source?.isConnected && target?.isConnected && source.hasAttribute('data-drag-source') &&
        target.hasAttribute('data-drag-target') && !source.disabled && target.getAttribute('data-drag-disabled')!=='true'),
      sameColumn:source?.closest('[data-drag-target]')===target,
      contained:!dragSession.explicitSurface || dragSession.surfaceEl.contains(target)});
    cancelDragSession();
    if(action)dispatchDragDrop(action.srcId,action.tgtId,action.actorIdx);
  }

