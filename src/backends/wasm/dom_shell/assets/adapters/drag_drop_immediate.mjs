  function finishDragDrop(srcId, tgtId, actorIdx) {
    cancelDragSession();
    dispatchDragDrop(srcId, tgtId, actorIdx);
  }

