    if(el&&el.nodeType===1){
      const radio=el.tagName==='INPUT'&&el.type==='radio';
      const entry={cid:el.getAttribute('data-wodget-cid'),groupName:radio?(el.getAttribute('name')||el.getAttribute('group')):'',formScope:radio?formScopeKey(el,root):''};
      const rows=Array.from(journal.edits.values());
      const {removed}=journal.decide(rows,entry);
      const retired=new Set(removed.map(i=>rows[i].cid));
      for(const key of retired)journal.edits.delete(key);
      for(const cand of root.querySelectorAll('[data-wodget-cid]')){
        if(retired.has(cand.getAttribute('data-wodget-cid')))cand.removeAttribute('data-wodget-cid');
      }
    }
