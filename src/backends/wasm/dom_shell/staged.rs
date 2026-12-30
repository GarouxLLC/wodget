//! Isolated staged CSR execution. The shared loader and actual browser
//! primitives remain in core.rs until the previous emitter is retired.

pub(super) const SESSION: &str = r#"
  let hostStep=null, frameActive=false, maxHostFrame=0, maxHostCommands=0;
  const hostMetrics={calls:0,copied:0};
  const observations=[];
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

  function newFrameState(){ return { binding:null, turn:1n }; }

  function registerFrameSlots(bytes){
    if(config.host_abi_version!==ABI || hostStep)throw Error('HOST_ABI_MISMATCH');
    const step=channel(brokerEx,hostMetrics);
    const [tag,r]=step.bind(bytes,2);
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
    if(owner && hostStep) hostStep.retire(owner);
  }

  function disposeFrameSession(){
    observations.length=0;
    const step=hostStep;
    hostStep=null;
    if(step)step.dispose();
  }

  function hostFrameFault(slot,err){
    // A failed acknowledgement leaves coordination state uncertain. Stop
    // publishing work for every actor before detaching resources.
    if(!slot){
      const step=hostStep;
      hostStep=null;
      try{if(step)step.dispose();}catch{}
      for(const other of actorSlots)hostFrameFault(other,err);
      return;
    }
    isolateActorFault(slot.idx,'frame',String(err.message||err));
    for(const el of actorRoots.get(slot.idx)||[]){
      if(!isActiveActorRoot(el) || subtreeHasForeignActor(el,slot.idx))continue;
      if(el._slotId)el.replaceChildren();
      else el.remove();
    }
    actorRoots.delete(slot.idx);
    slot.nodes.clear();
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
    if(lid)installDomListener(slot.idx,id,ev,lid,flags,el);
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
    const [tag,id,x,y,z]=op;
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

  function stagedTurn(slot,bytes){
    const [tag,r]=hostStep.prepare(slot.binding,slot.turn,bytes);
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
    guard(slot.binding.every((value,i)=>ticket[i]===value));
    guard(new DataView(ticket.buffer,ticket.byteOffset).getBigUint64(20,true)===slot.turn);
    const previous=activePendingDomSync, sync=new Map(), activations=[];
    let applied=0,fault=null;
    activePendingDomSync=sync;
    try{
      for(;applied<ops.length;applied++){
        guard(!stats.disposed && !slot.faulted && !interrupted);
        applyCommand(slot,ops[applied],activations);
      }
      for(const [el,fn] of sync)if(nodeActorIdx(el)>=0)fn(el);
    }catch(err){
      fault=err instanceof Error?err:new Error(String(err));
    }finally{
      activePendingDomSync=previous;
    }
    if(interrupted || stats.disposed)throw Error('HOST_FRAME_INTERRUPTED');
    const [result,work]=hostStep.finish(ticket,applied,!!fault);
    if(result===RETIRE)return {fault:fault||new Error('Frame acknowledgement denied')};
    guard(result===WORK && !fault && work.u()===ops.length);
    const telemetry=Array.from({length:7},()=>work.u()),count=work.u(),timers=[];
    for(let i=0;i<count;i++){
      guard(work.short()===3 && work.u()===8);
      timers.push([work.u(),work.u()]);
    }
    work.end();
    slot.turn++;
    return {activations,telemetry,timers,count:ops.length};
  }

  function applyFrame(bytes,triggerEvent=null,deferEffects=false,expectedActorIdx=null){
    const slot=actorSlots[expectedActorIdx];
    guard(slot && slot.binding && hostStep && !slot.faulted && !stats.disposed);
    let result;
    if(frameActive)throw Error('REENTRANT_FRAME');
    frameActive=true;
    interrupted=false;
    try{
      guard(bytes.length<=maxHostFrame);
      result=stagedTurn(slot,bytes);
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
    const effects=result.timers.map(([localId,ms])=>({
      k:3,id:allocShellEffectId(slot.idx,localId,false),localId,actor:slot.idx,ms
    }));
    publishFrame(slot.idx,result.count,result.telemetry,effects.length);
    drainObservations();
    for(const [node,op] of result.activations)activateNode(slot,node,op);
    if(!deferEffects && !slot.faulted && !stats.disposed)dispatchEffects(effects,triggerEvent);
    return effects;
  }
"#;
