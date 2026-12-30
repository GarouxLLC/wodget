
  viewFactories.push(mountTimedView);
  function timedNumber(r){
    const a=r.take(8);
    return new DataView(a.buffer,a.byteOffset,8).getFloat64(0,true);
  }
  function mountTimedView(el,adapter,cfg,getLid,dispatchJsonEvent){
    const emit=value=>dispatchJsonEvent(getLid(),value);
    if(adapter==='timer_countdown'){
      let handle=null,state=null;
      const clear=()=>{if(handle!==null)clearTimeout(handle);handle=null;};
      return {
        update(v){
          const now=performance.now();
          const w=serviceSample(COUNTDOWN);
          w.u8(Boolean(state && state.token===v.token && state.ms===v.milliseconds));
          w.u8(state?.paused);
          w.u8(state?.fired);
          w.u8(v.paused);
          w.f64(state?.remaining);
          w.f64(now-state?.at);
          w.f64(v.milliseconds);
          const r=observeFacts(w);
          const remaining=timedNumber(r),fired=r.b(),delay=timedNumber(r);
          r.end();
          clear();
          const next={token:v.token,ms:v.milliseconds,paused:v.paused,remaining,fired,at:now};
          state=next;
          if(delay>=0)handle=setTimeout(()=>{
            if(next!==state)return;
            handle=null;
            next.remaining=0;
            next.fired=true;
            emit({token:next.token});
          },delay);
        },
        dispose(){state=null;clear();}
      };
    }
    if(adapter==='timer_once'){
      let handle=null,last=null;
      return {
        update(v){
          if(!v)return;
          const w=serviceSample(ONCE_DELAY);
          w.u8(v.token===last);
          w.f64(v.milliseconds);
          const r=observeFacts(w),delay=timedNumber(r);
          r.end();
          if(delay<0)return;
          if(handle!==null)clearTimeout(handle);
          last=v.token;
          const ticket=setTimeout(()=>{
            if(handle!==ticket)return;
            handle=null;
            emit({});
          },delay);
          handle=ticket;
        },
        dispose(){if(handle!==null)clearTimeout(handle);handle=null;}
      };
    }
    if(adapter==='shortcut'){
      let enabled=false;
      const chord=(cfg?.alt?1:0)|(cfg?.ctrl?2:0)|(cfg?.shift?4:0)|(cfg?.meta?8:0);
      const key=cfg?.key||'';
      const onKey=e=>{
        if(!cfg || !enabled || stats.disposed)return;
        const editing=e.target?.closest?.('input,textarea,select,[contenteditable]');
        const w=serviceSample(SHORTCUT);
        w.u8(1|(e.defaultPrevented?2:0)|(e.repeat?4:0)|(e.isComposing?8:0)|(editing?16:0));
        w.u8(chord);
        w.u8(modifierBits(e));
        w.str(key);
        w.str(e.key);
        const r=observeFacts(w),accepted=r.b();
        r.end();
        if(accepted){e.preventDefault();stats.syncPreventCount++;emit({});}
      };
      document.addEventListener('keydown',onKey);
      return {update(v){enabled=Boolean(v?.enabled);},dispose(){document.removeEventListener('keydown',onKey);}};
    }
    if(adapter==='relative_clock'){
      let handle=null;
      return {
        update(v){
          if(handle!==null)clearInterval(handle);
          const w=serviceSample(CLOCK_INTERVAL);
          w.f64(v?.interval_ms);
          const r=observeFacts(w),delay=timedNumber(r);
          r.end();
          const tick=()=>{if(handle!==null)emit({now:Math.floor(Date.now()/1000)});};
          queueMicrotask(tick);
          handle=setInterval(tick,delay);
        },
        dispose(){if(handle!==null)clearInterval(handle);handle=null;}
      };
    }
    if(adapter==='visibility'){
      let observer=null,current=null;
      const stop=()=>{observer?.disconnect();observer=null;};
      return {
        update(v){
          if(current && current.enabled===v?.enabled && current.threshold===v?.threshold)return;
          stop();
          current=v;
          const threshold=Number(v?.threshold);
          const w=serviceSample(VISIBILITY);
          w.u8(v?.enabled);
          w.f64(threshold);
          const r=observeFacts(w),start=r.b();
          r.end();
          if(!start)return;
          let last=2;
          const next=new IntersectionObserver(entries=>{
            if(observer!==next || stats.disposed)return;
            const batch=serviceSample(INTERSECTION);
            batch.f64(threshold);
            batch.u8(last);
            for(const entry of entries){
              batch.u8(entry.isIntersecting);
              batch.f64(entry.intersectionRatio);
            }
            const reply=observeFacts(batch);
            const changes=reply.take(reply.bytes.length-reply.pos).slice();
            reply.end();
            for(const value of changes){
              if(observer!==next)return;
              last=value;
              emit({visible:Boolean(value)});
            }
          },{threshold});
          observer=next;
          next.observe(el);
        },
        dispose:stop
      };
    }
  }
