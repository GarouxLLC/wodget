  const hostOpNameToId = new Map();

  function registerHostOperations(){
    const ops=config.host_ops, rows=config.actor_host_ops;
    if(!ops || typeof ops!=='object' || Array.isArray(ops) ||
        !Array.isArray(rows) || rows.length!==config.actor_count || rows.length!==actorSlots.length)
      shellFailure('HOST_GRANTS_INIT_FAILED','invalid manifest host tables');
    const names=Object.keys(ops);
    const w=new BW();
    w.u32(rows.length);
    w.u32(names.length);
    for(const name of names){
      const adapter=ops[name]?.adapter;
      if(typeof adapter!=='string')shellFailure('HOST_GRANTS_INIT_FAILED','invalid host adapter');
      w.str(name);
      w.str(adapter);
    }
    for(const row of rows){
      if(!Array.isArray(row))shellFailure('HOST_GRANTS_INIT_FAILED','invalid actor host operations');
      w.u32(row.length);
      for(const name of row){
        if(typeof name!=='string')shellFailure('HOST_GRANTS_INIT_FAILED','invalid operation name');
        w.str(name);
      }
    }
    const {rc,out}=callWasm(brokerEx,'broker','broker_register_host_operations',w.out());
    if(rc!==1 || out.length!==4*names.length)
      shellFailure('HOST_GRANTS_INIT_FAILED','host registration rejected');
    const ids=new BR(out);
    for(const name of names)hostOpNameToId.set(name,ids.u32());
    for(let aid=1;aid<=rows.length;aid++)ensureActorEntered(aid);
  }
