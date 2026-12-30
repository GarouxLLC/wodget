  function decide(event,input){
    if(event==='edit.close' && (!hostStep||stats.disposed))return;
    const w=new BW(128);
    w.u8(VIEW);
    w.str(event);
    w.str(JSON.stringify(input));
    const r=observeFacts(w),result=r.s();
    r.end();
    return JSON.parse(result);
  }
