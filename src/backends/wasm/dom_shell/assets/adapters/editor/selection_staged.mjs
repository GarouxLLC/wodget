  const spliceInlinesAtRange=(block,start,end,inserted)=>edit('insert',{block,start,end,inserted});
  const emitSelection=()=>{
    if(!live)return;
    const value=edit('selection',{blocks:docState.blocks,active:activeBlockId});
    sendEvent({tag:'SelectionChanged',value});
  };

  const emitChanged=()=>{
    if(!live || !current)return;
    sequence+=1;
