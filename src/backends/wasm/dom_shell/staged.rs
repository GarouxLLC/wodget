//! Isolated staged CSR execution. The shared loader and actual browser
//! primitives remain in core.rs until the previous emitter is retired.

pub(super) const SESSION: &str = r#"
  let hostStep=null, frameActive=false, maxHostFrame=0, maxHostCommands=0;
  const hostMetrics={calls:0,copied:0};
  const observations=[];
  // Nested native input is queued until acknowledgement, so this belongs
  // exclusively to the active frame and can be cleared at either exit.
  const frameSync=new Map();
  let interrupted=false, drainingObservations=false;

  // Synchronous focus changes can occur during a DOM removal. Snapshot
  // only noncancelable focus observations, never the live event.
  function deferObservation(actor,key,lid,within,event,name,flags){
    if(!frameActive)return false;
    const slot=actorSlots[actor];
    if(observations.length===256 || !lid ||
        (within===null && (event.cancelable || !['focus','blur','focusin','focusout'].includes(name)))){
      interrupted=true;
      return true;
    }
    const bytes=within===null?encodeDomEvent(lid,name,flags,event):null;
    observations.push({slot,key,lid,within,bytes,owner:slot.binding,listener:slot.listeners.get(key)});
    return true;
  }

  function drainObservations(){
    if(drainingObservations)return;
    drainingObservations=true;
    try{
      for(let i=0;i<observations.length && !stats.disposed;i++){
        const {slot,key,lid,within,bytes,owner,listener}=observations[i];
        if(!listener || slot.faulted || slot.binding!==owner || slot.listeners.get(key)!==listener)continue;
        if(!bytes){dispatchJsonEventForActor(slot.idx,lid,{within});continue;}
        try{
          const res=callWasm(slot.ex,'actor','actor_dispatch_event',bytes);
          stats.eventCount++;
          if(res.rc>=0)applyFrame(res.out,null,false,slot.idx);
        }catch(err){hostFrameFault(slot,err);}
      }
    }finally{
      observations.length=0;
      drainingObservations=false;
    }
  }

  function newFrameState(){ return { binding:null, turn:1n, resources:new Set() }; }

  function classifyReplayHostAdapter(adapter){
    return adapter==='history_watch'?1:adapter==='session_info'?2:0;
  }

  function registerFrameSlots(bytes){
    if(config.host_abi_version!==ABI || hostStep)throw Error('HOST_ABI_MISMATCH');
    const step=new HostChannel(brokerEx,hostMetrics);
    guard(!relayEnabled || relaySessionReady);
    const flags=confirmReplay?STRICT:0;
    const [tag,r]=networkEnabled?step.bind(bytes,flags|4,relayNames(),routeTable()):
      relayEnabled?step.bind(bytes,flags|3,relayNames()):step.bind(bytes,flags|2);
    guard(tag===BOUND && r.u()===actorSlots.length);
    for(const slot of actorSlots){
      const owner=r.take(20).slice();
      guard(new DataView(owner.buffer).getUint32(8,true)===slot.idx);
      slot.binding=owner;
    }
    maxHostFrame=r.u();
    maxHostCommands=r.u();
    r.end();
    hostStep=step;
    return {rc:1};
  }

  function clearFrameState(slot){
    const owner=slot.binding;
    slot.binding=null;
    if(!owner || !hostStep)return;
    try{
      const [tag,r]=hostStep.retire(owner);
      if(tag===CLEANUP){
        guard(r.y()===1);
        for(const byte of owner)guard(r.y()===byte);
      }else guard(tag===STALE);
      r.end();
    }catch(err){
      // The slot is already fenced. Stop its siblings before continuing
      // local view, timer and reader cleanup in isolateActorFault.
      hostFrameFault(null,err);
    }
  }

  function disposeFrameSession(){
    observations.length=0;
    const step=hostStep;
    hostStep=null;
    if(step)step.dispose();
  }

  function canClearFaultRoot(root,actor){
    if(!isActiveActorRoot(root) || subtreeHasForeignActor(root,actor))return false;
    // A setter can move the entire root inside another actor. Walking
    // upward from one of its children would stop at the inner root.
    return root===rootEl || nodeActorIdx(root.parentNode)<0;
  }

  function ownsFaultRoots(slot){
    // Only walk the live handles on a fault. A moved node may no longer
    // be under any of the original roots, so checking roots alone misses it.
    for(const root of actorRoots.get(slot.idx)||[]){
      if(!canClearFaultRoot(root,slot.idx))return false;
    }
    for(const node of slot.nodes.values()){
      if((node.isConnected || rootEl.contains(node)) && !canMutateActorNode(node,slot.idx))return false;
    }
    return true;
  }

  function quarantineActor(slot,err){
    isolateActorFault(slot.idx,'frame',String(err.message||err));
    try{
      for(const el of actorRoots.get(slot.idx)||[]){
        if(!canClearFaultRoot(el,slot.idx))continue;
        if(el._slotId)el.replaceChildren();
        else el.remove();
      }
    }finally{
      actorRoots.delete(slot.idx);
      slot.nodes.clear();
    }
  }

  function hostFrameFault(slot,err){
    if(slot && hostStep){
      try{
        if(ownsFaultRoots(slot))return quarantineActor(slot,err);
      }catch(failure){err=failure;}
    }
    // A lost acknowledgement or ambiguous live ownership fences the
    // entire session before any disposal callback can reenter it.
    const step=hostStep;
    hostStep=null;
    try{if(step)step.dispose();}catch{}
    for(const other of actorSlots){
      try{quarantineActor(other,err);}catch(failure){recordError('quarantine',String(failure));}
    }
  }
