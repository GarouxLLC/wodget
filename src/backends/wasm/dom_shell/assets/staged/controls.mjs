
  function controlSample(kind){
    const w=new BW(128);
    w.u8(CONTROL);
    w.u8(kind);
    return w;
  }

  function serviceSample(kind){
    const w=new BW(128);
    w.u8(SERVICE);
    w.u8(kind);
    return w;
  }

  function observeFacts(w){
    const payload=w.out();
    const r=hostStep.request(OBSERVE,payload.length,(_,a,p)=>a.set(payload,p));
    guard(r.tag===WORK);
    return r;
  }

  function snapRangeValue(el,raw){
    const w=controlSample(CONTROL_RANGE);
    w.str(el._rangePlan);
    w.f64(Number(raw));
    for(const s of [el.min,el.max,el.step])w.f64(s===''?NaN:Number(s));
    w.u8(el.step==='any');
    const r=observeFacts(w);
    const format=r.b();
    const bytes=r.take(8);
    const n=new DataView(bytes.buffer,bytes.byteOffset,8).getFloat64(0,true);
    r.end();
    return format?Number(n.toPrecision(12)):n;
  }

  function syncSelectValue(el,value){
    el._pv=value;
    const options=Array.from(el.options||[]);
    const w=controlSample(CONTROL_SELECT);
    w.u8(el.multiple);
    w.u8(el.required);
    w.str(value);
    for(const option of options)w.str(option._optKey!==undefined?option._optKey:option.value);
    const r=observeFacts(w);
    const selected=r.take(options.length).slice();
    const clear=r.b(),missing=r.b(),invalid=r.b();
    r.end();
    for(let i=0;i<options.length;i++)options[i].selected=Boolean(selected[i]);
    if(clear)el.selectedIndex=-1;
    el.dataset.selectionMissing=String(missing);
    el.setCustomValidity?.(invalid?'selection_missing':'');
  }

  function nativeFormValidation(form){
    const elements=Array.from(form.elements||[]);
    const w=controlSample(CONTROL_FORM);
    for(const [index,el] of elements.entries()){
      if(!el.isConnected || !form.contains(el) || el.form!==form || el.matches?.(':disabled'))continue;
      const v=el.validity;
      let flags=(el._comp?1:0)|(el._invalidDraft?2:0)|(el.willValidate?4:0)|(v && !v.valid?8:0);
      for(let i=0;i<VALIDITY_FLAGS.length;i++)if(v?.[VALIDITY_FLAGS[i]])flags|=16<<i;
      w.u32(index);
      w.u32(flags);
      w.u32(typeof el.value==='string'?el.value.length:0);
      w.i32(el.minLength??-1);
    }
    const r=observeFacts(w);
    const issues=Array.from({length:r.u()},()=>({index:r.u(),code:r.s()}));
    r.end();
    const first=issues.map(i=>elements[i.index]).find(el=>typeof el.focus==='function')??null;
    return {issues,first};
  }

  function checkControlValidity(el){
    if(!el || (el.tagName!=='INPUT' && el.tagName!=='TEXTAREA'))return true;
    const w=controlSample(CONTROL_DRAFT);
    w.str(el.type);
    w.i32(el.maxLength);
    w.u8(el.validity?.badInput);
    w.u8(Number.isFinite(el.valueAsNumber));
    w.str(el.value);
    const r=observeFacts(w);
    const valid=r.b();
    r.end();
    return valid;
  }
