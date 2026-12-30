Promise.resolve(paintRows.forEach(({app,root})=>{
  const s=app.getStats();
  app.unmount();
  if(s.frameApplyCount!==1002||s.isolatedActorFaults||s.dispatches||s.terminalEffectMappings||
    s.activeEffectMappings||root.childNodes.length)throw Error('paint fixture cleanup');
}))
