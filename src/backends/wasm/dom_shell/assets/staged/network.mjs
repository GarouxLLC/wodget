
  const ruleHeaders=new Map();
  const completionTags=['ok','failed','end'];

  function routeTable(step){
    const declarations=routes.map(r=>({
      slot:r.slot,operations:r.operations,kind:r.kind,transport:r.transport,
      local_only:r.local_only,stream_limits:r.stream_limits,response_bytes:r.response_bytes,
      max_response_headers:r.max_response_headers,neutral_responses:r.neutral_responses,
      wire_version:r.wire_plan?.schema_version,wire_bytes:r.wire_plan?.response_bytes,
      responses:r.wire_plan?.responses
    }));
    const approved=(config.capabilities?.approved??[]).map(({binding,operations,trust})=>({binding,operations,trust}));
    const links=Object.entries(config.op_to_slot||{}).map(([op,slot])=>{
      const binding=config.op_to_binding?.[op];
      const provider=capabilities[op] || (binding?capabilities[binding]:null);
      return {op,slot,binding,cap:provider?(provider.kind||'unknown'):''};
    });
    const w=new BW(256);
    w.str(JSON.stringify({routes:declarations,approved,links}));
    const bytes=w.out();
    const r=step.request(NETWORK_PLAN,bytes.length,(_,a,p)=>a.set(bytes,p));
    guard(r.tag===WORK);
    for(let i=r.u();i;i--){
      const slot=r.u(),kind=r.y(),complete=r.b(),limited=r.b(),bound=r.u(),maxHeaders=r.u();
      const hashBody=r.b(),headers=new Map();
      for(let j=r.u();j;j--)headers.set(r.s(),r.s());
      ruleHeaders.set(slot,{kind,complete,max:limited?bound:null,maxHeaders,hashBody,headers});
    }
    const result=r.take(r.bytes.length-r.pos).slice();
    r.end();
    return result;
  }

  function getRouteResponseLimit(route){return ruleHeaders.get(route.slot).max;}
  function getRouteMaxResponseHeaders(route){return ruleHeaders.get(route.slot).maxHeaders;}
  function hasCompleteNeutralResponse(route){return ruleHeaders.get(route.slot).complete;}

  function classifyException(trusted,receipt,code,message){
    const w=new BW(128);
    w.u8(REQUEST_EXCEPTION);
    w.u8(trusted);
    w.u8(receipt);
    w.str(code);
    w.str(message);
    const r=observeFacts(w);
    const result=r.s();
    r.end();
    return result;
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
      const r=observeHostResponse(hostStep,ef.id,event,attempt,bytes);
      if(r.tag===STALE)return null;
      guard(r.tag===WORK);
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

  function checkReader(stop){
    if(!stop)return;
    const message=['','RESPONSE_BUDGET_EXCEEDED','STREAM_STAGING_EXCEEDED','STREAM_CHUNKS_EXCEEDED',
      'STREAM_ITEMS_EXCEEDED','INVALID_UTF8_RESPONSE','invalid reader state'][stop];
    throw Object.assign(Error(message),{code:stop<5?'budget':'protocol'});
  }

  function deliverStreamItem(call,text){
    if(!call.live())return false;
    if(brokerDeliver(call.opened,[{tag:0}]).obs.t!==6)
      return stopRequest(call,'denied','broker Deliver denied',true);
    stats.streamItems++;
    if(!deliverJson(call.ef.id,text))return stopRequest(call,'protocol','stream delivery failed');
    return true;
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