"#;

pub(super) const NETWORK: &str = r#"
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
"#;

pub(super) const EFFECTS: &str = r#"
  function releaseResource(slot,id,cancel=false){
    slot.resources.delete(id);
    if(hostStep)hostStep.release(id);
    if(cancel){
      cancelBrokerEffect(id);
      const ctrl=inFlightCtrl.get(id);
      inFlightCtrl.delete(id);
      if(ctrl)ctrl.abort();
    }
    if(typeof historyWatchers!=='undefined')historyWatchers.delete(id);
    clearTimeout(timers.get(id));
    timers.delete(id);
  }

  function clearActorEffects(actorIdx){
    const slot=actorSlots[actorIdx];
    if(slot)for(const id of slot.resources)releaseResource(slot,id,true);
  }

  function clearAllEffects(){
    for(const slot of actorSlots)clearActorEffects(slot.idx);
  }

  function effectStats(disposed){
    let n=0;
    if(!disposed && hostStep){
      const [tag,r]=hostStep.counts();
      guard(tag===WORK);
      n=r.u();
      r.end();
    }
    const live=disposed?0:actorSlots.reduce((sum,s)=>sum+s.resources.size,0);
    return {activeEffectMappings:n,localToShellMappings:n,persistentEffectMappings:n,
      terminalEffectMappings:Math.max(0,n-live),orphanedLocalMappings:Math.max(0,live-n)};
  }

  function fireTimer(slot,id){
    if(!slot.faulted && slot.resources.has(id))deliverHost(id,OBSERVE_TIMER,'null');
  }

  function hostTarget(id,event,serial=0){
    if(!hostStep || stats.disposed)return null;
    try{
      const [tag,r]=hostStep.hostResult(id,event,serial);
      if(tag===STALE)return null;
      const owner=r.take(20),local=r.u();
      const deliver=event===OBSERVE_TIMER || event===HOST_FAILURE || event===HOST_VALUE || event===HOST_COMPLETE;
      const cursor=deliver?r.wide():0n;
      const persistent=event!==OBSERVE_TIMER && r.b();
      const ambiguous=event===HOST_FAILURE && r.b();
      const attempt=event===HOST_SEND?r.u():0;
      r.end();
      const slot=actorSlots[new DataView(owner.buffer,owner.byteOffset).getUint32(8,true)];
      guard(tag===WORK && slot.binding.every((value,i)=>owner[i]===value) && slot.resources.has(id));
      if(deliver){
        guard(cursor!==0n);
        if(!persistent)releaseResource(slot,id);
      }
      return {slot,local,persistent,ambiguous,attempt,cursor};
    }catch(err){hostFrameFault(null,err);return null;}
  }

  function markShellEffectPersistent(id){
    guard(hostTarget(id,HOST_LIVE)?.persistent);
  }

  function deliverHost(id,event,value,message,tagged=false){
    const target=hostTarget(id,event);
    if(!target)return false;
    const {slot,local}=target;
    const error=event===HOST_FAILURE;
    if(error && target.ambiguous)value='unknown_completion';
    if(error)recordError(value,message);
    try{
      const w=new BW(128);
      w.u32(local);
      w.str(value);
      if(error||tagged)w.str(message);
      const fn=error?'actor_deliver_error':tagged?'actor_deliver_tagged_response':'actor_deliver_response';
      return executeActorDelivery(slot,PREPARE_EFFECT,target.cursor,fn,w.out());
    }catch(err){hostFrameFault(slot,err);return false;}
  }

  function deliverJson(id,val){
    return deliverHost(id,HOST_VALUE,typeof val==='string'?val:JSON.stringify(val));
  }
  function deliverError(id,code,message){return deliverHost(id,HOST_FAILURE,code,message);}

  function reserveResources(slot,effects){
    // Reserve handles before any hook can reenter and cancel them.
    for(const [kind,id] of effects){
      if(kind===2)releaseResource(slot,id,true);
      else {hostStep.reserve(id);slot.resources.add(id);}
    }
  }

  function startResources(slot,effects,triggerEvent){
    for(const [kind,id,arg,body,routeSlot,opKind,driver] of effects){
      if(kind===2 || !slot.resources.has(id))continue;
      if(kind===4){
        void startTransport({id,actor:slot.idx,op:arg,body,routeSlot,opKind,driver});
      }else if(kind===1 || kind===5){
        if(!brokerAdmitHostOp(slot.idx,arg) || !Object.hasOwn(config.host_ops,arg)){
          stats.blockedAttacks++;
          deliverError(id,'denied','host operation denied for actor');
          continue;
        }
        if(kind===5){
          guard(config.host_ops[arg].adapter==='history_watch' && typeof historyWatchers!=='undefined');
          historyWatchers.set(id,{op:arg,cfg:config.host_ops[arg].configuration||{}});
          markShellEffectPersistent(id);
          continue;
        }
        runHostOp({id,actor:slot.idx,op:arg,body},config.host_ops[arg],triggerEvent)
          .catch(err=>deliverError(id,'unavailable',String(err)));
      }else{
        try{timers.set(id,setTimeout(()=>fireTimer(slot,id),arg));}
        catch(err){hostFrameFault(slot,err);throw err;}
      }
    }
  }

  function applyFrameForActor(actor,bytes,event,defer){
    return applyFrame(bytes,event,defer,actor);
  }
