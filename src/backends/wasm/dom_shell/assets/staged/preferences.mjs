
  serviceHandlers.push(tryPreferencesOrSession);
  function tryPreferencesOrSession(ef,adapter,cfg,arg,triggerEvent){
    if(adapter==='preference_read'||adapter==='preference_write')return (async()=>{
      const write=adapter==='preference_write';
      const sample=raw=>{
        const w=serviceSample(PREFERENCE);
        w.u32(ef.actor);
        w.str(config.target);
        w.str(JSON.stringify(config.approval_digest??null));
        w.str(JSON.stringify(cfg));
        w.u8(write);
        w.u8(raw!=null);
        w.str(raw);
        const r=observeFacts(w);
        const status=r.y();
        const result=status?{status}:{key:r.s(),value:r.s()};
        r.end();
        return result;
      };
      try{
        let result=sample(write?JSON.stringify(arg??null):null);
        if(!write && !result.status)result=sample(sessionStorage.getItem(result.key));
        if(result.status===1)return deliverError(ef.id,'budget','VALUE_REJECTED');
        if(result.status)return deliverError(ef.id,'unavailable','PREFERENCE_UNAVAILABLE');
        if(write)sessionStorage.setItem(result.key,result.value);
        deliverJson(ef.id,result.value);
      }catch{
        deliverError(ef.id,'unavailable','PREFERENCE_UNAVAILABLE');
      }
    })();
