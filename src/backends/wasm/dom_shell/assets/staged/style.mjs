
  function resolveAssetUrl(symbol){
    if(!symbol||!Object.hasOwn(config.assets||{},symbol))return null;
    const path=config.assets?.[symbol]?.path;
    if(typeof path!=='string')return null;
    let url;
    try{url=new URL(path,assetBase);}catch{return null;}
    const w=new BW();
    w.u8(ASSET);
    w.str(path);
    w.str(url.protocol);
    w.u8(!!(url.username||url.password));
    w.str(url.origin);
    w.u32(allowedImageOrigins.size);
    for(const origin of allowedImageOrigins)w.str(origin);
    const r=observeFacts(w),allowed=r.b();
    r.end();
    return allowed?url.href:null;
  }

  function applyInlineStyle(el,cssText){
    const w=new BW();
    w.u8(STYLE);
    w.str(cssText);
    const r=observeFacts(w);
    const pairs=Array.from({length:r.u()},()=>[r.s(),r.s()]);
    r.end();
    const next=new Set();
    for(const [name,value] of pairs){
      el.style.setProperty(name,value);
      next.add(name);
    }
    for(const name of el._styleProps||[])if(!next.has(name))el.style.removeProperty(name);
    el._styleProps=next;
  }