"#;

pub(super) const RELAYS: &str = r#"
  const relayCfg=config.relays;
  let relaySessionReady=false;
  const networkEnabled=typeof routeTable==='function' && config.routes.length>0;
  const relayEnabled=networkEnabled || typeof inspectHydration==='function' || Boolean(relayCfg?.declared_writes?.length || relayCfg?.declared_invalidations?.length);

  function relayNames(){
    const w=new BW(256);
    function dictionary(names){
      const entries=Object.entries(names||{});
      w.u32(entries.length);
      for(const [name,id] of entries){w.str(name);w.u32(id);}
    }
    dictionary(relayCfg.cap_ids);
    dictionary(relayCfg.store_ids);
    const fields=Object.entries(relayCfg.field_ids||{});
    w.u32(fields.length);
    for(const [store,names] of fields){w.str(store);dictionary(names);}
    dictionary(relayCfg.op_ids);
    dictionary(relayCfg.when_tag_ids);
    dictionary(relayCfg.query_ids);
    return w.out();
  }

  const emptyResources=Object.freeze([]);
  function readResources(work,limit){
    const count=work.u();
    if(!count)return emptyResources;
    const effects=[];
    guard(count<=limit);
    for(let i=0;i<count;i++){
      const kind=work.short(),len=work.u(),end=work.pos+len;
      guard(kind>=1 && kind<=5);
      if(kind===4){
        const id=work.u(),slot=work.u(),opKind=work.y(),driver=work.y();
        guard(networkEnabled && slot<routes.length && opKind<=2 && driver<=DRIVER_DENIED);
        effects.push([kind,id,work.s(),work.s(),slot,opKind,driver]);
      }else if(kind===1 || kind===5)effects.push([kind,work.u(),work.s(),work.s()]);
      else effects.push([kind,work.u(),kind===3?work.u():0]);
      guard(work.pos===end);
    }
    return effects;
  }

  function nextDelivery(cursor){
    const [tag,r]=hostStep.next(cursor);
    guard(tag===WORK);
    const writes=r.u(),invalidations=r.u();
    stats.relayStoreWrites+=writes;
    stats.relayQueueOps+=r.u();
    stats.relayInvalidations+=invalidations;
    stats.relaySlotLookups+=r.u();
    const next=r.wide();
    if(!next){r.end();return null;}
    const kind=r.y(),slot=actorSlots[r.u()];
    guard(slot && kind>=1 && kind<=5);
    const item={next,kind,slot};
    if(kind<=2)item.bytes=r.take(r.bytes.length-r.pos);
    if(kind===5){
      item.origin=r.wide();
      item.effects=readResources(r,65536);
    }
    r.end();
    return item;
  }

  function deliverRelay(slot,kind,cursor,bytes){
    const mode=kind===1?PREPARE_STORE:PREPARE_INVALIDATION;
    const fn=kind===1?'actor_deliver_store_update_batch':'actor_deliver_invalidation';
    executeActorDelivery(slot,mode,cursor,fn,bytes);
  }

  // Stream completion is the only scalar delivery. Capture the output
  // before any other call on the instance can invalidate the view.
  function streamResult(ex,local){
    const rc=ex.actor_stream_complete(local);
    const out=new Uint8Array(ex.memory.buffer,ex.actor_output_ptr()>>>0,ex.actor_output_len()>>>0).slice();
    return {rc,out};
  }

  function executeActorDelivery(slot,mode,cursor,fn,input){
    let res,failure;
    try{
      res=fn==='actor_stream_complete'?streamResult(slot.ex,input):callWasm(slot.ex,'actor',fn,input);
    }catch(err){failure=err;}
    try{
      return settleActorDelivery(slot,mode,cursor,fn,res,failure);
    }catch(err){hostFrameFault(null,err);return false;}
  }

  function settleActorDelivery(slot,mode,cursor,fn,res,failure){
    if(res && res.rc<0)recordError(fn,String(res.rc));
    if(!res || res.rc<0 || res.out.length===0){
      const outcome=!res?2:res.rc<0?1:0;
      const [tag,r]=hostStep.deliveryResult(mode,slot.binding,cursor,outcome);
      if(outcome){
        guard(tag===RETIRE);
        r.take(20);r.u();r.u();
        hostFrameFault(slot,failure||Error(fn+' rc='+res.rc));
      }else guard(tag===WORK);
      r.end();
      return outcome===0;
    }
    const prepared=hostStep.prepare(slot.binding,slot.turn,res.out,mode,cursor);
    try{applyFrame(res.out,null,false,slot.idx,prepared);}
    catch(err){if(!slot.faulted || !hostStep)throw err;return false;}
    return true;
  }

  function executeDeliveries(cursor,origin,event){
    while(cursor && !stats.disposed && hostStep){
      let item;
      try{item=nextDelivery(cursor);}
      catch(err){hostFrameFault(null,err);throw err;}
      if(!item)return;
      const {next,kind,slot,bytes,effects}=item;
      cursor=next;
      if(slot.faulted || !slot.binding)continue;
      if(kind===5){
        reserveResources(slot,effects);
        startResources(slot,effects,item.origin===origin?event:null);
      }else if(kind===3 || kind===4){
        stats.blockedAttacks++;
        if(kind===3)hostFrameFault(slot,new Error('relay_tx_denied'));
        else recordError('denied','relay invalidation denied');
      }else{
        try{deliverRelay(slot,kind,cursor,bytes);}
        catch(err){hostFrameFault(null,err);throw err;}
      }
    }
  }
