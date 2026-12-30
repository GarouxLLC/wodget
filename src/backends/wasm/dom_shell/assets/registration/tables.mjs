
  const routes=config.routes??[],actorGrantsList=config.actor_grants??[];
  const originToId=new Map(),idToOrigin=new Map(),actorGrantMap=new Map();
  const credentialRows=new Map();
  let hasExplicitGrants=false,replayOps;
  function findActorGrant(actor,op,route){
    return hasExplicitGrants?actorGrantMap.get(actor+':'+op):route;
  }
  function clearGrantMaps(){
    originToId.clear();
    idToOrigin.clear();
    actorGrantMap.clear();
    credentialRows.clear();
  }
  function registerFetchPlan(){
    const {schema_version,actor_grants,broker_declared,broker_approved,op_to_slot,origins}=config;
    const w=new BW();
    w.str(JSON.stringify({schema_version,actor_grants,broker_declared,broker_approved,op_to_slot,origins,
      routes:routes.map(({grant,plan,slot,credential_headers})=>({grant,plan,slot,credential_headers}))}));
    const input=w.out();
    const step=new HostChannel(brokerEx,{calls:0,copied:0});
    const r=step.request(FETCH_TABLES,input.length,(_,a,p)=>a.set(input,p));
    guard(r.tag===WORK);
    const packet=()=>r.take(r.u()).slice();
    const init=packet(),check=packet();
    replayOps=packet();
    hasExplicitGrants=r.b();
    for(let i=r.u();i;i--){
      const ag=actorGrantsList[r.u()];
      actorGrantMap.set(ag.actor+':'+ag.operation,ag);
    }
    for(const route of routes){
      const fixed=[],stop=r.u()+r.pos;
      while(r.pos<stop)fixed.push(r.s());
      guard(r.pos===stop);
      const valid=r.b(),len=r.u(),end=r.pos+len;
      const headers=Object.create(null);
      while(r.pos<end)headers[r.s()]=r.u();
      guard(r.pos===end);
      credentialRows.set(route,{fixed,headers:valid?(len?headers:null):false});
    }
    while(r.pos<r.bytes.length){
      const origin=r.s(),id=r.u();
      originToId.set(origin,id);
      idToOrigin.set(id,origin);
    }
    r.end();
    if(callWasm(brokerEx,'broker','broker_init',init).rc!==0)throw Error('broker_init failed');
    if(callWasm(brokerEx,'broker','broker_check_plan',check).rc!==0)throw Error('broker_check_plan rejected');
  }
  function registerReplayOperations(){
    if(callWasm(brokerEx,'broker','broker_init_replay_ops',replayOps).rc!==1)
      shellFailure('REPLAY_OPS_INIT_FAILED','broker_init_replay_ops rejected');
    replayOps=null;
  }
