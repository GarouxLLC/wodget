
  function buildLayoutSkeleton(layoutTree){
    const w=new BW();
    w.u8(LAYOUT);
    function valid(ok){if(!ok)throw Error('LAYOUT_INVALID: invalid layout_tree');}
    function string(value){valid(typeof value==='string');w.str(value);}
    function list(values){
      valid(Array.isArray(values));
      w.u32(values.length);
      for(const node of values){
        string(node?.kind);
        if(node.kind==='text')string(node.text);
        else if(node.kind==='slot')string(node.slot_id);
        else if(node.kind==='element'){
          string(node.tag);
          const attrs=node.attrs===undefined?[]:node.attrs;
          valid(Array.isArray(attrs));
          w.u32(attrs.length);
          for(const pair of attrs){
            valid(Array.isArray(pair)&&pair.length===2);
            string(pair[0]);
            string(pair[1]);
          }
          list(node.children===undefined?[]:node.children);
        }
      }
    }
    list(layoutTree);
    const bytes=w.out();
    const r=hostStep.request(OBSERVE,bytes.length,(_,a,p)=>a.set(bytes,p));
    valid(r.tag===WORK);
    layoutSlots.clear();
    const root=document.createDocumentFragment(),stack=[root];
    for(let tag=r.y();tag;tag=r.y()){
      const parent=stack.at(-1);
      if(tag===1)parent.appendChild(document.createTextNode(r.s()));
      else if(tag===2){
        const id=r.s(),el=document.createElement('div');
        el.setAttribute('data-wodget-slot',id);
        layoutSlots.set(id,el);
        parent.appendChild(el);
      }else if(tag===3){
        const el=document.createElement(r.s());
        for(let i=r.u();i;i--)el.setAttribute(r.s(),r.s());
        parent.appendChild(el);
        stack.push(el);
      }else{guard(tag===4);stack.pop();}
    }
    r.end();
    return root;
  }
