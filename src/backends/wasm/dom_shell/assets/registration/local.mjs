
  const routes=[];
  function findActorGrant(){return null;}
  function clearGrantMaps(){}
  function registerFetchPlan(){
    const iw=new BW(24);
    iw.u32(1);
    iw.u32(0);
    iw.u32(WORK_LIMIT);
    iw.u32(0);
    iw.u32(0);
    iw.u32(0);
    admitPlan(iw,[]);
  }
  function registerReplayOperations(){
    const row=new BW(4);
    row.u32(0);
    admitReplayOperations(row);
  }
