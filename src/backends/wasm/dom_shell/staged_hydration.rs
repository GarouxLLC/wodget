//! Read-only DOM observations and replay orchestration for the staged host.
//! Bind arguments are decoded by the generated command codec.

pub(super) const DOM: &str = r#"
  function mismatch(reason){
    throw new HydrationMismatchError('SSR_HYDRATION_MISMATCH: '+reason);
  }

  function inspectedRoot(slot,op){
    const [tag,id,actor]=op;
    const named=tag===17;
    const name=named?op[4]:op[3],expected=named?op[5]:op[4];
    const key=named?op[3]:'a'+actor;
    guard(slot.idx===actor && actorNameMatchesManifest(actor,name));
    let el=null;
    if(named){
      guard(SLOT_ID_RE.test(key) && slotOwners.get(key)===actor);
      if(hostSurfaceSlots.size)el=hostSurfaceSlots.get(key);
      else for(const cand of rootEl.querySelectorAll('[data-wodget-slot="'+key+'"]')){
        if(!hasSlotAncestorWithin(cand,rootEl)){el=cand;break;}
      }
    }else{
      for(const cand of rootEl.children){
        if(cand.getAttribute('data-wodget-slot')===key){el=cand;break;}
      }
    }
    if(!el || (!named && el.parentNode!==rootEl))mismatch('missing root '+key);
    if((!named || el.dataset.actorRoot) && el.dataset.actorRoot!==name)mismatch('actor name '+key);
    if(el.dataset.compartment && el.dataset.compartment!==name)mismatch('compartment '+key);
    guard(!el._isActorRoot && typeof el._actorIdx!=='number' && !nestsWithAnyActorRoot(el));
    if(el.childNodes.length!==expected)mismatch('child count '+key);
    return {id,key,el,name,named};
  }

  function checkObservedChild(node,op){
    const [,id,,,kind,text,expected]=op;
    if(!node)mismatch('missing child '+id);
    guard(!node._isActorRoot && typeof node._actorIdx!=='number');
    if(kind===3){
      if(node.nodeType!==8 || node.nodeValue!=='wte')mismatch('empty text marker '+id);
    }else if(kind===2){
      if(node.nodeType!==3 || node.nodeValue!==text)mismatch('text '+id);
    }else{
      if(node.nodeType!==1 || node.tagName.toLowerCase()!==text.toLowerCase() ||
        (node.namespaceURI===SVG_NS)!==(kind===1))mismatch('element '+id);
      let count=node.childNodes.length;
      if(node.tagName==='TABLE' && count!==expected){
        for(const ch of node.childNodes)if(ch.tagName==='TBODY' && !ch.attributes.length)count+=ch.childNodes.length-1;
      }
      if(expected!==0xffffffff && expected!==count)mismatch('child count '+id);
    }
  }

  function inspectHydration(slot,bytes){
    const [tag,r]=hostStep.prepare(slot.binding,slot.turn,bytes,PREPARE_INSPECT);
    if(tag!==INSPECT)throw Error('SSR_INSPECT_REJECTED');
    const {ticket,ops}=decodeBatch(r,maxHostCommands,bytes);
    guard(slot.binding.every((v,i)=>ticket[i]===v));
    const roots=[],positions=new Map(),handles=new Map(),seen=new Set();
    for(const op of ops){
      if(op[0]===15){
        const [,id,parent,index,kind,value,expected]=op;
        let byIndex=positions.get(parent);
        if(!byIndex)positions.set(parent,byIndex=new Map());
        guard(!byIndex.has(index) && !handles.has(id));
        const observation={nodeId:id,kind,ltag:kind<=1?value.toLowerCase():'',opaque:expected===0xffffffff};
        byIndex.set(index,observation);
        handles.set(id,observation);
      }else{
        guard(op[0]===14 || op[0]===17);
        const root=inspectedRoot(slot,op);
        guard(!seen.has(root.el) && !handles.has(root.id));
        seen.add(root.el);roots.push(root);handles.set(root.id,root);
      }
    }
    const w=new BW(256),alloc=makeTransientSynthIdAllocator();
    w.u32(roots.length);
    for(const root of roots)w.bytes(serializeAdoptSubtree(root.key,root.id,root.el,positions,alloc));
    for(const op of ops)if(op[0]===15)checkObservedChild(handles.get(op[1]).el,op);
    // No DOM writes, actor callback or broker call before submitting this ticket.
    const result=hostStep.adopt(ticket,w.out());
    if(result[0]===REJECT)mismatch('broker rejected observed structure');
    if(result[0]!==APPLY)throw Error('SSR_ADOPT_REJECTED');
    stats.adoptedSubtrees+=roots.length;
    slot.observed=handles;
    return result;
  }

  function bindObserved(slot,op){
    const [tag,id,parentId,index,kind,value]=op;
    let {el}=slot.observed.get(id);
    guard(!slot.nodes.has(id));
    if(tag!==15){
      const root=inspectedRoot(slot,op);
      guard(root.el===el);
      el._isActorRoot=true;
      if(root.named)el._slotId=root.key;
      el.dataset.actorRoot=root.name;
      el.dataset.compartment=root.name;
      if(config.profile==='web-uix-1')el.dataset.ifcActor=root.name;
      addActorRoot(slot.idx,el);
    }else{
      const parent=slot.nodes.get(parentId);
      guard(parent && isWithinActorRoots(slot.idx,parent) && nodeActorIdx(parent)===slot.idx);
      const wrapper=parent.childNodes[index];
      if(kind===0 && value.toLowerCase()==='tr' && parent.tagName==='TABLE' &&
        wrapper?.tagName==='TBODY' && !wrapper.attributes.length){
        guard(wrapper.firstChild===el);
        while(wrapper.firstChild)parent.insertBefore(wrapper.firstChild,wrapper);
        wrapper.remove();
      }
      guard(parent.childNodes[index]===el);
      checkObservedChild(el,op);
      if(kind===3){
        const tn=document.createTextNode('');
        parent.replaceChild(tn,el);
        if(strictHydrationHold)strictHydrateCommentSwaps.push({parent,tn,comment:el});
        el=tn;
      }else if(kind===0){
        if(el.tagName==='INPUT'||el.tagName==='TEXTAREA')stageOrAttachComposition(slot.idx,id,el);
        if(el.tagName==='FORM' && config.profile==='web-uix-1')el.noValidate=true;
        if(el.tagName==='BUTTON' && !el.hasAttribute('type'))el.type='button';
        if(el.tagName==='OPTION' && el.hasAttribute('value'))el._optKey=el.getAttribute('value');
      }
    }
    el._wid=id;
    el._actorIdx=slot.idx;
    slot.nodes.set(id,el);
  }
