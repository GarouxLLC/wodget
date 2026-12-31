
  function orderEdits(rows,entry){
    const w=new BW();
    w.u8(EDIT_ORDER);
    const put=row=>{
      w.str(row.cid);
      w.str(row.groupName);
      w.str(row.formScope);
      w.u8((row.sawInput?1:0)|(row.sawChange?2:0));
    };
    put(entry);
    w.u32(rows.length);
    for(const row of rows)put(row);
    const r=observeFacts(w);
    const flags=r.y(),removed=Array.from({length:r.u()},()=>r.u());
    r.end();
    return {removed,input:!!(flags&1),change:!!(flags&2)};
  }

  function checkEditSnapshot(step,phase,entries,overflow=preHydrateJournal.overflowed(rootEl)){
    const w=new BW(128);
    w.u8(CHECK_EDITS);
    w.u8(phase);
    const count=overflow?0xffffffff:entries.length;
    w.u32(count);
    if(count<=MAX_EDIT_ROWS){
      for(const entry of entries){
        if(entry.kind==='text'){
          w.u8(0);
          w.u32(enc.encode(entry.value).length);
        }else if(entry.kind==='select'){
          let bytes=0;
          for(const value of entry.values)bytes+=enc.encode(value).length;
          w.u8(1);
          w.u32(Math.min(bytes,0xffffffff));
        }else{
          guard(entry.kind==='checkbox'||entry.kind==='radio');
          w.u8(2);
          w.u32(0);
        }
      }
    }
    const payload=w.out();
    const r=step.request(OBSERVE,payload.length,(_,a,p)=>a.set(payload,p));
    if(r.tag===REJECT){
      r.end();
      const limit=overflow ? 'physical journal capacity' : count>MAX_EDIT_ROWS ? MAX_EDIT_ROWS+' entries' : MAX_EDIT_BYTES+' bytes';
      const err=Error('STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded '+limit);
      err.code='STRICT_HYDRATION_QUEUE_OVERFLOW';
      recordError('strict_hydration_queue_overflow',err.message);
      throw err;
    }
    guard(r.tag===WORK);
    const bytes=r.u();
    r.end();
    return bytes;
  }

  function flushPendingStrictEvents(savedFocus){
    if(stats.disposed || strictHydrationHold || isHydrationGateBlocked())return;
    const queued=pendingStrictEvents.splice(0);
    pendingStrictBytes=0;
    for(const entry of queued){
      if(stats.disposed)break;
      preHydrateJournal.replaySingleEdit(rootEl,entry,getAllListeners());
    }
    if(savedFocus!==undefined && !stats.disposed)preHydrateJournal.finishStrictReplay(rootEl,savedFocus);
    if(pendingStrictHistoryNotify && !stats.disposed){
      pendingStrictHistoryNotify=false;
      if(typeof notifyHistoryWatchers==='function')notifyHistoryWatchers();
    }
  }
