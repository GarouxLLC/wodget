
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
    const held=isHydrationGateBlocked();
    const pendingAnchor=held && anchorId && isPendingInsertInto(slot.idx,anchorId,parentId);
    guard(!anchorId || (before && (before.parentNode===parent || pendingAnchor) && nodeActorIdx(before)===slot.idx));
    guard(parent._isActorRoot ? canMutateActorNode(parent,slot.idx) : canMutatePatchNode(parent,slot.idx));
    guard(canMutatePatchNode(child,slot.idx));
    const fresh=child.parentNode===null && child._pureActor===slot.idx;
    if(!fresh)guard(!subtreeHasForeignActor(child,slot.idx));
    if(held){
      if(parent.isConnected && (pendingAnchor || isLiveRegionEl(parent) || subtreeHasLiveRegion(child))){
        guard(deferLiveInsert(slot.idx,slot.nodes,parentId,childId,parent,child,before));
        return;
      }
      cancelPendingDeferredInsert(slot.idx,childId);
      const order=pendingLogicalOrder.get(pendingInsertKey(slot.idx,parentId));
      if(order){
        const old=order.indexOf(child);
        if(old>=0)order.splice(old,1);
        const pos=before?order.indexOf(before):-1;
        order.splice(pos<0?order.length:pos,0,child);
      }
    }
    moveRenderedChild(parent, child, before);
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
      guard(cur && nodeActorIdx(cur)===slot.idx);
      if(cur!==el && !el.contains(cur)){
        guard(isHydrationGateBlocked());
        const pending=pendingDeferredInserts.get(pendingInsertKey(slot.idx,key));
        guard(pending && pending.node===cur && releases.includes(pending.pid));
      }
    }
    if(el.parentNode)el.parentNode.removeChild(el);
    let removedPopover=false;
    for(const curId of releases){
      const curNode = nodes.get(curId);
      if(isHydrationGateBlocked())cancelPendingDeferredInsert(slot.idx,curId);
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

  function patchAttr(el,id,k,v,remove,kind){
    if(remove){
      if(kind===3)clearInlineStyle(el);
      else if(kind===1)el._rangePlan=null;
      else if((kind===7||kind===8)){el.multiple=false;el.removeAttribute(k);}
      else if(el.tagName==='IMG' && kind===4)syncImgSrc(el,null);
      else if(kind===9 && typeof syncExternalLink==='function'){
        el._rawExternalHref=null;
        el.removeAttribute(k);
        if(el.hasAttribute('data-external-op'))syncExternalLink(el);
      }else{
        el.removeAttribute(k);
        if(kind===13 && typeof syncExternalLink==='function')syncExternalLink(el);
      }
      return;
    }
    if(kind===1)el._rangePlan=v;
    else if(kind===2)return;
    else if(kind===3)applyInlineStyle(el,v);
    else if(el.tagName==='IMG' && kind===4 && config.assets && Object.prototype.hasOwnProperty.call(config.assets,v))syncImgSrc(el,v);
    else if(kind===5||kind===6)el.indeterminate=kind===6;
    else if((kind===7||kind===8)){
      el.multiple=kind===8;
      if(el.multiple)el.setAttribute(k,'');else el.removeAttribute(k);
    }else if(kind===9 && el.hasAttribute('data-external-op') && typeof syncExternalLink==='function'){
      el._rawExternalHref=v;
      syncExternalLink(el);
    }else{
      if(el.tagName==='OPTION' && kind===10)el._optKey=v;
      el.setAttribute(k,v);
      if(kind===11 && config.dom_shell_features?.has_drag)bindDrag(el,id);
      if(kind===12 && typeof syncRouteHref==='function')syncRouteHref(el);
      if(kind===13 && typeof syncExternalLink==='function')syncExternalLink(el);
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
    if(isHydrationGateBlocked() &&
      (tag===3 || ((tag===4||tag===5) && (x==='aria-live'||x==='role'))) && shouldDeferLiveWrite(el)){
      guard(queueDeferredDomOp(slot.idx,()=>{
        if(slot.nodes.get(id)!==el || !canMutatePatchNode(el,slot.idx))return;
        if(tag===3){
          if(el.nodeValue!==x)el.nodeValue=x;
        }else if(el.getAttribute(x)!==(tag===5?null:y))patchAttr(el,id,x,y,tag===5,tag===5?y:z);
      },el,tag===3?'text':x));
      return;
    }
    switch(tag){
      case 3:el.nodeValue=x;break;
      case 4:case 5:patchAttr(el,id,x,y,tag===5,tag===5?y:z);break;
      case 6:patchProperty(el,x);break;
      case 7:replacePatchListener(slot,el,id,x,y,z|(op[5]<<8));break;
      case 9:removePatchNode(slot,el,id,x);break;
      case 10:case 11:case 12:case 13:activations.push([el,op]);break;
      default:throw Error('unknown live command');
    }
  }

  function publishFrame(slot,frame){
    const {count:pCount,intentCount:eCount,renderDelta,commitDelta,flags}=frame;
    // Live getStats() callers can retain the original seven-word array.
    for(let i=0;i<7;i++)stats.telemetry[i]=frame.telemetry[i];
    stats.patchTotal+=pCount;
    stats.wfrmValidatedFrames++;
    stats.frameApplyCount += 1;
    stats.domCommitCount += flags & 1;
    stats.reconcileCount += flags >> 1;
    // An abort listener can synchronously publish another turn.
    const snapshot=onFrameCommitHook && {
      actorIdx: slot.idx,
      patchCount: pCount,
      effectCount: eCount,
      renderDelta,
      commitDelta,
      frameApplyCount: stats.frameApplyCount,
      domCommitCount: stats.domCommitCount,
      reconcileCount: stats.reconcileCount,
    };
    if(frame.effects.length)reserveResources(slot,frame.effects);
    if(snapshot)try{onFrameCommitHook(snapshot);}catch{}
  }

  function stagedTurn(slot,bytes,prepared){
    const r=prepared||hostStep.prepare(slot.binding,slot.turn,bytes);
    if(r.tag===RETIRE){
      const {status,index}=r.retirement(slot.binding);
      stats.wfrmRejectedFrames++;
      const err=Object.assign(new Error('WFRM_BROKER_REJECTED: '+status+' at '+index),
        {code:'WFRM_BROKER_REJECTED',brokerStatus:status,failingIndex:index});
      return {fault:err};
    }
    guard(r.tag===APPLY);
    const {ticket,ops}=decodeBatch(r,maxHostCommands,bytes,slot.binding,slot.turn);
    const origin=relayEnabled?r.view.getBigUint64(ticket.byteOffset+28,true):0n;
    const previous=activePendingDomSync, sync=frameSync, activations=[];
    let applied=0,fault=null;
    activePendingDomSync=sync;
    activeTicket=ticket;
    try{
      for(;applied<ops.length;applied++){
        guard(!stats.disposed && !slot.faulted && !interrupted);
        applyCommand(slot,ops[applied],activations);
      }
      if(sync.size)for(const [el,fn] of sync)if(nodeActorIdx(el)>=0)fn(el);
    }catch(err){
      fault=err instanceof Error?err:new Error(String(err));
    }finally{
      activeTicket=null;
      if(sync.size)sync.clear();
      activePendingDomSync=previous;
    }
    if(interrupted || stats.disposed)throw Error('HOST_FRAME_INTERRUPTED');
    const work=hostStep.finish(ticket,applied,!!fault);
    if(work.tag===RETIRE){
      const {index}=work.retirement(slot.binding);
      guard(index===applied);
      return {fault:fault||new Error('Frame acknowledgement denied')};
    }
    guard(work.tag===WORK && !fault && work.u()===ops.length);
    const telemetry=[work.u(),work.u(),work.u(),work.u(),work.u(),work.u(),work.u()];
    const intentCount=work.u(),renderDelta=work.u(),commitDelta=work.u(),flags=work.y();
    guard(flags===0 || flags===2 || flags===3);
    const cursor=relayEnabled?work.wide():0n;
    const nextTurn=work.wide();
    const effects=readResources(work,2*intentCount);
    work.end();
    slot.turn=nextTurn;
    return {activations,telemetry,effects,intentCount,count:ops.length,cursor,origin,
      renderDelta,commitDelta,flags};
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
    publishFrame(slot,result);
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