"#;

pub(super) const RECOVERY: &str = r#"  function clearRecoveryIndexes(slot){slot.observed=null;}
  function resetRecoveryDom(idx){actorTelemetryByIdx.delete(idx);}
  function resetRecoverySequence(slot){slot.turn=1n;}
  function recordSnapshot(actor,item){
    if(!item || !isValidPosU32(item.relay_seq) || typeof item.store!=='string' || typeof item.field!=='string' ||
      typeof item.value_json!=='string')throw Error('SSR_REPLAY_DENIED: invalid snapshot');
    const w=new BW(128);
    w.str(item.store);w.str(item.field);w.u32(item.relay_seq);w.str(item.value_json);
    guard(hostStep.observeSubtree(actorSlots[actor].binding,SEED_SNAPSHOT,w.out())[0]===WORK);
  }
  function recordRevision(actor,k,rev){
    if(isValidPosU32(rev))recordSnapshot(actor,{store:'',field:k,relay_seq:rev,value_json:''});
  }
  function validateSwapFragmentWithBroker(slotId, fragment) {
    if (!domSlotsInitialized || !brokerEx || typeof brokerEx.broker_adopt_subtree !== 'function') {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_SWAP_REJECTED: broker_adopt_subtree unavailable for swap slot ${slotId}`);
    }
    let slotActorIdx = slotOwners.has(slotId) ? slotOwners.get(slotId) : -1;
    if (slotActorIdx < 0) {
      const m = /^a(0|[1-9]\d*)$/.exec(slotId);
      if (m) slotActorIdx = Number(m[1]);
    }
    if (!Number.isInteger(slotActorIdx) || slotActorIdx < 0) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError(`SSR_SWAP_REJECTED: unknown swap slot ${slotId}`);
    }
    const payload = serializeAdoptSubtree(slotId, 0x7fffffff, fragment, null, makeTransientSynthIdAllocator());
    const [reply]=hostStep.observeSubtree(actorSlots[slotActorIdx].binding,CHECK_SWAP,payload);
    if(reply!==WORK){
      stats.blockedAttacks++;
      throw new HydrationMismatchError('SSR_SWAP_REJECTED: invalid fragment for '+slotId);
    }
  }
"#;

pub(super) const FLOW: &str = r#"
  function ingestReplay(slot,result){
    if(!result || result.rc!==0)mismatch('actor replay failed '+slot.name);
    const [tag,r]=hostStep.prepare(slot.binding,slot.turn,result.out,PREPARE_REPLAY);
    if(tag!==WORK)throw Error('SSR_REPLAY_FRAME_REJECTED');
    for(let i=0;i<7;i++)stats.telemetry[i]=r.u();
    r.end();
  }

  function replayEffect(slot,entry,consumed){
    const actor=slot.idx,body=String(entry.body??'');
    if(entry.actor!==undefined && entry.actor!==actor)throw Error('SSR_REPLAY_DENIED: actor mismatch');
    if(entry.effect_id!==undefined && !isValidPosU32(entry.effect_id))throw Error('SSR_REPLAY_DENIED: invalid ID');
    const w=new BW(128);
    w.u32(entry.effect_id??0);w.str(entry.op);w.str(body);
    const [tag,r]=hostStep.match(slot.binding,slot.turn,w.out());
    if(tag!==WORK)throw Error('SSR_REPLAY_DENIED: unmatched effect '+entry.op);
    const localId=r.u(),opKind=r.y();
    r.end();
    const ef={localId,opKind,op:entry.op,actor,body};
    brokerAdmitReplayEffect(actor,ef,entry);
    ingestReplay(slot,deliverReplayEntryForActor(slot.ex,localId,entry));
    if(consumed)consumed.push(Object.freeze({...entry,effect_id:localId,actor,op:ef.op,body}));
  }

  function replayStores(slot,items,consumed){
    const actor=slot.idx;
    for(const item of items)brokerAdmitReplayStoreUpdate(actor,item);
    const [first]=items;
    const result=items.length===1?
      deliverStoreUpdateToSlot(slot,first.store,first.field,first.relay_seq,first.value_json):
      deliverStoreUpdateBatchToSlot(slot,items.map(v=>({store:v.store,field:v.field,relaySeq:v.relay_seq,valueJson:v.value_json})));
    ingestReplay(slot,result);
    if(consumed)for(const item of items)consumed.push(Object.freeze({...item,kind:'store_update',actor}));
  }

  function replayBlock(slot,block,consumed){
    const {storeUpdates,entries}=block;
    if(storeUpdates.length+entries.length>MAX_REPLAY_STEPS)throw Error('SSR_REPLAY_DENIED: step limit');
    const w=new BW(128);
    for(const list of [storeUpdates,entries]){
      w.u32(list.length);
      for(const e of list){
        if(list===entries && e.kind!=='store_update')w.u8(0);
        else {w.u8(1);w.u32(e.relay_batch??0);}
      }
    }
    const [tag,r]=hostStep.prepare(slot.binding,slot.turn,w.out(),PLAN_REPLAY);
    guard(tag===WORK);
    const count=r.u(),items=storeUpdates.concat(entries);
    guard(count<=items.length);
    // Consume the entire reply before any nested actor delivery.
    const widths=Array.from({length:count},()=>r.u());
    r.end();
    let at=0;
    for(const width of widths){
      guard(at<items.length && width<=items.length-at);
      if(width===0)replayEffect(slot,items[at++],consumed);
      else {replayStores(slot,items.slice(at,at+width),consumed);at+=width;}
    }
    guard(at===items.length);
  }

  function hydrateActor(slot,block,consumed,prefix){
    slot.hydrating=true;
    try{
      setActorSlotDomPrefix(slot,prefix || resolveDomPrefix(null));
      if(typeof slot.ex.actor_hydrate_prepare==='function')ingestReplay(slot,callWasm(slot.ex,'actor','actor_hydrate_prepare',null));
      replayBlock(slot,block,consumed);
      const res=callWasm(slot.ex,'actor','actor_hydrate',null);
      if(res.rc!==0)mismatch('actor_hydrate '+slot.name);
      const prepared=inspectHydration(slot,res.out);
      applyFrame(res.out,null,true,slot.idx,prepared);
    }finally{
      slot.observed=null;
      slot.hydrating=false;
    }
  }

  async function recoverActor(slot,prefix,savedFocus){
    const owner=slot.binding,step=hostStep;
    resetActorDomSlots(slot.idx);
    await resetActorSlot(slot);
    guard(!stats.disposed && !mountAborted && slot.ex && owner===slot.binding && step===hostStep);
    loadActorSlotProgram(slot);
    const [tag,r]=step.replace(owner,slot.idx);
    guard(tag===BOUND);
    slot.binding=r.take(20).slice();
    r.end();
    slot.turn=1n;
    setActorSlotDomPrefix(slot,prefix || resolveDomPrefix(null));
    if((preHydrateJournal.hasEdits(rootEl)||savedFocus?.cid) && typeof slot.ex.actor_set_ssr_context==='function')
      guard(callWasm(slot.ex,'actor','actor_set_ssr_context',new Uint8Array(20)).rc>=0);
    const result=callWasm(slot.ex,'actor','actor_mount',null);
    guard(result.rc===0);
    applyFrame(result.out,null,true,slot.idx);
    const [reply,snap]=step.snapshots(slot.binding);
    guard(reply===WORK);
    const payload=snap.take(snap.u()).slice();
    snap.end();
    if(payload.length){
      const batch=callWasm(slot.ex,'actor','actor_deliver_store_update_batch',payload);
      guard(batch.rc===0);
      applyFrame(batch.out,null,true,slot.idx);
    }
  }

  function releaseHydration(savedFocus){
    const batches=[];
    for(const slot of actorSlots){
      const [tag,r]=hostStep.held(slot.binding);
      guard(tag===WORK);
      const effects=readResources(r,131072);
      r.end();
      reserveResources(slot,effects);
      batches.push([slot,effects]);
    }
    flushPendingListeners();
    flushDeferredHostViews();
    flushDeferredImgNotifies();
    flushPendingDomActivations();
    for(const [slot,effects] of batches){
      if(!stats.disposed && !slot.faulted)startResources(slot,effects,null);
    }
    if(confirmReplay)flushPendingStrictEvents(savedFocus);
    else{
      preHydrateJournal.replayEdits(rootEl,getAllListeners(),savedFocus);
      flushPendingStrictEvents();
    }
  }

  async function confirmHydration(prefix,consumed,savedFocus){
    const step=hostStep;
    const [tag,r]=step.counts();
    guard(tag===WORK);
    const pending=r.u();
    r.end();
    assertStrictQueueWithinBounds();
    const receipt=Object.freeze({version:1,prefix,consumed:Object.freeze(consumed),pending});
    if(confirmReplay(receipt)!==true)throw Error('SSR replay not confirmed');
    assertStrictQueueWithinBounds();
    if(typeof preloadWasmCapabilities==='function')await preloadWasmCapabilities();
    guard(!stats.disposed && !mountAborted && step===hostStep);
    const focus=preHydrateJournal.captureFocus(rootEl)||savedFocus;
    ingestPreHydrateJournalIntoStrictQueue();
    assertStrictQueueWithinBounds();
    return focus;
  }

  function prepareSwaps(strict){
    try{
      flushSwaps(!strict);
      return true;
    }catch(err){
      if(strict || !(err instanceof HydrationMismatchError))throw err;
      // Scratch validation never published a root. No actor has run yet.
      recordError('hydration_swap_rejected',String(err.message));
      const focus=preHydrateJournal.captureFocus(rootEl);
      const prefix=rootEl.dataset.wodgetDomPrefix||'';
      clearReplayScripts(prefix);
      clearSwapTemplates(prefix);
      finalizeHydratedRoot();
      rootEl.replaceChildren();
      clearHostSurfaceElements(false);
      layoutSlots.clear();
      stats.hydrationFallback=true;
      mountCsrFallback(prefix,focus);
      return false;
    }
  }

  async function hydrateSsr(){
    const strict=Boolean(confirmReplay),consumed=strict?[]:null;
    if(!prepareSwaps(strict))return;
    hydrationGateActive=true;
    hydrationGateHold=true;
    strictHydrationHold=strict;
    guard(actorSlots.length && brokerEx.broker_hydration_begin(actorSlots.length)===1);
    try{
      let focus=preHydrateJournal.captureFocus(rootEl);
      const prefix=rootEl.dataset.wodgetDomPrefix||'';
      const replay=indexReplayScripts(prefix,true,actorSlots.length);
      const blocks=actorSlots.map(slot=>{
        try{return collectActorReplayBlock(slot.idx,prefix,replay.perActorScripts.get(slot.idx)||[]);}
        catch(err){if(strict || !(err instanceof HydrationMismatchError))throw err;return {error:err};}
      });
      for(const slot of actorSlots)loadActorSlotProgram(slot);
      let bound=0;
      for(const slot of actorSlots){
        const block=blocks[slot.idx];
        try{
          if(block.error)throw block.error;
          hydrateActor(slot,block,consumed,prefix);
          bound++;
        }catch(err){
          if(strict || !(err instanceof HydrationMismatchError) || slot.faulted || String(err.message).includes('SSR_REPLAY_DENIED'))throw err;
          recordError('hydration_fallback',String(err.message));
          stats.hydrationFallback=true;
          await recoverActor(slot,prefix,focus);
        }
        guard(brokerEx.broker_hydration_mark_actor_bound(slot.idx)===1);
        slot.wirBytes=null;
      }
      if(strict)focus=await confirmHydration(prefix,consumed,focus);
      guard(!stats.disposed && !mountAborted && brokerEx.broker_hydration_confirm(1)===1 && brokerHydrationIsLive());
      strictHydrateCommentSwaps.length=0;
      strictSwapRollbacks.length=0;
      if(strict){finalizeHydratedRoot();delete rootEl._wodgetStrictBound;}
      strictHydrationHold=false;
      hydrationGateHold=false;
      stats.hydrated=bound>0;
      releaseHydration(focus);
    }catch(err){
      try{brokerEx.broker_hydration_confirm(0);}catch{}
      discardStrictHydrationHold();
      preHydrateJournal.clearRoot(rootEl);
      throw err;
    }finally{
      for(const slot of actorSlots)slot.wirBytes=null;
      wirBytes=null;
    }
  }
"#;
