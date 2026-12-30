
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
    for(const op of ops)if(op[0]===15)checkObservedChild(handles.get(op[1]).el,op);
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
