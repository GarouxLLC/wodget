
  await instantiateModules();
  validateBrokerInstanceExports(brokerEx, config);
  function bindInstances(){
    const w=new BW();
    w.str(valueProfile);
    w.u8(requireHydrationSurface);
    w.u32(actorSlots.length);
    for(const slot of actorSlots){
      observeActor(w,slot,config.actor_names?.[slot.idx]??slot.name);
      slot.pins=null;
    }
    const bytes=w.out();
    const step=new HostChannel(brokerEx,{calls:0,copied:0});
    const r=step.request(ACTOR_PLAN,bytes.length,(_,a,p)=>a.set(bytes,p));
    if(r.tag===REJECT)incompatibleRuntime(r.s());
    guard(r.tag===WORK);
    capFlags=r.u();
    for(const slot of actorSlots){
      slot.capFlags=r.u();
      slot.bindProgram=r.b();
    }
    r.end();
    actorEx=actorSlots[0].ex;
    aMem=actorSlots[0].mem;
  }
  bindInstances();
