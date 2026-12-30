  function captureInput(lid,flags,t){
    const select=t?.tagName==='SELECT';
    const kind=select?'SELECT':t?.type;
    const value=t&&'value' in t?String(t.value??''):'';
    const number=kind==='range'?snapRangeValue(t,value):kind==='number'?Number(value):NaN;
    const options=select?Array.from(t.selectedOptions||[]):[];
    const w=new BW();
    w.u8(DOM_INPUT);
    w.u8(flags);
    w.str(kind);
    w.u8(value!=='');
    w.f64(number);
    w.u8(!!t?.multiple);
    w.u32(options.length);
    for(const o of options)w.u8(o.disabled||!!o.closest?.('optgroup[disabled]'));
    const r=observeFacts(w),json=r.b(),correct=r.b();
    const keys=Array.from({length:r.u()},()=>{
      const o=options[r.u()];
      return o._optKey!==undefined?o._optKey:o.value;
    });
    r.end();
    if(correct && value!==String(number))t.value=String(number);
    if(json)return domJson(lid,JSON.stringify(select?keys:number));
    if(select)return domInput(lid,keys.length?String(keys[0]):'',false,null);
    return domInput(lid,correct?String(number):value,correct?false:t&&t.checked,number);
  }

  function encodeDomEvent(lid, ev, flags, e) {
    const t=e.target,mods=modifierBits(e),kind=flags>>>8;
    if (kind===1) return captureInput(lid, flags, t);
    if (kind===2) {
      return domKey(lid, e.key || '', e.code || '', mods, e.repeat, e.isComposing,
                    t && 'value' in t ? t.value : '', e.timeStamp || 0);
    }
    if (kind===3) {
      return domPointer(lid, mods, e.clientX || 0, e.clientY || 0, e.button || 0,
                        e.buttons || 0, e.pointerId || 0);
    }
    if (kind===4) {
      const open = e.newState ? e.newState === 'open' : Boolean(t && (t.open || (t.matches && t.matches(':popover-open'))));
      return domToggle(lid, open);
    }
    if (kind===5) return domCancel(lid, e && e.detail && e.detail.reason ? String(e.detail.reason) : 'escape');
    return domNone(lid, mods);
  }