"#;

pub(super) const APPLY: &str = r#"
  function stagedRoot(slot,[tag,id,actor,value,slotName]){
    const name=tag===0?value:slotName;
    guard(actor===slot.idx && actorNameMatchesManifest(actor,name));
    const old=slot.nodes.get(id);
    if(old){
      guard(hasActorRoot(actor,old) && isActiveActorRoot(old) && (tag===0 || old._slotId===value));
      return;
    }
    let el;
    if(tag===0){
      guard(!hasActorRoot(actor));
      el=document.createElement('div');
      rootEl.appendChild(el);
    }else{
      guard(SLOT_ID_RE.test(value) && slotOwners.get(value)===actor);
      el=hostSurfaceSlots.get(value)||layoutSlots.get(value);
      if(!el){
        guard(!hostSurfaceSlots.size);
        el=document.createElement('div');
        el.setAttribute('data-wodget-slot',value);
        rootEl.appendChild(el);
        layoutSlots.set(value,el);
      }
      guard(!el._isActorRoot && (el._actorIdx===undefined||el._actorIdx===actor) && !nestsWithAnyActorRoot(el));
      el._slotId=value;
    }
    el._actorIdx=actor;
    el._isActorRoot=true;
    el.dataset.actorRoot=name;
    el.dataset.compartment=name;
    if(config.profile==='web-uix-1')el.dataset.ifcActor=name;
    slot.nodes.set(id,el);
    addActorRoot(actor,el);
  }

  function createPatchNode(slot,[tag,id,value,svg]){
    guard(!slot.nodes.has(id));
    const el=tag===2 ? document.createTextNode(value) :
      svg ? document.createElementNS(SVG_NS,value) : document.createElement(value);
    el._actorIdx=slot.idx;
    el._pureActor=slot.idx;
    slot.nodes.set(id,el);
    if(tag===2)return;
    el._wid=id;
    if(!svg && value==='button')el.type='button';
    if(!svg && value==='form' && config.profile==='web-uix-1')el.noValidate=true;
    if(!svg && (value==='input'||value==='textarea'))stageOrAttachComposition(slot.idx,id,el);
  }

  function insertPatchNode(slot,parentId,childId,anchorId){
    const parent=slot.nodes.get(parentId),child=slot.nodes.get(childId);
    const before=anchorId?slot.nodes.get(anchorId):null;
    guard(parent && child && !child._isActorRoot && nodeActorIdx(parent)===slot.idx && nodeActorIdx(child)===slot.idx);
    guard(!anchorId || (before && before.parentNode===parent && nodeActorIdx(before)===slot.idx));
    guard(parent._isActorRoot ? canMutateActorNode(parent,slot.idx) : canMutatePatchNode(parent,slot.idx));
    guard(canMutatePatchNode(child,slot.idx));
    const fresh=child.parentNode===null && child._pureActor===slot.idx;
    if(!fresh)guard(!subtreeHasForeignActor(child,slot.idx));
    parent.insertBefore(child,before);
    if(!fresh){
      stampSubtreeActor(child,slot.idx);
      clearPureAncestors(parent);
    }else if(parent.isConnected||parent._pureActor!==slot.idx){
      delete child._pureActor;
    }
    if(parent.tagName==='SELECT' && parent._pv!==undefined)syncSelectValue(parent,parent._pv);
  }

  function removePatchNode(slot,el,id,releases){
    const {nodes,hostViews,nodeListeners,listeners}=slot;
    const expectedActorIdx=slot.idx;
    guard(!el._isActorRoot && releases[0]===id && !subtreeHasForeignActor(el,slot.idx));
    if(el.parentNode)guard(canMutateActorNode(el,slot.idx));
    for(const key of releases){
      const cur=nodes.get(key);
      guard(cur && nodeActorIdx(cur)===slot.idx && (cur===el||el.contains(cur)));
    }
    if(el.parentNode)el.parentNode.removeChild(el);
    let removedPopover=false;
    for(const curId of releases){
      const curNode = nodes.get(curId);
      const hv = hostViews.get(curId);
      if (hv) {
        try { hv.inst.dispose(); } catch {}
        hostViews.delete(curId);
      }
      if (deferredHostViewSyncs.length > 0) {
        for (let di = deferredHostViewSyncs.length - 1; di >= 0; di--) {
          const dhv = deferredHostViewSyncs[di];
          if (dhv[0] === curId && (expectedActorIdx === null || dhv[4] === expectedActorIdx)) {
            deferredHostViewSyncs.splice(di, 1);
          }
        }
      }
      const nListenerKeys = nodeListeners.get(curId);
      if (nListenerKeys) {
        for (const lKey of nListenerKeys) {
          const sep = lKey.indexOf(':');
          const evName = sep > 0 ? lKey.slice(sep + 1) : '';
          const rec = listeners.get(lKey);
          if (curNode && rec) removeDomListenerEntry(curNode, evName, rec);
          listeners.delete(lKey);
        }
        nodeListeners.delete(curId);
      }
      if (pendingListeners.size > 0 || pendingCompositionEls.size > 0 || pendingAuxBindings.size > 0) {
        clearPendingListenersForNode(expectedActorIdx, curId);
      }
      if (curNode) {
        detachCompositionListeners(curNode);
        if (curNode._routeClickFn) {
          try { curNode.removeEventListener('click', curNode._routeClickFn); } catch {}
          delete curNode._routeClickFn;
          delete curNode._routeClickBound;
        }
        if (curNode._externalClickFn) {
          try { curNode.removeEventListener('click', curNode._externalClickFn); } catch {}
          delete curNode._externalClickFn;
          delete curNode._externalClickBound;
        }
        if (openPopovers.delete(curNode)) removedPopover = true;
      }
      nodes.delete(curId);
    }
    if(removedPopover)syncPopoverDismissListeners();
  }

  function replacePatchListener(slot,el,id,ev,lid,flags){
    const key=id+':'+ev;
    const record=slot.listeners.get(key);
    if(record){
      removeDomListenerEntry(el,ev,record);
      slot.listeners.delete(key);
      const set=slot.nodeListeners.get(id);
      if(set){
        set.delete(key);
        if(!set.size)slot.nodeListeners.delete(id);
      }
    }
    const stagedKey=slot.idx+':'+key;
    pendingListeners.delete(stagedKey);
    if(lid && isHydrationGateBlocked()){
      pendingListeners.set(stagedKey,{actorIdx:slot.idx,id,ev,lid,flags,el,key});
    }else if(lid)installDomListener(slot.idx,id,ev,lid,flags,el);
  }

  function patchAttr(el,id,k,v,remove){
    if(remove){
      if(k==='style')clearInlineStyle(el);
      else if(k==='native:range')el._rangePlan=null;
      else if(k==='multiple'){el.multiple=false;el.removeAttribute(k);}
      else if(el.tagName==='IMG' && k==='src')syncImgSrc(el,null);
      else if(k==='href' && typeof syncExternalLink==='function'){
        el._rawExternalHref=null;
        el.removeAttribute(k);
        if(el.hasAttribute('data-external-op'))syncExternalLink(el);
      }else{
        el.removeAttribute(k);
        if(k==='data-external-op' && typeof syncExternalLink==='function')syncExternalLink(el);
      }
      return;
    }
    guard(!isReservedShellAttr(k,true));
    if(k==='native:range')el._rangePlan=parseRangePlan(v);
    else if(k.startsWith('native:'))return;
    else if(k==='style')applyInlineStyle(el,v);
    else if(el.tagName==='IMG' && k==='src' && config.assets && Object.prototype.hasOwnProperty.call(config.assets,v))syncImgSrc(el,v);
    else if(k==='indeterminate')el.indeterminate=v==='true';
    else if(k==='multiple'){
      el.multiple=v===''||v==='true'||v==='multiple';
      if(el.multiple)el.setAttribute(k,'');else el.removeAttribute(k);
    }else if(k==='href' && el.hasAttribute('data-external-op') && typeof syncExternalLink==='function'){
      el._rawExternalHref=v;
      syncExternalLink(el);
    }else{
      if(el.tagName==='OPTION' && k==='value')el._optKey=v;
      el.setAttribute(k,v);
      if((k==='data-drag-source'||k==='data-drag-target') && config.dom_shell_features?.has_drag)bindDrag(el,id);
      if((k==='data-route-op'||k==='data-route-arg') && typeof syncRouteHref==='function')syncRouteHref(el);
      if(k==='data-external-op' && typeof syncExternalLink==='function')syncExternalLink(el);
    }
  }

  function patchProperty(el,[kind,value]){
    if(kind!==0){guard(BOOL_PROPS[kind]);el[BOOL_PROPS[kind]]=value;return;}
    if(el.tagName==='SELECT')syncSelectValue(el,value);
    else if(!el._comp && el.value!==value){
      el.value=value;
      el._invalidDraft=false;
      stats.controlledInputWrites+=1;
    }
  }

  function activateNode(slot,el,[tag,id,open,modal,arg]){
    if(slot.nodes.get(id)!==el || slot.faulted || stats.disposed)return;
    guard(canMutateActorNode(el,slot.idx));
    if(tag===10 && el.tagName==='DIALOG'){
      if(el.open!==open){try{open?(modal?el.showModal():el.show()):el.close();}catch{}}
    }else if(tag===11 && el.showPopover){
      const ownerActor = nodeActorIdx(el);
      try {
        if (!el.hasAttribute('popover')) el.setAttribute('popover', 'manual');
        if (open) {
          el.style.removeProperty('display');
          if (!el.matches(':popover-open')) el.showPopover();
          positionAnchoredPopover(el);
          openPopovers.delete(el);
          openPopovers.add(el);
          syncPopoverDismissListeners();
        } else {
          const hadFocus = el.contains(document.activeElement);
          openPopovers.delete(el);
          syncPopoverDismissListeners();
          if (el.matches(':popover-open')) el.hidePopover();
          el.style.display = 'none';
          if (hadFocus && el.dataset.focusFallback) {
            const fb = findActorElementById(ownerActor, el.dataset.focusFallback);
            if (fb && nodeActorIdx(fb) === ownerActor && fb.focus) fb.focus({ preventScroll: true });
          }
        }
      } catch {}
    }else if(tag===12 && el.focus)el.focus({preventScroll:open});
    else if(tag===13)syncHostView(id,open,modal,arg,slot.idx);
  }

  function applyCommand(slot,op,activations){
    const tag=op[0],id=op[1],x=op[2],y=op[3],z=op[4];
    if(tag===14||tag===15||tag===17)return bindObserved(slot,op);
    if(tag===0||tag===16)return stagedRoot(slot,op);
    if(tag===1||tag===2)return createPatchNode(slot,op);
    if(tag===8)return insertPatchNode(slot,id,x,y);
    const el=slot.nodes.get(id);
    guard(canMutatePatchNode(el,slot.idx));
    switch(tag){
      case 3:el.nodeValue=x;break;
      case 4:case 5:patchAttr(el,id,x,y,tag===5);break;
      case 6:patchProperty(el,x);break;
      case 7:replacePatchListener(slot,el,id,x,y,z);break;
      case 9:removePatchNode(slot,el,id,x);break;
      case 10:case 11:case 12:case 13:activations.push([el,op]);break;
      default:throw Error('unknown live command');
    }
  }

  function publishFrame(expectedActorIdx,pCount,nextTel,eCount){
    const telKey=expectedActorIdx;
    const prevTel = actorTelemetryByIdx.get(telKey) || [0, 0, 0, 0, 0, 0, 0];
    for(let i=0;i<7;i++)stats.telemetry[i]=nextTel[i];
    stats.patchTotal+=pCount;
    stats.wfrmValidatedFrames++;
    actorTelemetryByIdx.set(telKey, nextTel);
    const renderDelta = nextTel[5] >= prevTel[5] ? (nextTel[5] - prevTel[5]) : nextTel[5];
    const commitDelta = nextTel[6] >= prevTel[6] ? (nextTel[6] - prevTel[6]) : nextTel[6];
    stats.frameApplyCount += 1;
    if (pCount > 0) stats.domCommitCount += 1;
    if (pCount > 0 || eCount > 0 || renderDelta > 0 || commitDelta > 0) stats.reconcileCount += 1;
    if (onFrameCommitHook) {
      try {
        onFrameCommitHook({
          actorIdx: expectedActorIdx,
          patchCount: pCount,
          effectCount: eCount,
          renderDelta,
          commitDelta,
          frameApplyCount: stats.frameApplyCount,
          domCommitCount: stats.domCommitCount,
          reconcileCount: stats.reconcileCount,
        });
      } catch {}
    }
  }

  function stagedTurn(slot,bytes,prepared){
    const [tag,r]=prepared||hostStep.prepare(slot.binding,slot.turn,bytes);
    if(tag===RETIRE){
      r.take(20);
      const status=r.u()|0,index=r.u();
      r.end();
      stats.wfrmRejectedFrames++;
      const err=Object.assign(new Error('WFRM_BROKER_REJECTED: '+status+' at '+index),
        {code:'WFRM_BROKER_REJECTED',brokerStatus:status,failingIndex:index});
      return {fault:err};
    }
    guard(tag===APPLY);
    const {ticket,ops}=decodeBatch(r,maxHostCommands,bytes);
    for(let i=0;i<20;i++)if(ticket[i]!==slot.binding[i])throw Error('binding');
    guard(r.view.getBigUint64(ticket.byteOffset+20,true)===slot.turn);
    const origin=relayEnabled?r.view.getBigUint64(ticket.byteOffset+28,true):0n;
    const previous=activePendingDomSync, sync=frameSync, activations=[];
    let applied=0,fault=null;
    activePendingDomSync=sync;
    try{
      for(;applied<ops.length;applied++){
        guard(!stats.disposed && !slot.faulted && !interrupted);
        applyCommand(slot,ops[applied],activations);
      }
      if(sync.size)for(const [el,fn] of sync)if(nodeActorIdx(el)>=0)fn(el);
    }catch(err){
      fault=err instanceof Error?err:new Error(String(err));
    }finally{
      if(sync.size)sync.clear();
      activePendingDomSync=previous;
    }
    if(interrupted || stats.disposed)throw Error('HOST_FRAME_INTERRUPTED');
    const [result,work]=hostStep.finish(ticket,applied,!!fault);
    if(result===RETIRE)return {fault:fault||new Error('Frame acknowledgement denied')};
    guard(result===WORK && !fault && work.u()===ops.length);
    const telemetry=[work.u(),work.u(),work.u(),work.u(),work.u(),work.u(),work.u()];
    const intentCount=work.u(),cursor=relayEnabled?work.wide():0n;
    const effects=readResources(work,2*intentCount);
    work.end();
    slot.turn++;
    return {activations,telemetry,effects,intentCount,count:ops.length,cursor,origin};
  }

  function applyFrame(bytes,triggerEvent=null,deferEffects=false,expectedActorIdx=null,prepared=null){
    const slot=actorSlots[expectedActorIdx];
    guard(slot && slot.binding && hostStep && !slot.faulted && !stats.disposed);
    let result;
    if(frameActive)throw Error('REENTRANT_FRAME');
    frameActive=true;
    interrupted=false;
    try{
      guard(bytes.length<=maxHostFrame);
      result=stagedTurn(slot,bytes,prepared);
    }catch(err){
      observations.length=0;
      hostFrameFault(null,err);
      throw err;
    }finally{
      frameActive=false;
    }
    if(result.fault){
      hostFrameFault(slot,result.fault);
      drainObservations();
      throw result.fault;
    }
    const effects=result.effects;
    if(effects.length)reserveResources(slot,effects);
    publishFrame(slot.idx,result.count,result.telemetry,result.intentCount);
    if(observations.length)drainObservations();
    if(result.activations.length)for(const [node,op] of result.activations){
      if(!isHydrationGateBlocked())activateNode(slot,node,op);
      else if(op[0]===13)deferredHostViewSyncs.push([op[1],op[2],op[3],op[4],slot.idx]);
      else pendingDomActivations.push({actorIdx:slot.idx,run:()=>activateNode(slot,node,op)});
    }
    if(result.cursor)executeDeliveries(result.cursor,result.origin,triggerEvent);
    if(effects.length && !deferEffects && !slot.faulted && !stats.disposed)startResources(slot,effects,triggerEvent);
    return effects;
  }
"#;
