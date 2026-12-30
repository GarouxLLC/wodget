  const applyCommand=cmd=>{
    if(!cmd || typeof cmd!=='object')return false;
    const activeEl=el.querySelector(`[data-block-id="${escapeId(cmd.block_id||activeBlockId)}"]`);
    const offsets=(activeEl && getElementTextOffsets(activeEl))||{start:0,end:0};
    const {result,counts}=edit('command',{cmd,editable:Boolean(current?.editable),active:activeBlockId,
      blocks:docState.blocks,offsets,focus:el.contains(document.activeElement)});
    syncHistoryDataset(counts);
    if(!result)return false;
    if(result.reason){
      sendEvent({tag:'Rejected',value:{reason:result.reason}});
      return false;
    }
    docState=result.document;
    activeBlockId=result.active;
    renderDoc();
    if(result.selection)restoreSelectionState(result.selection);
    emitChanged();
    return true;
  };

