
  const ruleHeaders=new Map();
  const completionTags=['ok','failed','end'];
  const verdicts=['applied','not_applied','indeterminate'];
  function registerEvaluators(w){
    const declared=routes.filter(hasNeutralEvaluator);
    w.u32(declared.length);
    for(const route of declared){
      const table=new BW(256),headers=new Map();
      const kind=['query','mutation','stream'].indexOf(route.kind);
      guard(kind>=0 && !ruleHeaders.has(route.slot));
      table.u8(kind);
      table.u32(route.neutral_responses.length);
      for(const rule of route.neutral_responses){
        const verdict=verdicts.indexOf(rule.verdict);
        const c=rule.completion,tag=completionTags.indexOf(c?.tag);
        guard(verdict>=0 && tag>=0 && Number.isInteger(rule.status) && rule.status>=0 && rule.status<65536);
        const hash=rule.body_sha256;
        guard(hash==null || typeof hash==='string');
        table.u32(rule.status);table.u8(hash==null?0:1);table.str((hash??'').toLowerCase());
        const pairs=Object.entries(rule.headers||{});
        table.u32(pairs.length);
        for(const [name,value] of pairs){
          const key=name.toLowerCase();
          guard(key!=='set-cookie' && typeof value==='string');
          headers.set(key,name);
          table.str(key);table.str(value);
        }
        guard((c.variant==null || typeof c.variant==='string') && (c.code==null || typeof c.code==='string'));
        table.u8(verdict);table.u8(tag);table.u8(c.variant?1:0);
        table.str(c.variant??'');table.str(c.code??'');
      }
      const hashBody=route.neutral_responses.some(r=>typeof r.body_sha256==='string');
      ruleHeaders.set(route.slot,{headers,kind,hashBody});
      w.u32(route.slot);w.bytes(table.out());
    }
  }

  function completionFact(kind,value){
    if(kind==='failed')return typeof value==='string'?value:'';
    if(kind!=='ok')return '';
    if(typeof value==='string')try{value=JSON.parse(value);}catch{return '';}
    return typeof value?.tag==='string'?value.tag:'';
  }

  function responseStep(ef,event,attempt,bytes){
    if(!hostStep || stats.disposed)throw Error('EFFECT_CANCELLED');
    try{
      const [reply,r]=hostStep.response(ef.id,event,attempt,bytes);
      if(reply===STALE)return null;
      guard(reply===WORK);
      return r;
    }catch(err){hostFrameFault(null,err);throw err;}
  }

  function evaluateNeutralStreamStart(route,resp,ef){
    const observed=collectObservedNeutralHeaders(resp.headers,ruleHeaders.get(route.slot).headers);
    const w=new BW(64);
    w.u32(resp.status);w.u32(observed.length);
    for(const [key,v] of observed){w.str(key);w.str(v);}
    const r=responseStep(ef,HOST_STREAM_START,1,w.out());
    if(!r)return {matched:false,reason:'EFFECT_CANCELLED'};
    const matched=r.b(),count=r.u();
    r.end();
    return {matched,reason:`neutral stream response (HTTP ${resp.status}) matched ${count} approved evaluator rules`};
  }

  async function decideResponse(ef,route,resp,rawBytes,kind=null,payload=null,attempt=1){
    const meta=ruleHeaders.get(route.slot);
    const status=Number(resp.status),present=kind!==null;
    const tag=present?completionTags.indexOf(kind):0;
    guard(Number.isInteger(status) && status>=0 && status<=65535 && tag>=0);
    const bodyHash=meta.hashBody?await sha256Hex(rawBytes):null;
    if(!hostStep || stats.disposed)return null;
    const observed=collectObservedNeutralHeaders(resp.headers,meta.headers);
    const w=new BW(128);
    w.u32(0);
    w.u32(status);w.u8(bodyHash==null?0:1);w.str((bodyHash??'').toLowerCase());
    w.u32(observed.length);
    for(const [key,v] of observed){w.str(key);w.str(v);}
    w.u8(present?1:0);w.u8(tag);w.str(completionFact(kind,payload));
    w.u8(meta.kind);w.u8(1);w.u8(0);w.u8(0);
    const r=responseStep(ef,HOST_EVALUATE,attempt,w.out());
    if(!r)return null;
    const action=r.y(),refused=r.b(),index=r.u(),code=r.s();
    r.end();
    switch(action){
      case RESPONSE_MISMATCH:
        return {error:{code:'protocol',message:neutralMismatchReason(index,status,present,kind)}};
      case RESPONSE_UNKNOWN:
        return {error:{code:'unknown_completion',message:'neutral evaluator verdict indeterminate'}};
      case RESPONSE_VALUE:case RESPONSE_FAILED:case RESPONSE_END:
        return {kind:completionTags[action],refused,attempt,code,rule:route.neutral_responses[index]};
      default:throw Error('invalid broker response decision');
    }
  }

  function confirmResponse(ef,receipt,kind,payload){
    if(!receipt || receipt.error)return false;
    const w=new BW(64);
    w.u8(completionTags.indexOf(kind));
    w.str(completionFact(kind,payload));
    const r=responseStep(ef,HOST_MATCH,receipt.attempt,w.out());
    if(!r)return false;
    const valid=r.b();
    r.end();
    return valid;
  }

  function routeTable(){
    const w=new BW(256);
    registerEvaluators(w);
    const entries=Object.entries(config.op_to_slot||{});
    w.u32(entries.length);
    for(const [op,slot] of entries){
      const route=routes[slot],binding=config.op_to_binding?.[op];
      guard(route?.slot===slot && route.operations.includes(op));
      const approval=config.capabilities?.approved?.find(c=>
        (binding && c.binding===binding) || c.operations?.includes(op));
      const trust=approval?.trust??'direct_broker';
      let driver=['direct_broker','confined_wasm','trusted_host'].indexOf(trust);
      // A direct route can be served by an injected capability. Register
      // its actual driver so each attempt uses the right lifecycle.
      const cap=capabilities[op] || (binding?capabilities[binding]:null);
      if(driver===0 && cap)driver=cap.kind==='wasm'?1:cap.kind==='js'?2:-1;
      const kind=['query','mutation','stream'].indexOf(route.kind);
      if(driver<0)driver=DRIVER_DENIED;
      guard(kind>=0);
      w.str(op);w.u32(slot);w.u8(kind);w.u8(driver);
      const limit=route.stream_limits||{};
      const max=getRouteResponseLimit(route);
      const bound=limit.max_bytes?Math.min(max??limit.max_bytes,limit.max_bytes):max;
      for(const n of [bound,limit.staging_bytes,limit.max_chunk_bytes,limit.max_chunks,limit.max_items]){
        guard(n==null || (Number.isInteger(n) && n>=0 && n<=0xffffffff));
        w.u32(n??0);
      }
    }
    return w.out();
  }

  function bodyObservation(id,bytes,eof){
    if(bytes.length>maxHostFrame)throw Object.assign(Error('STREAM_STAGING_EXCEEDED'),{code:'budget'});
    const [tag,r]=hostStep.body(id,eof,bytes);
    guard(tag===WORK);
    const stop=r.y(),count=r.u(),lines=[];
    guard(stop<=6 && count<=bytes.length+1);
    for(let i=0;i<count;i++)lines.push(r.s());
    r.end();
    // The next actor delivery can reenter the broker. Decode all lines first.
    return {stop,lines};
  }

  async function readDirectStream(ef,ctrl,opened,resp,remainingBodyBytes,rawStreamChunks){
    const reader=resp.body?.getReader?.();
    let total=0,finished=false,buffered=false;
    try{
      while(isEffectLive(ef.id,ctrl)){
        const {done,value}=reader?await reader.read():buffered?{done:true}:
          {done:false,value:new Uint8Array(await resp.arrayBuffer())};
        buffered=true;
        if(!isEffectLive(ef.id,ctrl))break;
        if(!done && value==null)continue;
        const bytes=done?new Uint8Array():value instanceof Uint8Array?value:new Uint8Array(value);
        total+=bytes.length;
        if(remainingBodyBytes!==null && total>remainingBodyBytes)throw Error('RESPONSE_BUDGET_EXCEEDED');
        const {lines,stop}=bodyObservation(ef.id,bytes,done);
        if(rawStreamChunks && bytes.length)rawStreamChunks.push(bytes.slice());
        for(const line of lines){
          if(!isEffectLive(ef.id,ctrl))return null;
          if(brokerDeliver(opened,[{tag:0}]).obs.t!==6){
            stats.blockedAttacks++;
            cancelBrokerEffect(ef.id);
            deliverError(ef.id,'denied','broker Deliver denied');
            return null;
          }
          stats.streamItems++;
          if(!deliverJson(ef.id,line))throw Object.assign(Error('stream delivery failed'),{code:'protocol'});
        }
        if(stop){
          const message=['','RESPONSE_BUDGET_EXCEEDED','STREAM_STAGING_EXCEEDED','STREAM_CHUNKS_EXCEEDED',
            'STREAM_ITEMS_EXCEEDED','INVALID_UTF8_RESPONSE','invalid reader state'][stop];
          throw Object.assign(Error(message),{code:stop<5?'budget':'protocol'});
        }
        if(done){finished=true;return total;}
      }
      return null;
    }finally{
      if(!finished && reader)try{await reader.cancel();}catch{}
      if(reader)try{reader.releaseLock();}catch{}
    }
  }

  async function startTransport(ef){
    const {id,op,routeSlot,driver}=ef;
    const route=routes[routeSlot],binding=config.op_to_binding?.[op];
    const cap=capabilities[op] || (binding?capabilities[binding]:null);
    const ctrl=new AbortController();
    ef.send=()=>hostTarget(id,HOST_SEND)?.attempt;
    ef.refused=attempt=>hostTarget(id,HOST_REFUSED,attempt);
    inFlightCtrl.set(id,ctrl);
    try{
      if(!hostTarget(id,HOST_LIVE))return;
      if(cap?.kind==='wasm' && driver===1 && typeof runWasmCapability==='function'){
        await runWasmCapability(ef,binding,cap,route,ctrl);
      }else if(cap?.kind==='js' && driver===2 && typeof runJsCapability==='function'){
        await runJsCapability(ef,binding,cap,route,ctrl);
      }else if(!cap && driver===0){
        await runDirectBrokerFetch(ef,route,ctrl);
      }else{
        stats.blockedAttacks++;
        deliverError(id,'denied','capability unavailable or incompatible with route');
      }
    }catch(err){
      cancelBrokerEffect(id);
      deliverError(id,'unavailable',String(err));
    }finally{
      inFlightCtrl.delete(id);
      if(typeof settleFallbackRecoveryIfIdle==='function')settleFallbackRecoveryIfIdle();
    }
  }

  function deliverTaggedJson(id,variant,text){
    return deliverHost(id,HOST_VALUE,String(variant??''),typeof text==='string'?text:JSON.stringify(text),true);
  }

  function completeStream(id){
    const target=hostTarget(id,HOST_COMPLETE);
    if(target)executeActorDelivery(target.slot,PREPARE_EFFECT,target.cursor,'actor_stream_complete',target.local);
  }
