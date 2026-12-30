
  function validateExternalUrl(cfg,value){
    if(typeof value!=='string')return null;
    let url;
    try{url=new URL(value);}catch{return null;}
    const w=serviceSample(EXTERNAL_URL);
    w.str(value);
    w.str(url.protocol);
    w.str(url.hostname);
    w.u8(Boolean(url.username||url.password||url.port));
    w.str(JSON.stringify(cfg?.hosts??[]));
    const r=observeFacts(w);
    const allowed=r.b();
    r.end();
    return allowed?url.href:null;
  }

  function runActivationService(adapter,arg,nativeEvent){
    const clipboard=adapter==='clipboard_write';
    const w=serviceSample(ACTIVATION);
    w.str(adapter);
    w.u8(config.target==='wasm-embed');
    w.u8(nativeEvent?.isTrusted);
    w.u8(navigator.userActivation?.isActive);
    w.u8(typeof (clipboard?hostEnv.clipboard?.writeText:hostEnv.print)==='function');
    w.u8(typeof (clipboard?navigator.clipboard?.writeText:window.print)==='function');
    const r=observeFacts(w);
    const target=r.y(),code=r.s(),message=target?'':r.s();
    r.end();
    if(!target)return Promise.resolve(makeServiceError(code,message));
    const failed=err=>{
      if(!hostStep || stats.disposed)return;
      const failedSample=serviceSample(ACTIVATION_FAILURE);
      failedSample.str(err?.name);
      failedSample.str(err?.message||err||'service error');
      const reason=observeFacts(failedSample);
      const reply=makeServiceError(reason.s(),reason.s());
      reason.end();
      return reply;
    };
    try{
      const result=clipboard
        ? (target===1?hostEnv.clipboard:navigator.clipboard).writeText(String(arg?.text??''))
        : (target===1?hostEnv:window).print();
      return Promise.resolve(result).then(()=>makeServiceOk(code),failed);
    }catch(err){return Promise.resolve(failed(err));}
  }
