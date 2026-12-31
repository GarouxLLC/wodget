  const swapOwners=new Map();
  function initDeclaredSurfaces(){
    slotOwners.clear();
    swapOwners.clear();
    hostSurfaceSlots.clear();
    hostSurfaceElements.clear();
    const declaredSurfaces=registerFrameSlots(encodeNamedSlots(actorSlots.length,actorSlots.map(slot=>slot.name),config.surfaces));
    domSlotsInitialized=true;
    if(hostEnv.surfaces==null)return;
    bindLiveSurfaces(declaredSurfaces);
  }

  function bindLiveSurfaces(declaredSurfaces){
