  const editorId=ctx.decide('edit.open',null);
  const edit=(kind,data=null)=>ctx.decide('edit.'+kind,{id:editorId,data});
