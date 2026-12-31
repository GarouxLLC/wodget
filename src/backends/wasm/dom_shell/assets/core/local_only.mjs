
  if(config.routes?.length || config.actor_grants?.length ||
      config.broker_declared?.length || config.broker_approved?.length ||
      Object.keys(config.op_to_slot||{}).length)
    throw Error('HOST_ABI_MISMATCH: unexpected transport bindings');
  function cancelBrokerEffect(){return false;}
  function testUnauthorizedFetch(path='/admin/secret'){return {...runAmbient(),path};}
  function testCrossActorCall(){return {denied:true,observation:'Denied',brokerUs:0};}
  function testReplayAttack(){return runAmbient();}
