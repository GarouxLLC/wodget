
  function mismatch(reason){
    throw new HydrationMismatchError('SSR_HYDRATION_MISMATCH: '+reason);
  }

  function inspectedRoot(slot,op){
    const [tag,id,actor]=op;
    const named=tag===17;
    const name=named?op[4]:op[3];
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
    guard(!el._isActorRoot && typeof el._actorIdx!=='number' && !nestsWithAnyActorRoot(el));
    return {id,key,el,name,named};
  }

  function observeBinding(w,op,handle){
    const node=handle.el;
    if(!node)mismatch('missing child '+op[1]);
    guard(!node._isActorRoot && typeof node._actorIdx!=='number');
    handle.children=node.childNodes.length;
    handle.value=node.nodeValue;
    w.u32(op[1]);
    if(op[0]!==15){
      w.str(handle.actorRoot=node.dataset.actorRoot);
      w.str(handle.compartment=node.dataset.compartment);
      w.u32(node.childNodes.length);
      return;
    }
    w.u8(node.nodeType);
    w.u8(node.namespaceURI===SVG_NS);
    w.str(node.tagName||node.nodeValue);
    const count=node.childNodes.length;
    let normalized=count;
    if(node.tagName==='TABLE'){
      for(const child of node.childNodes)
        if(child.tagName==='TBODY'&&!child.attributes.length)normalized+=child.childNodes.length-1;
    }
    w.u32(count);
    w.u32(normalized);
  }

  function inspectHydration(slot,bytes){
    const r=hostStep.prepare(slot.binding,slot.turn,bytes,PREPARE_INSPECT);
    if(r.tag!==INSPECT)throw Error('SSR_INSPECT_REJECTED');
    const {ticket,ops}=decodeBatch(r,maxHostCommands,bytes,slot.binding,slot.turn);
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
    const w=new BW(256),alloc=makeTransientSynthIdAllocator(stats);
    w.u32(roots.length);
    for(const root of roots)w.bytes(serializeAdoptSubtree(root.key,root.id,root.el,positions,alloc));
    for(const op of ops)observeBinding(w,op,handles.get(op[1]));
    // No DOM writes, actor callback or broker call before submitting this ticket.
    const result=adoptHostRoots(hostStep,ticket,w.out());
    if(result.tag===REJECT)mismatch('broker rejected observed structure');
    if(result.tag!==APPLY)throw Error('SSR_ADOPT_REJECTED');
    stats.adoptedSubtrees+=roots.length;
    slot.observed=handles;
    return result;
  }

  function bindObserved(slot,op){
    const [tag,id,parentId,index,kind,value]=op;
    const handle=slot.observed.get(id);
    let {el}=handle;
    guard(!slot.nodes.has(id) && !el._isActorRoot && typeof el._actorIdx!=='number');
    guard(el.nodeValue===handle.value && el.childNodes.length===handle.children);
    if(tag!==15){
      const root=inspectedRoot(slot,op);
      guard(root.el===el && el.dataset.actorRoot===handle.actorRoot && el.dataset.compartment===handle.compartment);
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
